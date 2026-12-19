//! The account's request allowance, shared by every copy of a client.
//!
//! Nexus Mods gives each account a daily allowance and, once that is spent,
//! a smaller hourly one (`x-rl-*` headers). When both read zero, or Nexus
//! answers 429, no request starts until the allowance comes back: a request
//! made meanwhile fails at once with [`NexusError::RateLimited`] and the
//! time it can start again. Bulk work waits for that time; a request the
//! user started reports it.

use crate::error::NexusError;
use crate::types::RateLimits;
use std::sync::OnceLock;
use time::format_description::{self, OwnedFormatItem};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Background work stops while the day's allowance is at or below this, so
/// the user's own downloads and installs keep what's left.
pub const BACKGROUND_RESERVE: u64 = 500;
/// A 429 whose headers don't say the allowance is spent: wait this long.
const BACKOFF_SECS: u64 = 60;
/// Never hold requests longer than this, whatever a reset header says. The
/// hourly allowance comes back within the hour.
const MAX_PAUSE_SECS: u64 = 61 * 60;

#[derive(Debug, Default)]
pub(crate) struct Quota {
    pub(crate) limits: RateLimits,
    /// No request starts before this Unix time.
    paused_until: Option<u64>,
}

impl Quota {
    /// Call after merging a response's headers into `limits`.
    ///
    /// A later answer never shortens a pause: responses to requests sent
    /// before it can arrive after it.
    pub(crate) fn after_response(&mut self, rate_limited: bool, now: u64) {
        if let Some(until) = pause_until(&self.limits, rate_limited, now) {
            self.paused_until = Some(self.paused_until.map_or(until, |current| current.max(until)));
        }
    }

    /// When requests can start again, while they can't.
    pub(crate) fn paused_until(&self, now: u64) -> Option<u64> {
        self.paused_until.filter(|&until| until > now)
    }

    /// Whether a request may start now.
    pub(crate) fn admit(&self, background: bool, now: u64) -> Result<(), NexusError> {
        if let Some(until) = self.paused_until(now) {
            return Err(NexusError::RateLimited {
                retry_at: Some(until),
            });
        }
        if background && below_reserve(&self.limits) {
            return Err(NexusError::RateLimited { retry_at: None });
        }
        Ok(())
    }
}

/// True while background work should leave the allowance to the user. Once
/// the daily allowance is spent, every request comes out of the hourly one.
fn below_reserve(limits: &RateLimits) -> bool {
    limits
        .daily_remaining
        .is_some_and(|left| left <= BACKGROUND_RESERVE)
}

/// Until when requests must wait after a response, if at all.
pub(crate) fn pause_until(limits: &RateLimits, rate_limited: bool, now: u64) -> Option<u64> {
    let daily_spent = limits.daily_remaining == Some(0);
    let spent = daily_spent && limits.hourly_remaining == Some(0);
    if spent || (rate_limited && daily_spent) {
        let reset = limits
            .hourly_reset
            .as_deref()
            .and_then(parse_reset)
            .filter(|&reset| reset > now)
            .unwrap_or_else(|| next_hour(now));
        return Some(reset.min(now + MAX_PAUSE_SECS));
    }
    rate_limited.then_some(now + BACKOFF_SECS)
}

/// The start of the next hour, when the hourly allowance comes back.
fn next_hour(now: u64) -> u64 {
    now - now % 3600 + 3600
}

/// Reads a reset header: RFC 3339 (`2026-11-22T01:00:00+00:00`), or the
/// spaced form (`2026-11-22 01:00:00 +0000`) the API has also used.
pub(crate) fn parse_reset(raw: &str) -> Option<u64> {
    static SPACED: OnceLock<Option<OwnedFormatItem>> = OnceLock::new();
    let raw = raw.trim();
    let parsed = OffsetDateTime::parse(raw, &Rfc3339).ok().or_else(|| {
        let spaced = SPACED
            .get_or_init(|| {
                format_description::parse_owned::<2>(
                    "[year]-[month]-[day] [hour]:[minute]:[second] [offset_hour sign:mandatory][offset_minute]",
                )
                .ok()
            })
            .as_ref()?;
        OffsetDateTime::parse(raw, spaced).ok()
    })?;
    u64::try_from(parsed.unix_timestamp()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-11-22T00:30:00Z
    const NOW: u64 = 1_795_307_400;

    fn limits(daily: Option<u64>, hourly: Option<u64>, reset: Option<&str>) -> RateLimits {
        RateLimits {
            daily_remaining: daily,
            hourly_remaining: hourly,
            hourly_reset: reset.map(str::to_owned),
            ..RateLimits::default()
        }
    }

    #[test]
    fn reset_headers_parse_in_both_forms() {
        assert_eq!(parse_reset("2026-11-22T01:00:00Z"), Some(NOW + 1800));
        assert_eq!(parse_reset("2026-11-22T01:00:00+00:00"), Some(NOW + 1800));
        assert_eq!(parse_reset(" 2026-11-22 01:00:00 +0000 "), Some(NOW + 1800));
        assert_eq!(parse_reset("2026-11-22 03:00:00 +0200"), Some(NOW + 1800));
        assert_eq!(parse_reset("soon"), None);
        assert_eq!(parse_reset(""), None);
    }

    #[test]
    fn a_spent_allowance_waits_for_the_hourly_reset() {
        let spent = limits(Some(0), Some(0), Some("2026-11-22T01:00:00Z"));
        assert_eq!(pause_until(&spent, false, NOW), Some(NOW + 1800));
        assert_eq!(pause_until(&spent, true, NOW), Some(NOW + 1800));
        // Without a usable reset time, the next hour.
        let unknown = limits(Some(0), Some(0), Some("soon"));
        assert_eq!(pause_until(&unknown, true, NOW), Some(NOW + 1800));
        let stale = limits(Some(0), Some(0), Some("2026-11-21T23:00:00Z"));
        assert_eq!(pause_until(&stale, true, NOW), Some(NOW + 1800));
        // A reset far away is capped.
        let far = limits(Some(0), Some(0), Some("2026-11-23T00:00:00Z"));
        assert_eq!(pause_until(&far, true, NOW), Some(NOW + MAX_PAUSE_SECS));
    }

    #[test]
    fn requests_keep_going_while_either_allowance_is_left() {
        // The hourly allowance only matters once the daily one is spent.
        assert_eq!(pause_until(&limits(Some(12), Some(0), None), false, NOW), None);
        assert_eq!(pause_until(&limits(Some(0), Some(7), None), false, NOW), None);
        assert_eq!(pause_until(&limits(None, None, None), false, NOW), None);
    }

    #[test]
    fn a_429_that_does_not_say_why_backs_off_briefly() {
        assert_eq!(pause_until(&limits(Some(900), Some(40), None), true, NOW), Some(NOW + BACKOFF_SECS));
        assert_eq!(pause_until(&limits(None, None, None), true, NOW), Some(NOW + BACKOFF_SECS));
        // Daily spent with the hourly count missing still waits for the hour.
        let daily_spent = limits(Some(0), None, Some("2026-11-22T01:00:00Z"));
        assert_eq!(pause_until(&daily_spent, true, NOW), Some(NOW + 1800));
    }

    #[test]
    fn a_pause_refuses_requests_until_it_ends_and_is_never_shortened() {
        let mut quota = Quota {
            limits: limits(Some(0), Some(0), Some("2026-11-22T01:00:00Z")),
            ..Quota::default()
        };
        quota.after_response(true, NOW);
        assert_eq!(quota.admit(false, NOW), Err(NexusError::RateLimited { retry_at: Some(NOW + 1800) }));
        assert_eq!(quota.paused_until(NOW + 1799), Some(NOW + 1800));
        // A late answer to an earlier request shows allowance left: still paused.
        quota.limits = limits(Some(30), Some(30), None);
        quota.after_response(false, NOW + 5);
        assert_eq!(quota.paused_until(NOW + 5), Some(NOW + 1800));
        // A short backoff doesn't replace the longer pause either.
        quota.after_response(true, NOW + 10);
        assert_eq!(quota.paused_until(NOW + 10), Some(NOW + 1800));
        assert_eq!(quota.admit(false, NOW + 1800), Ok(()));
        assert_eq!(quota.paused_until(NOW + 1800), None);
    }

    #[test]
    fn background_work_stops_at_the_reserve_but_the_user_does_not() {
        let mut quota = Quota {
            limits: limits(Some(BACKGROUND_RESERVE + 1), Some(400), None),
            ..Quota::default()
        };
        assert_eq!(quota.admit(true, NOW), Ok(()));
        quota.limits.daily_remaining = Some(BACKGROUND_RESERVE);
        assert_eq!(quota.admit(true, NOW), Err(NexusError::RateLimited { retry_at: None }));
        assert_eq!(quota.admit(false, NOW), Ok(()));
        // On the hourly allowance alone, background work waits for tomorrow.
        quota.limits.daily_remaining = Some(0);
        assert_eq!(quota.admit(true, NOW), Err(NexusError::RateLimited { retry_at: None }));
        assert_eq!(quota.admit(false, NOW), Ok(()));
        // Before Nexus has said anything, the first request finds out.
        quota.limits = RateLimits::default();
        assert_eq!(quota.admit(true, NOW), Ok(()));
    }
}

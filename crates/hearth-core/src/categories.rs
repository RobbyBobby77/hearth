//! Mod categories.
//!
//! Nexus publishes the list on `GET /v1/games/{domain}.json` (`categories`)
//! and a `category_id` on each mod. Hearth caches that list per game. A
//! renamed row keeps the user's name when the list is refreshed.

use crate::game::GameId;
use serde::{Deserialize, Serialize};

pub type CategoryId = i64;

pub const UNCATEGORIZED_NAME: &str = "Uncategorized";

/// Leave this many Nexus requests unused so browsing and downloads still work.
pub const BACKFILL_QUOTA_FLOOR: u64 = 20;
/// Mod-info lookups in one backfill pass. The category list, when stale, is extra.
pub const BACKFILL_MAX_LOOKUPS: usize = 4;
/// How long a cached category list is reused before another game-info call.
pub const CATEGORY_LIST_TTL_SECS: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CategoryKind {
    Nexus,
    User,
    Uncategorized,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: CategoryId,
    pub game: GameId,
    pub name: String,
    pub nexus_id: Option<u64>,
    pub nexus_name: Option<String>,
    /// The user renamed this Nexus or Uncategorized row. A refresh keeps `name`.
    pub renamed: bool,
    pub kind: CategoryKind,
}

/// One category from the Nexus game-info payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCategory {
    pub nexus_id: u64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CategoryEdit {
    Insert {
        name: String,
        nexus_id: u64,
        nexus_name: String,
    },
    Refresh {
        id: CategoryId,
        name: String,
        nexus_name: String,
        renamed: bool,
    },
}

/// Collapse inner whitespace and trim. Empty after that is not a usable name.
pub fn normalize_category_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn category_sync_key(game: &GameId) -> String {
    format!("categories.synced_at.{}", game.as_str())
}

/// Diff a cached list against the Nexus game-info categories.
///
/// User-made rows and the Uncategorized row are left alone. A renamed Nexus
/// row keeps its display name and still records the latest Nexus name.
pub fn plan_category_sync(existing: &[Category], remote: &[RemoteCategory]) -> Vec<CategoryEdit> {
    let mut edits = Vec::new();
    for remote in remote {
        if remote.nexus_id == 0 {
            continue;
        }
        let name = normalize_category_name(&remote.name);
        if name.is_empty() {
            continue;
        }
        if let Some(found) = existing
            .iter()
            .find(|category| category.nexus_id == Some(remote.nexus_id))
        {
            let renamed = found.renamed && found.name != name;
            let display = if renamed {
                found.name.clone()
            } else {
                name.clone()
            };
            if found.nexus_name.as_deref() != Some(name.as_str())
                || found.name != display
                || found.renamed != renamed
            {
                edits.push(CategoryEdit::Refresh {
                    id: found.id,
                    name: display,
                    nexus_name: name,
                    renamed,
                });
            }
        } else {
            edits.push(CategoryEdit::Insert {
                name: name.clone(),
                nexus_id: remote.nexus_id,
                nexus_name: name,
            });
        }
    }
    edits
}

/// The Nexus category for `nexus_category_id`, or Uncategorized when the id is
/// missing or not in the cache yet.
pub fn category_for_mod(
    categories: &[Category],
    nexus_category_id: Option<u64>,
) -> Option<CategoryId> {
    if let Some(id) = nexus_category_id.filter(|id| *id > 0)
        && let Some(found) = categories
            .iter()
            .find(|category| category.kind == CategoryKind::Nexus && category.nexus_id == Some(id))
    {
        return Some(found.id);
    }
    categories
        .iter()
        .find(|category| category.kind == CategoryKind::Uncategorized)
        .map(|category| category.id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackfillBudget {
    /// Spend one request on `GET /games/{domain}.json` before any mod lookup.
    pub refresh_list: bool,
    /// How many `mod_info` calls to make afterwards.
    pub lookups: usize,
}

/// How many Nexus calls one backfill pass may spend.
///
/// A known hourly or daily remainder at or below [`BACKFILL_QUOTA_FLOOR`]
/// spends nothing. When both remainders are still unknown, the pass spends a
/// single call. A stale category list takes the first call; mod lookups use
/// what is left, capped at [`BACKFILL_MAX_LOOKUPS`].
pub fn backfill_budget(
    hourly_remaining: Option<u64>,
    daily_remaining: Option<u64>,
    pending: usize,
    list_fresh: bool,
) -> BackfillBudget {
    let spendable = match (hourly_remaining, daily_remaining) {
        (None, None) => 1,
        (hourly, daily) => {
            let tightest = match (hourly, daily) {
                (Some(hourly), Some(daily)) => hourly.min(daily),
                (Some(hourly), None) => hourly,
                (None, Some(daily)) => daily,
                (None, None) => unreachable!(),
            };
            if tightest <= BACKFILL_QUOTA_FLOOR {
                0
            } else {
                usize::try_from(tightest - BACKFILL_QUOTA_FLOOR).unwrap_or(usize::MAX)
            }
        }
    };
    if spendable == 0 || (pending == 0 && list_fresh) {
        return BackfillBudget {
            refresh_list: false,
            lookups: 0,
        };
    }
    let refresh_list = !list_fresh;
    let after_list = spendable.saturating_sub(usize::from(refresh_list));
    let lookups = after_list.min(BACKFILL_MAX_LOOKUPS).min(pending);
    BackfillBudget {
        refresh_list,
        lookups,
    }
}

pub fn list_is_fresh(synced_at: Option<i64>, now: i64) -> bool {
    synced_at
        .is_some_and(|synced| now.saturating_sub(synced) < CATEGORY_LIST_TTL_SECS && now >= synced)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nexus(id: CategoryId, nexus_id: u64, name: &str, renamed: bool) -> Category {
        Category {
            id,
            game: GameId::new("skyrimse"),
            name: name.into(),
            nexus_id: Some(nexus_id),
            nexus_name: Some(name.into()),
            renamed,
            kind: CategoryKind::Nexus,
        }
    }

    #[test]
    fn sync_inserts_new_categories_and_keeps_a_rename() {
        let tweaks = Category {
            id: 2,
            game: GameId::new("skyrimse"),
            name: "My tweaks".into(),
            nexus_id: None,
            nexus_name: None,
            renamed: false,
            kind: CategoryKind::User,
        };
        // The renamed row's stored Nexus name differs from the display name.
        let mut armour = nexus(1, 10, "Armour", true);
        armour.nexus_name = Some("Armour".into());
        armour.name = "Clothing".into();
        let existing = [armour, tweaks];

        let edits = plan_category_sync(
            &existing,
            &[
                RemoteCategory {
                    nexus_id: 10,
                    name: "Armor".into(),
                },
                RemoteCategory {
                    nexus_id: 11,
                    name: "  Magic  ".into(),
                },
                RemoteCategory {
                    nexus_id: 0,
                    name: "Ignored".into(),
                },
            ],
        );
        assert_eq!(
            edits,
            vec![
                CategoryEdit::Refresh {
                    id: 1,
                    name: "Clothing".into(),
                    nexus_name: "Armor".into(),
                    renamed: true,
                },
                CategoryEdit::Insert {
                    name: "Magic".into(),
                    nexus_id: 11,
                    nexus_name: "Magic".into(),
                },
            ]
        );
    }

    #[test]
    fn sync_clears_the_rename_when_the_user_matches_nexus_again() {
        let mut row = nexus(1, 10, "Armour", true);
        row.name = "Armor".into();
        row.nexus_name = Some("Armour".into());
        let edits = plan_category_sync(
            &[row],
            &[RemoteCategory {
                nexus_id: 10,
                name: "Armor".into(),
            }],
        );
        assert_eq!(
            edits,
            vec![CategoryEdit::Refresh {
                id: 1,
                name: "Armor".into(),
                nexus_name: "Armor".into(),
                renamed: false,
            }]
        );
    }

    #[test]
    fn mapping_uses_the_nexus_id_and_falls_back() {
        let categories = vec![
            nexus(5, 29, "Armour", false),
            Category {
                id: 9,
                game: GameId::new("skyrimse"),
                name: UNCATEGORIZED_NAME.into(),
                nexus_id: None,
                nexus_name: None,
                renamed: false,
                kind: CategoryKind::Uncategorized,
            },
        ];
        assert_eq!(category_for_mod(&categories, Some(29)), Some(5));
        assert_eq!(category_for_mod(&categories, Some(999)), Some(9));
        assert_eq!(category_for_mod(&categories, None), Some(9));
        assert_eq!(category_for_mod(&categories, Some(0)), Some(9));
    }

    #[test]
    fn backfill_stays_under_the_quota_floor() {
        assert_eq!(
            backfill_budget(Some(20), Some(500), 10, false),
            BackfillBudget {
                refresh_list: false,
                lookups: 0
            }
        );
        assert_eq!(
            backfill_budget(Some(500), Some(15), 10, true),
            BackfillBudget {
                refresh_list: false,
                lookups: 0
            }
        );
        assert_eq!(
            backfill_budget(None, None, 8, false),
            BackfillBudget {
                refresh_list: true,
                lookups: 0
            }
        );
        assert_eq!(
            backfill_budget(None, None, 8, true),
            BackfillBudget {
                refresh_list: false,
                lookups: 1
            }
        );
        assert_eq!(
            backfill_budget(Some(100), Some(80), 9, false),
            BackfillBudget {
                refresh_list: true,
                lookups: 4
            }
        );
        assert_eq!(
            backfill_budget(Some(25), None, 9, true),
            BackfillBudget {
                refresh_list: false,
                lookups: 4
            }
        );
        assert_eq!(
            backfill_budget(Some(100), Some(100), 0, true),
            BackfillBudget {
                refresh_list: false,
                lookups: 0
            }
        );
        assert_eq!(
            backfill_budget(Some(100), Some(100), 0, false),
            BackfillBudget {
                refresh_list: true,
                lookups: 0
            }
        );
    }

    #[test]
    fn a_day_old_list_is_stale() {
        assert!(list_is_fresh(
            Some(1_000),
            1_000 + CATEGORY_LIST_TTL_SECS - 1
        ));
        assert!(!list_is_fresh(Some(1_000), 1_000 + CATEGORY_LIST_TTL_SECS));
        assert!(!list_is_fresh(None, 1_000));
    }
}

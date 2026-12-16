//! Cached Nexus update checks and the queue that applies them.

use crate::ctx::{Ctx, lock};
use crate::downloads::{self, DownloadPurpose, Downloads};
use crate::dto::{BrowserGuide, CollectionUpdateView, InstallOutcome, ModUpdateView};
use crate::error::{CmdError, CmdResult};
use crate::install::{self, Unattended};
use hearth_core::store::{CollectionMembership, ModUpdateCheck, Store};
use hearth_core::{GameId, ModId, ModRecord, ModSource, NexusRef};
use hearth_nexus::{NexusClient, NexusError, NxmKey, NxmLink, UpdatePeriod};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{Manager, State};
use tokio::sync::oneshot;

const DAY: u64 = 24 * 60 * 60;
const INTERVAL: u64 = 6 * 60 * 60;
const LAST_CHECK: &str = "mod_updates_last_check";
const RETRY_AFTER: &str = "mod_updates_retry_after";
const OFFLINE: &str = "Couldn't check for updates right now";
const RATE_LIMITED: &str = "Nexus Mods asked Hearth to slow down; it'll try again later";

#[derive(Default)]
pub struct ModUpdates {
    check: tokio::sync::Mutex<()>,
    queue: Mutex<Queue>,
}

#[derive(Default)]
struct Queue {
    running: bool,
    waiting: Option<Waiting>,
}

struct Waiting {
    domain: String,
    mod_id: u64,
    file_id: u64,
    link: Option<oneshot::Sender<NxmKey>>,
}

struct Candidate {
    record: ModRecord,
    nexus: NexusRef,
    installed_id: u64,
    cached: Option<ModUpdateCheck>,
}

struct Offer {
    candidate: Candidate,
    file_id: u64,
    version: Option<String>,
    collection: Option<CollectionMembership>,
}

#[derive(Debug)]
pub struct Replacement {
    pub original: ModRecord,
    // Keeping this alive pauses the update queue while the install wizard is open.
    pub finished: oneshot::Sender<()>,
    /// The player chose to reinstall a mod they already have, rather than
    /// update it: the wizard opens again and the toast says so.
    pub reinstall: bool,
}

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn candidates(store: &Store, game: &GameId) -> CmdResult<Vec<Candidate>> {
    let mut out = Vec::new();
    for record in store.mods_for_game(game)? {
        let Some(ModSource::Nexus(nexus)) = record.source.as_ref() else {
            continue;
        };
        let Some(installed_id) = nexus.file_id.filter(|&id| id > 0 && nexus.mod_id > 0) else {
            continue;
        };
        let nexus = nexus.clone();
        let cached = store
            .mod_update_check(record.id)?
            .filter(|row| row.installed_file_id == installed_id);
        out.push(Candidate {
            record,
            nexus,
            installed_id,
            cached,
        });
    }
    Ok(out)
}

fn offers(store: &Store, game: &GameId) -> CmdResult<Vec<Offer>> {
    let mut offers = Vec::new();
    for candidate in candidates(store, game)? {
        if let Some(cached) = &candidate.cached
            && let Some(file_id) = cached.file_id
        {
            offers.push(Offer {
                file_id,
                version: cached.version.clone(),
                collection: store.collection_membership(candidate.record.id)?,
                candidate,
            });
        }
    }
    Ok(offers)
}

#[tauri::command]
pub fn list_mod_updates(ctx: State<'_, Ctx>) -> CmdResult<Vec<ModUpdateView>> {
    let store = ctx.store();
    let mut updates = Vec::new();
    for game in store.installs()? {
        updates.extend(
            offers(&store, &game.game)?
                .into_iter()
                .map(|offer| ModUpdateView {
                    mod_id: offer.candidate.record.id,
                    game: game.game.clone(),
                    file_id: offer.file_id,
                    version: offer.version,
                    collection: offer.collection.map(|collection| CollectionUpdateView {
                        name: collection.name,
                        tested_version: collection.tested_version,
                    }),
                }),
        );
    }
    Ok(updates)
}

fn period(now: u64, last: u64) -> Option<UpdatePeriod> {
    // Leave some overlap with the feed's rolling windows.
    match now.saturating_sub(last) {
        age if age < DAY - 3600 => Some(UpdatePeriod::Day),
        age if age < 6 * DAY => Some(UpdatePeriod::Week),
        age if age < 27 * DAY => Some(UpdatePeriod::Month),
        _ => None,
    }
}

async fn quota(client: &NexusClient) -> Result<(), NexusError> {
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    let limits = client.rate_limits().await;
    let now = seconds();
    let low = |remaining: Option<u64>, reset: Option<&str>| {
        let end = reset
            .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
            .and_then(|time| u64::try_from(time.unix_timestamp()).ok());
        remaining.is_some_and(|n| n <= 2) && end.is_some_and(|end| now < end)
    };
    // When the daily allowance runs out Nexus falls back to the hourly one.
    if low(limits.daily_remaining, limits.daily_reset.as_deref())
        && low(limits.hourly_remaining, limits.hourly_reset.as_deref())
    {
        return Err(NexusError::RateLimited);
    }
    Ok(())
}

async fn check_domain(
    ctx: &Ctx,
    client: &NexusClient,
    domain: &str,
    mods: BTreeMap<u64, Vec<Candidate>>,
    now: u64,
) -> CmdResult<()> {
    let oldest = mods
        .values()
        .flatten()
        .filter_map(|m| m.cached.as_ref().map(|c| c.checked_at))
        .min();
    let recent: Option<HashMap<_, _>> =
        if let Some(window) = oldest.and_then(|last| period(now, last)) {
            quota(client).await.map_err(|e| check_error(ctx, e))?;
            let updates = client
                .recently_updated(domain, window)
                .await
                .map_err(|e| check_error(ctx, e))?;
            Some(
                updates
                    .into_iter()
                    .map(|update| {
                        (
                            update.mod_id,
                            update
                                .latest_file_update
                                .max(update.latest_mod_activity)
                                .unwrap_or(now),
                        )
                    })
                    .collect(),
            )
        } else {
            None
        };

    for (mod_id, variants) in mods {
        let needs_files = |candidate: &Candidate| match (&recent, &candidate.cached) {
            (Some(recent), Some(cached)) => recent
                .get(&mod_id)
                .is_some_and(|changed| *changed >= cached.checked_at.saturating_sub(300)),
            _ => true,
        };
        let files = if variants.iter().any(needs_files) {
            quota(client).await.map_err(|e| check_error(ctx, e))?;
            let files = match client.mod_files_with_updates(domain, mod_id).await {
                Ok(files) => files,
                Err(NexusError::NotFound(_) | NexusError::Forbidden(_)) => Default::default(),
                Err(e) => return Err(check_error(ctx, e)),
            };
            tokio::time::sleep(Duration::from_millis(100)).await;
            Some(files)
        } else {
            None
        };
        let store = ctx.store();
        for candidate in variants {
            let Some(current) = store.mod_by_id(candidate.record.id)? else {
                continue;
            };
            if current.source != candidate.record.source
                || current.staging_dir != candidate.record.staging_dir
            {
                continue;
            }
            let (file_id, version) = if let Some(files) = &files {
                files
                    .successor(candidate.installed_id)
                    .map(|file| {
                        (
                            Some(file.file_id),
                            file.version.clone().or_else(|| file.mod_version.clone()),
                        )
                    })
                    .unwrap_or_default()
            } else {
                candidate
                    .cached
                    .map(|c| (c.file_id, c.version))
                    .unwrap_or_default()
            };
            store.save_mod_update_check(
                current.id,
                &ModUpdateCheck {
                    installed_file_id: candidate.installed_id,
                    checked_at: now,
                    file_id,
                    version,
                },
            )?;
        }
    }
    Ok(())
}

fn check_error(ctx: &Ctx, error: NexusError) -> CmdError {
    tracing::warn!(%error, "mod update check failed");
    if matches!(error, NexusError::RateLimited) {
        let _ = ctx.store().set_setting(RETRY_AFTER, &(seconds() + 300));
        return CmdError::user(RATE_LIMITED);
    }
    if matches!(error, NexusError::Unauthorized | NexusError::SessionExpired) {
        return crate::nexus::map_nexus(ctx, error);
    }
    CmdError::user(OFFLINE)
}

async fn check(ctx: &Ctx, manual: bool) -> CmdResult<()> {
    let state = ctx.app.state::<ModUpdates>();
    let _check = if manual {
        state.check.lock().await
    } else if let Ok(guard) = state.check.try_lock() {
        guard
    } else {
        return Ok(());
    };
    let client = match ctx.app.state::<crate::nexus::NexusState>().client() {
        Ok(client) => client,
        Err(e) if manual => return Err(e),
        Err(_) => return Ok(()),
    };
    let now = seconds();
    let (domains, slugs) = {
        let store = ctx.store();
        let last: u64 = store.get_setting(LAST_CHECK)?.unwrap_or_default();
        if !manual && now.saturating_sub(last) < INTERVAL {
            return Ok(());
        }
        let retry_after: u64 = store.get_setting(RETRY_AFTER)?.unwrap_or_default();
        if now < retry_after {
            return Err(CmdError::user(RATE_LIMITED));
        }
        let mut domains = BTreeMap::<_, BTreeMap<_, Vec<_>>>::new();
        let mut slugs = BTreeSet::new();
        for game in store.installs()? {
            for m in candidates(&store, &game.game)? {
                domains
                    .entry(m.nexus.domain.to_ascii_lowercase())
                    .or_default()
                    .entry(m.nexus.mod_id)
                    .or_default()
                    .push(m);
            }
            slugs.extend(collection_slugs(&store, &game.game)?);
        }
        if !domains.is_empty() || !slugs.is_empty() {
            store.set_setting(LAST_CHECK, &now)?;
        }
        (domains, slugs)
    };
    let mut result = Ok(());
    for (domain, mods) in domains {
        if let Err(error) = check_domain(ctx, &client, &domain, mods, now).await {
            result = Err(error);
            break;
        }
    }
    if result.is_ok() {
        result = check_collections(ctx, &client, slugs).await;
    }
    ctx.emit("mod-updates-changed", ());
    result
}

/// Installed collections that have a page on Nexus Mods.
fn collection_slugs(store: &Store, game: &GameId) -> CmdResult<BTreeSet<String>> {
    let owned = store.collection_memberships_for_game(game)?;
    let used = store.collection_mods_for_game(game)?;
    Ok(owned
        .into_iter()
        .chain(used)
        .filter_map(|(_, m)| m.slug)
        .filter(|slug| crate::collections::installed::on_nexus(slug))
        .collect())
}

/// Records each installed collection's newest revision, one request per
/// collection, so the Collections page can offer the update without asking.
async fn check_collections(ctx: &Ctx, client: &NexusClient, slugs: BTreeSet<String>) -> CmdResult<()> {
    use crate::collections::installed::LATEST_REVISIONS;
    if slugs.is_empty() {
        return Ok(());
    }
    let mut latest: BTreeMap<String, u64> = ctx.store().get_setting(LATEST_REVISIONS)?.unwrap_or_default();
    latest.retain(|slug, _| slugs.contains(slug));
    let mut result = Ok(());
    for slug in slugs {
        if let Err(error) = quota(client).await {
            result = Err(check_error(ctx, error));
            break;
        }
        match client.collection_revision(&slug, None, true).await {
            Ok(revision) => {
                if let Some(number) = revision.revision_number {
                    latest.insert(slug, number);
                }
            }
            // Hidden or deleted on the site: nothing to offer.
            Err(NexusError::NotFound(_) | NexusError::Forbidden(_)) => {
                latest.remove(&slug);
            }
            Err(error) => {
                result = Err(check_error(ctx, error));
                break;
            }
        }
    }
    ctx.store().set_setting(LATEST_REVISIONS, &latest)?;
    result
}

pub async fn background(ctx: Ctx) {
    tokio::time::sleep(Duration::from_secs(3)).await;
    loop {
        if let Err(error) = check(&ctx, false).await {
            ctx.toast("info", error.to_string(), None);
        }
        // Load the persisted timestamp on every pass so a manual check or a
        // restart counts toward the six-hour interval.
        let last = ctx
            .store()
            .get_setting::<u64>(LAST_CHECK)
            .ok()
            .flatten()
            .unwrap_or(0);
        let wait = INTERVAL.saturating_sub(seconds().saturating_sub(last));
        tokio::time::sleep(Duration::from_secs(wait.max(60))).await;
    }
}

#[tauri::command]
pub async fn check_mod_updates(ctx: State<'_, Ctx>) -> CmdResult<()> {
    check(ctx.inner(), true).await
}

pub fn claim_nxm(ctx: &Ctx, nxm: &NxmLink) -> bool {
    let state = ctx.app.state::<ModUpdates>();
    let mut queue = lock(&state.queue);
    let Some(waiting) = queue.waiting.as_mut() else {
        return false;
    };
    if !waiting.domain.eq_ignore_ascii_case(&nxm.domain)
        || waiting.mod_id != nxm.mod_id
        || waiting.file_id != nxm.file_id
    {
        return false;
    }
    if let Some(key) = nxm.key.clone().filter(|k| k.expires.is_some())
        && let Some(sender) = waiting.link.take()
    {
        let _ = sender.send(key);
    }
    true
}

#[tauri::command]
pub fn cancel_mod_update_guide(ctx: State<'_, Ctx>) {
    let state = ctx.app.state::<ModUpdates>();
    if let Some(waiting) = lock(&state.queue).waiting.as_mut() {
        waiting.link.take();
    }
}

async fn request_click(ctx: &Ctx, offer: &Offer, index: usize, count: usize) -> Option<NxmKey> {
    let state = ctx.app.state::<ModUpdates>();
    let nexus = &offer.candidate.nexus;
    let (sender, receiver) = oneshot::channel();
    lock(&state.queue).waiting = Some(Waiting {
        domain: nexus.domain.clone(),
        mod_id: nexus.mod_id,
        file_id: offer.file_id,
        link: Some(sender),
    });
    let url = crate::collections::files_page(&nexus.domain, nexus.mod_id, offer.file_id);
    ctx.emit("open-browser", serde_json::json!({ "url": url }));
    ctx.emit(
        "mod-update-guide",
        Some(BrowserGuide {
            kind: "update",
            session: String::new(),
            index,
            count,
            mod_name: offer.candidate.record.name.clone(),
        }),
    );
    let result = receiver.await.ok();
    ctx.emit("mod-update-guide", Option::<BrowserGuide>::None);
    result
}

async fn apply(ctx: &Ctx, offer: &Offer, key: Option<&NxmKey>) -> CmdResult<()> {
    let candidate = &offer.candidate;
    let id = downloads::start_nexus_file(
        ctx,
        &candidate.nexus.domain,
        candidate.nexus.mod_id,
        offer.file_id,
        key,
        DownloadPurpose::Update(candidate.record.game.clone()),
    )
    .await?;
    ctx.app.state::<Downloads>().wait_for_archive(id).await?;
    let active = ctx.active()?;
    let (archive, mut meta) = downloads::archive_for_install(ctx, &active, id)?;
    let (finished, wait) = oneshot::channel();
    meta.name = candidate.record.name.clone();
    meta.name_is_guess = false;
    meta.version = offer.version.clone().or(meta.version);
    meta.replacement = Some(Replacement {
        original: candidate.record.clone(),
        finished,
        reinstall: false,
    });
    let outcome = install::install_for(ctx.clone(), active, archive, meta, Unattended::No).await?;
    if !matches!(outcome, InstallOutcome::Installed { .. }) {
        ctx.emit("mod-update-install-outcome", outcome);
        let _ = wait.await;
    }
    Ok(())
}

#[tauri::command]
pub fn start_mod_updates(
    ctx: State<'_, Ctx>,
    mod_id: Option<ModId>,
    confirmed_file_id: Option<u64>,
) -> CmdResult<()> {
    let ctx = ctx.inner().clone();
    let game = ctx.active()?.def.id;
    ctx.app.state::<crate::nexus::NexusState>().client()?;
    let mut offers = offers(&ctx.store(), &game)?;
    if let Some(id) = mod_id {
        offers.retain(|offer| id == offer.candidate.record.id);
        if offers.first().is_some_and(|offer| {
            offer.collection.is_some() && confirmed_file_id != Some(offer.file_id)
        }) {
            return Err(CmdError::user(
                "Review and confirm the collection mod's update before installing it.",
            ));
        }
    } else {
        offers.retain(|offer| offer.collection.is_none());
    }
    if offers.is_empty() {
        return Err(CmdError::user("There are no updates to install."));
    }
    {
        let state = ctx.app.state::<ModUpdates>();
        let mut queue = lock(&state.queue);
        if queue.running {
            return Err(CmdError::user("An update is already in progress."));
        }
        queue.running = true;
    }
    ctx.emit("mod-update-running", true);
    tauri::async_runtime::spawn(async move {
        let state = ctx.app.state::<ModUpdates>();
        let count = offers.len();
        for (index, offer) in offers.iter().enumerate() {
            if ctx.active_game_id().ok().flatten().as_ref() != Some(&game) {
                break;
            }
            let key = if crate::nexus::is_premium(&ctx) {
                None
            } else {
                let Some(key) = request_click(&ctx, offer, index + 1, count).await else {
                    break;
                };
                Some(key)
            };
            if let Err(error) = apply(&ctx, offer, key.as_ref()).await {
                ctx.toast(
                    "error",
                    format!("Couldn't update {}", offer.candidate.record.name),
                    Some(error.to_string()),
                );
            }
            lock(&state.queue).waiting = None;
        }
        *lock(&state.queue) = Queue::default();
        ctx.emit("mod-update-running", false);
    });
    Ok(())
}

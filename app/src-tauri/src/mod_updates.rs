//! Cached Nexus update checks and the queue that applies them.

use crate::ctx::{Ctx, lock};
use crate::downloads::{self, DownloadPurpose, Downloads};
use crate::dto::{AppStateView, BrowserGuide, CollectionUpdateView, InstallOutcome, ModUpdateView};
use crate::error::{CmdError, CmdResult};
use crate::install::{self, Unattended};
use hearth_core::store::{CollectionMembership, ModUpdateCheck, Store};
use hearth_core::{GameId, ModId, ModRecord, ModSource, NexusRef};
use hearth_nexus::{NexusClient, NexusError, NxmKey, NxmLink, UpdatePeriod};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{Manager, State};
use tokio::sync::oneshot;

const DAY: u64 = 24 * 60 * 60;
/// The automatic check asks Nexus at most this often.
const INTERVAL: u64 = 6 * 60 * 60;
const LAST_CHECK: &str = "mod_updates_last_check";
/// When Nexus Mods' request limit lets checks start again.
const RETRY_AFTER: &str = "mod_updates_retry_after";
const UPDATE_HISTORY: &str = "mod_update_history";
const HISTORY_LIMIT: usize = 10;
const OFFLINE: &str = "Couldn't check for updates right now";
/// Settings key for the player's choice: check Nexus Mods automatically (mod
/// updates when Hearth opens, and missing categories). On unless turned off.
pub const AUTOMATIC: &str = "nexus_automatic_checks";

#[derive(Default)]
pub struct ModUpdates {
    check: tokio::sync::Mutex<()>,
    queue: Mutex<Queue>,
    /// The last check stopped at Nexus Mods' request limit.
    limited: AtomicBool,
}

/// Whether Hearth may check Nexus Mods without being asked.
pub fn automatic(store: &Store) -> bool {
    store
        .get_setting::<bool>(AUTOMATIC)
        .ok()
        .flatten()
        .unwrap_or(true)
}

#[tauri::command]
pub fn set_automatic_checks(ctx: State<'_, Ctx>, on: bool) -> CmdResult<AppStateView> {
    ctx.store().set_setting(AUTOMATIC, &on)?;
    crate::games::build_state(&ctx)
}

/// Whether six hours have passed since the last check.
fn due(last: u64, now: u64) -> bool {
    now.saturating_sub(last) >= INTERVAL
}

#[derive(Default)]
struct Queue {
    progress: Option<UpdateProgress>,
    waiting: Option<Waiting>,
    /// The player stopped the queue while it waited for the request limit.
    stop: bool,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
enum Stage {
    Starting,
    Waiting,
    Downloading,
    Installing,
    Choosing,
    /// Waiting for Nexus Mods' request limit to come back.
    Limited,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateProgress {
    game: GameId,
    mod_id: ModId,
    name: String,
    index: usize,
    count: usize,
    stage: Stage,
    download_id: Option<u64>,
    /// While `Limited`: the Unix time the download can start.
    resumes_at: Option<u64>,
}

impl UpdateProgress {
    fn new(offer: &Offer, index: usize, count: usize) -> Self {
        let record = &offer.candidate.record;
        Self {
            game: record.game.clone(),
            mod_id: record.id,
            name: record.name.clone(),
            index,
            count,
            stage: Stage::Starting,
            download_id: None,
            resumes_at: None,
        }
    }

    fn advance(&mut self, ctx: &Ctx, stage: Stage) {
        self.stage = stage;
        lock(&ctx.app.state::<ModUpdates>().queue).progress = Some(self.clone());
        ctx.emit("mod-update-progress", &*self);
    }
}

/// Only the installer can report success, after committing the replacement.
/// A downloaded archive, or even a closed wizard, doesn't mean it installed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum UpdateOutcome {
    Updated { version: Option<String>, enabled: bool },
    DownloadFailed,
    InstallFailed,
    Cancelled,
    Skipped,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateItem {
    mod_id: ModId,
    name: String,
    previous_version: Option<String>,
    previous_file_id: u64,
    file_id: u64,
    #[serde(flatten)]
    outcome: UpdateOutcome,
}

impl UpdateItem {
    fn new(offer: &Offer, outcome: UpdateOutcome) -> Self {
        let record = &offer.candidate.record;
        Self {
            mod_id: record.id,
            name: record.name.clone(),
            previous_version: record.version.clone(),
            previous_file_id: offer.candidate.installed_id,
            file_id: offer.file_id,
            outcome,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateRun {
    game: GameId,
    finished_at: u64,
    items: Vec<UpdateItem>,
}

/// Keep whole batches together. Raw download and installer errors may contain
/// local paths, so history only records which part failed.
fn remember(store: &Store, run: &UpdateRun) -> CmdResult<()> {
    let mut history: Vec<UpdateRun> = store.get_setting(UPDATE_HISTORY)?.unwrap_or_default();
    history.truncate(HISTORY_LIMIT - 1);
    history.insert(0, run.clone());
    store.set_setting(UPDATE_HISTORY, &history)?;
    Ok(())
}

#[derive(Serialize)]
pub struct UpdateActivity {
    progress: Option<UpdateProgress>,
    history: Vec<UpdateRun>,
}

#[tauri::command]
pub fn mod_update_activity(ctx: State<'_, Ctx>) -> CmdResult<UpdateActivity> {
    let progress = lock(&ctx.app.state::<ModUpdates>().queue).progress.clone();
    let history = ctx.store().get_setting(UPDATE_HISTORY)?.unwrap_or_default();
    Ok(UpdateActivity { progress, history })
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
    /// Only queue-driven replacements have a waiting update. Keeping the
    /// sender alive pauses that queue while the install wizard is open.
    pub finished: Option<oneshot::Sender<UpdateOutcome>>,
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
    if let NexusError::RateLimited { retry_at } = error {
        ctx.app.state::<ModUpdates>().limited.store(true, Ordering::Release);
        // Only a real pause is remembered. A background check that stopped
        // to leave requests for the player says nothing about later checks.
        if let Some(at) = retry_at {
            let _ = ctx.store().set_setting(RETRY_AFTER, &at);
        }
        return crate::nexus::limit_error(retry_at);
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
    state.limited.store(false, Ordering::Release);
    let client = match ctx.app.state::<crate::nexus::NexusState>().client() {
        Ok(client) if manual => client,
        // Nobody asked for this one: it leaves the last requests to the player.
        Ok(client) => client.background(),
        Err(e) if manual => return Err(e),
        Err(_) => return Ok(()),
    };
    let now = seconds();
    let (domains, slugs) = {
        let store = ctx.store();
        let last: u64 = store.get_setting(LAST_CHECK)?.unwrap_or_default();
        if !manual && !due(last, now) {
            return Ok(());
        }
        let retry_after: u64 = store.get_setting(RETRY_AFTER)?.unwrap_or_default();
        if now < retry_after {
            state.limited.store(true, Ordering::Release);
            return Err(crate::nexus::limit_error(Some(retry_after)));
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

/// The automatic check, once when Hearth opens: only when the player left
/// automatic checks on and the last check (automatic or not) is six hours old.
/// There's no timer while Hearth stays open; Check for updates asks any time.
pub async fn background(ctx: Ctx) {
    tokio::time::sleep(Duration::from_secs(3)).await;
    if !automatic(&ctx.store()) {
        return;
    }
    if let Err(error) = check(&ctx, false).await {
        if ctx.app.state::<ModUpdates>().limited.load(Ordering::Acquire) {
            // Nexus's limit, or the reserve left for the player: not worth
            // interrupting them about a check they didn't ask for.
            tracing::info!(%error, "automatic update check stopped at the request limit");
        } else {
            ctx.toast("info", error.to_string(), None);
        }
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

/// Stops Update all while it waits for Nexus Mods' request limit. Updates
/// that haven't started stay available.
#[tauri::command]
pub fn stop_mod_updates(ctx: State<'_, Ctx>) {
    let state = ctx.app.state::<ModUpdates>();
    let mut queue = lock(&state.queue);
    if queue.progress.is_some() {
        queue.stop = true;
    }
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

async fn apply(
    ctx: &Ctx,
    offer: &Offer,
    key: Option<&NxmKey>,
    progress: &mut UpdateProgress,
) -> CmdResult<UpdateOutcome> {
    progress.advance(ctx, Stage::Downloading);
    let candidate = &offer.candidate;
    let mut waits = 0;
    let id = loop {
        let started = downloads::start_nexus_file(
            ctx,
            &candidate.nexus.domain,
            candidate.nexus.mod_id,
            offer.file_id,
            key,
            DownloadPurpose::Update(candidate.record.game.clone()),
            // The update check already found the new file's version.
            offer.version.clone(),
        )
        .await;
        match started {
            Err(CmdError::RateLimited { .. }) if waits < crate::nexus::LIMIT_WAITS => {
                waits += 1;
                if !wait_for_allowance(ctx, &candidate.record.game, progress).await {
                    return Ok(UpdateOutcome::Skipped);
                }
            }
            started => break started?,
        }
    };
    progress.download_id = Some(id);
    progress.advance(ctx, Stage::Downloading);
    let archive = ctx.app.state::<Downloads>().wait_for_archive(id).await?;
    if matches!(archive, downloads::ArchiveWait::Cancelled) {
        return Ok(UpdateOutcome::Cancelled);
    }
    progress.advance(ctx, Stage::Installing);
    let active = ctx.active()?;
    let (archive, mut meta) = downloads::archive_for_install(ctx, &active, id)?;
    let (finished, wait) = oneshot::channel();
    meta.name = candidate.record.name.clone();
    meta.name_is_guess = false;
    meta.version = offer.version.clone().or(meta.version);
    meta.replacement = Some(Replacement {
        original: candidate.record.clone(),
        finished: Some(finished),
        reinstall: false,
    });
    let outcome = install::install_for(ctx.clone(), active, archive, meta, Unattended::No).await?;
    if !matches!(outcome, InstallOutcome::Installed { .. }) {
        progress.advance(ctx, Stage::Choosing);
        ctx.emit("mod-update-install-outcome", outcome);
    }
    wait.await.map_err(|_| {
        CmdError::user("The installer closed without completing the update. Try again from Mods.")
    })
}

/// Waits while Nexus Mods' request limit holds requests back, showing when
/// the update continues. False when the player stopped the queue or switched
/// games meanwhile.
async fn wait_for_allowance(ctx: &Ctx, game: &GameId, progress: &mut UpdateProgress) -> bool {
    let state = ctx.app.state::<ModUpdates>();
    let nexus = ctx.app.state::<crate::nexus::NexusState>();
    let carry_on = || !lock(&state.queue).stop && ctx.active_game_id().ok().flatten().as_ref() == Some(game);
    while let Some(until) = nexus.paused_until() {
        if !carry_on() {
            return false;
        }
        if progress.resumes_at != Some(until) {
            progress.resumes_at = Some(until);
            progress.advance(ctx, Stage::Limited);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    progress.resumes_at = None;
    progress.advance(ctx, Stage::Downloading);
    carry_on()
}

#[derive(Clone, Serialize)]
struct Finished {
    run: UpdateRun,
    // Keep the original explanation available for this session only.
    errors: BTreeMap<ModId, String>,
    saved: bool,
}

async fn run_queue(ctx: &Ctx, game: GameId, offers: Vec<Offer>) {
    let state = ctx.app.state::<ModUpdates>();
    let mut items = Vec::with_capacity(offers.len());
    let mut errors = BTreeMap::new();
    for (index, offer) in offers.iter().enumerate() {
        if ctx.active_game_id().ok().flatten().as_ref() != Some(&game) || lock(&state.queue).stop {
            break;
        }
        let mut progress = UpdateProgress::new(offer, index + 1, offers.len());
        let key = if crate::nexus::is_premium(ctx) {
            None
        } else {
            progress.advance(ctx, Stage::Waiting);
            let Some(key) = request_click(ctx, offer, progress.index, progress.count).await else {
                items.push(UpdateItem::new(offer, UpdateOutcome::Cancelled));
                break;
            };
            Some(key)
        };
        let mut limited = false;
        let outcome = match apply(ctx, offer, key.as_ref(), &mut progress).await {
            Ok(outcome) => outcome,
            Err(error) => {
                limited = matches!(error, CmdError::RateLimited { .. });
                errors.insert(progress.mod_id, error.to_string());
                if matches!(progress.stage, Stage::Downloading | Stage::Limited) {
                    UpdateOutcome::DownloadFailed
                } else {
                    UpdateOutcome::InstallFailed
                }
            }
        };
        items.push(UpdateItem::new(offer, outcome));
        lock(&state.queue).waiting = None;
        // Nexus Mods kept holding requests back: the rest would only wait too.
        if limited {
            break;
        }
    }
    // A game switch, Stop or cancelling the browser guide ends the batch early.
    // Leave unattempted offers available and account for them in the report.
    for offer in &offers[items.len()..] {
        items.push(UpdateItem::new(offer, UpdateOutcome::Skipped));
    }
    let run = UpdateRun {
        game,
        finished_at: seconds(),
        items,
    };
    let saved = remember(&ctx.store(), &run)
        .inspect_err(|error| tracing::warn!(%error, "couldn't save mod update history"))
        .is_ok();
    let mut queue = lock(&state.queue);
    *queue = Queue::default();
    ctx.emit("mod-update-finished", Finished { run, errors, saved });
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
    let Some(first) = offers.first() else {
        return Err(CmdError::user("There are no updates to install."));
    };
    let progress = UpdateProgress::new(first, 1, offers.len());
    {
        let state = ctx.app.state::<ModUpdates>();
        let mut queue = lock(&state.queue);
        if queue.progress.is_some() {
            return Err(CmdError::user("An update is already in progress."));
        }
        queue.progress = Some(progress.clone());
    }
    ctx.emit("mod-update-progress", progress);
    tauri::async_runtime::spawn(async move { run_queue(&ctx, game, offers).await });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(mod_id: ModId, outcome: UpdateOutcome) -> UpdateItem {
        UpdateItem {
            mod_id,
            name: format!("Example {mod_id}"),
            previous_version: Some("1.0".into()),
            previous_file_id: 41,
            file_id: 42,
            outcome,
        }
    }

    #[test]
    fn automatic_checks_stay_on_until_the_player_turns_them_off() {
        let store = Store::open_in_memory().unwrap();
        assert!(automatic(&store));
        store.set_setting(AUTOMATIC, &false).unwrap();
        assert!(!automatic(&store));
        store.set_setting(AUTOMATIC, &true).unwrap();
        assert!(automatic(&store));
    }

    #[test]
    fn the_automatic_check_waits_six_hours_after_any_check() {
        let now = 10 * DAY;
        assert!(due(0, now));
        assert!(due(now - INTERVAL, now));
        assert!(!due(now - INTERVAL + 1, now));
        // A check recorded "in the future" (the clock went back) isn't due.
        assert!(!due(now + 60, now));
    }

    #[test]
    fn history_keeps_whole_batches_newest_first_after_reopening() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("store.db");
        let store = Store::open(&db).unwrap();
        for n in 1..=HISTORY_LIMIT + 1 {
            let run = UpdateRun {
                game: GameId::new("skyrimse"),
                finished_at: n as u64,
                items: vec![
                    result(1, UpdateOutcome::Updated { version: Some("1.1".into()), enabled: false }),
                    result(2, UpdateOutcome::InstallFailed),
                    result(3, UpdateOutcome::DownloadFailed),
                    result(4, UpdateOutcome::Cancelled),
                    result(5, UpdateOutcome::Skipped),
                ],
            };
            remember(&store, &run).unwrap();
        }
        drop(store);
        let reopened = Store::open(&db).unwrap();
        let history: Vec<UpdateRun> = reopened.get_setting(UPDATE_HISTORY).unwrap().unwrap();
        assert_eq!(history.len(), HISTORY_LIMIT);
        assert_eq!(history[0].finished_at, HISTORY_LIMIT as u64 + 1);
        assert_eq!(history.last().unwrap().finished_at, 2);
        let items = serde_json::to_value(&history[0].items).unwrap();
        assert_eq!(items[0]["previousVersion"], "1.0");
        assert_eq!(items[0]["version"], "1.1");
        assert_eq!(items[0]["enabled"], false);
        assert_eq!(items[0]["previousFileId"], 41);
        assert_eq!(items[0]["fileId"], 42);
        for (i, status) in ["updated", "installFailed", "downloadFailed", "cancelled", "skipped"].iter().enumerate() {
            assert_eq!(items[i]["status"], *status);
            assert_eq!(items[i].get("version").is_some(), i == 0);
        }
    }
}

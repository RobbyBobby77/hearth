//! One-click collection installs.
//!
//! Preview: fetch the revision from Nexus, download + extract the (small)
//! collection archive, parse its `collection.json`, and show exactly what will
//! happen. Install: a driver task walks the plan phase by phase — start
//! downloads (premium: automatic; free: the user clicks "Slow download" in the
//! embedded browser, which we catch as an nxm link), install each archive with
//! the author's FOMOD choices, deploy, then apply the author's mod order and
//! load order.

pub(crate) mod archive;
pub mod installed;
mod persistence;
#[cfg(test)]
mod tests;

use self::archive::{
    SessionCancel, bundle_paths, bundled_archive, cache_local_archive, find_manifest, read_manifest,
    restore_archive,
};
use crate::ctx::{ActiveGame, Ctx, blocking, lock};
use crate::downloads::CollectionTag;
use crate::dto::{
    CollectionItemProgress, CollectionItemState, CollectionModView, CollectionPreview,
    CollectionProgress, CollectionSourceKindView, CollectionStage,
};
use crate::error::{CmdError, CmdResult};
use crate::install::{InstallMeta, Unattended};
use hearth_collections::{InstallPlan, InstalledModInfo, Manifest, ModKey, PlannedMod, Source};
use hearth_core::store::CollectionMembership;
use hearth_core::{GameDef, GameFamily, GameId, ModId, ModRecord, ModSource, ProfileId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{Manager, State};
use tokio::sync::Notify;

/// A collection that has been previewed: its manifest and extracted archive.
#[derive(Serialize, Deserialize)]
struct Prepared {
    slug: String,
    revision: u64,
    domain: String,
    game: GameDef,
    name: String,
    author: String,
    summary: String,
    image: Option<String>,
    adult: bool,
    manifest: Manifest,
    /// Stable cache location. A published generation provides the actual tree.
    extracted: PathBuf,
}

impl Prepared {
    fn membership(&self, version: Option<String>) -> CollectionMembership {
        CollectionMembership {
            slug: Some(self.slug.clone()),
            revision: Some(self.revision),
            name: self.name.clone(),
            tested_version: version.filter(|v| !v.is_empty()),
        }
    }
}

impl Collections {
    pub(crate) fn membership_by_session(&self) -> HashMap<String, CollectionMembership> {
        lock(&self.sessions)
            .iter()
            .map(|(id, session)| (id.clone(), session.prepared.membership(None)))
            .collect()
    }
}

#[derive(Serialize, Deserialize)]
struct Item {
    key: String,
    planned: PlannedMod,
    phase: u32,
    state: CollectionItemState,
    received: u64,
    total: Option<u64>,
    error: Option<String>,
    url: Option<String>,
    download: Option<u64>,
    installed_mod: Option<ModId>,
    /// The waiting install when the archive needs the player to pick its mod
    /// folder. Install sessions don't survive a restart, so neither does this.
    #[serde(skip)]
    root: Option<crate::dto::RootChoiceView>,
}

const ROOT_NOTE: &str = "Firefellow couldn't tell which folder holds this mod. Click Choose folder to pick it, or Skip.";

#[derive(Serialize, Deserialize)]
struct Session {
    id: String,
    prepared: Arc<Prepared>,
    plan: InstallPlan,
    items: Vec<Item>,
    phases: Vec<u32>,
    phase_pos: usize,
    stage: CollectionStage,
    error: Option<String>,
    updated_at: u64,
    #[serde(default)]
    target_profile: Option<ProfileId>,
    #[serde(skip)]
    paused: bool,
    #[serde(skip)]
    driving: bool,
    #[serde(skip)]
    active: Option<ActiveGame>,
    #[serde(skip)]
    notify: Arc<Notify>,
    #[serde(skip)]
    cancel: Arc<SessionCancel>,
    /// Total site clicks needed in the current phase (for "N of M").
    #[serde(skip)]
    guide_total: usize,
    /// While Nexus Mods' request limit holds downloads back: when they continue.
    #[serde(skip)]
    limited_until: Option<u64>,
}

pub struct Collections {
    prepared: Mutex<HashMap<(String, u64), Arc<Prepared>>>,
    sessions: Mutex<HashMap<String, Session>>,
    persistence: persistence::Checkpoints,
    prepare_lock: tokio::sync::Mutex<()>,
}

impl Session {
    fn finished(&self) -> bool {
        matches!(
            self.stage,
            CollectionStage::Done | CollectionStage::Failed | CollectionStage::Cancelled
        )
    }

    fn running(&self) -> bool {
        !self.paused && !self.finished()
    }

    fn check_profile(&mut self, selected: ProfileId) -> CmdResult<()> {
        if self.target_profile == Some(selected) {
            return Ok(());
        }
        let message = "Select the profile where you started this collection before resuming it.";
        self.paused = true;
        self.active = None;
        self.error = Some(message.into());
        Err(CmdError::user(message))
    }
}

impl Collections {
    /// Called with the profile-files lock held, which also serializes starts and resumes.
    pub(crate) fn allow_profile_change(&self, game: &GameId) -> CmdResult<()> {
        if lock(&self.sessions)
            .values()
            .any(|s| &s.prepared.game.id == game && (s.running() || s.driving))
        {
            return Err(CmdError::user(
                "Finish, pause or cancel the collection install before changing profiles.",
            ));
        }
        Ok(())
    }
}

/// Keep profile changes blocked until in-flight deployment and plugin writes finish,
/// even if the user cancels while an operation is already running.
struct DriverGuard<'a>(&'a Collections, &'a str);

impl Drop for DriverGuard<'_> {
    fn drop(&mut self) {
        if let Some(session) = lock(&self.0.sessions).get_mut(self.1) {
            session.driving = false;
        }
    }
}

fn is_terminal(s: CollectionItemState) -> bool {
    matches!(
        s,
        CollectionItemState::Installed | CollectionItemState::Skipped | CollectionItemState::Failed
    )
}

pub(crate) fn files_page(domain: &str, mod_id: u64, file_id: u64) -> String {
    // `nmm=1` opens the file's "Mod Manager Download" page with the Slow
    // download button, which produces an nxm:// link we catch.
    format!("https://www.nexusmods.com/{domain}/mods/{mod_id}?tab=files&file_id={file_id}&nmm=1")
}

fn source_kind(s: &Source) -> CollectionSourceKindView {
    match s {
        Source::Nexus { .. } => CollectionSourceKindView::Nexus,
        Source::Bundle { .. } => CollectionSourceKindView::Bundle,
        Source::Browse { .. } => CollectionSourceKindView::Browse,
        Source::Direct { .. } => CollectionSourceKindView::Direct,
        Source::Manual { .. } => CollectionSourceKindView::Manual,
    }
}

fn progress(s: &Session) -> CollectionProgress {
    CollectionProgress {
        session: s.id.clone(),
        name: s.prepared.name.clone(),
        phase: s.phase_pos as u32,
        phases: s.phases.len().max(1) as u32,
        stage: if s.paused {
            CollectionStage::Paused
        } else {
            s.stage
        },
        error: s.error.clone(),
        limited_until: s.limited_until.filter(|_| s.running()),
        items: s
            .items
            .iter()
            .map(|i| CollectionItemProgress {
                key: i.key.clone(),
                name: i.planned.name.clone(),
                state: if (s.paused || s.finished()) && !is_terminal(i.state) {
                    CollectionItemState::Pending
                } else {
                    i.state
                },
                received: i.received,
                total: i.total,
                error: i.error.clone(),
                url: i.url.clone(),
                needs_root: i.root.is_some(),
                needs_click: s.running() && needs_click(i),
            })
            .collect(),
    }
}

/// What "Open next download" opens: a Nexus file page where a free account
/// clicks Slow download. Kept in one place so the button and its count agree.
fn needs_click(i: &Item) -> bool {
    i.state == CollectionItemState::WaitingUser
        && i.root.is_none()
        && matches!(i.planned.source, Source::Nexus { .. })
}

/// An item keeps its folder-choice install only while it waits for the player
/// in a running session. Returns the installs nothing can finish any more.
fn take_abandoned_roots(s: &mut Session) -> Vec<String> {
    let running = s.running();
    s.items
        .iter_mut()
        .filter(|i| !running || i.state != CollectionItemState::WaitingUser)
        .filter_map(|i| i.root.take())
        .map(|root| root.session)
        .collect()
}

/// Runs `f` on a session and pushes the new state to the UI.
fn with_session<R>(ctx: &Ctx, id: &str, f: impl FnOnce(&mut Session) -> R) -> Option<R> {
    let cols = ctx.app.state::<Collections>();
    let mut sessions = lock(&cols.sessions);
    let s = sessions.get_mut(id)?;
    let r = f(s);
    for install in take_abandoned_roots(s) {
        crate::install::discard_session(ctx, &install);
    }
    s.updated_at = persistence::now();
    let p = progress(s);
    s.notify.notify_waiters();
    cols.persistence.dirty.notify_one();
    ctx.emit("collection", p);
    Some(r)
}

fn with_running<R>(ctx: &Ctx, id: &str, f: impl FnOnce(&mut Session) -> R) -> Option<R> {
    with_session(ctx, id, |s| s.running().then(|| f(s))).flatten()
}

/// Checks without telling the UI, unlike [`with_running`].
fn is_running(ctx: &Ctx, id: &str) -> bool {
    lock(&ctx.app.state::<Collections>().sessions)
        .get(id)
        .is_some_and(Session::running)
}

/// The version the collection lists for an item, when it names one.
pub(crate) fn planned_version(ctx: &Ctx, tag: &CollectionTag) -> Option<String> {
    lock(&ctx.app.state::<Collections>().sessions)
        .get(&tag.session)?
        .items
        .iter()
        .find(|i| i.key == tag.key)
        .map(|i| i.planned.version.trim().to_string())
        .filter(|version| !version.is_empty())
}

/// Waits while Nexus Mods' request limit holds requests back, showing the
/// player when the collection continues. False if the session stopped.
async fn wait_for_allowance(ctx: &Ctx, id: &str) -> bool {
    let nexus = ctx.app.state::<crate::nexus::NexusState>();
    let mut shown = None;
    let running = loop {
        let until = nexus.paused_until();
        if until != shown {
            shown = until;
            if with_running(ctx, id, |s| s.limited_until = until).is_none() {
                break false;
            }
        } else if !is_running(ctx, id) {
            break false;
        }
        if until.is_none() {
            break true;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    if shown.is_some() {
        with_session(ctx, id, |s| s.limited_until = None);
    }
    running
}

/// Nexus Mods kept holding requests back after several waits: pause rather
/// than fail the rest. Resume picks up every mod that hasn't installed.
fn pause_for_limit(ctx: &Ctx, id: &str, retry_at: Option<u64>) {
    let now = crate::nexus::unix_now();
    let when = match retry_at.filter(|&at| at > now) {
        Some(at) => crate::nexus::wait_phrase(at - now),
        None => "in a few minutes".to_string(),
    };
    let message = format!(
        "Nexus Mods is still limiting requests from your account, so Firefellow paused this collection. Resume it {when}."
    );
    let paused = with_running(ctx, id, |s| {
        s.paused = true;
        s.active = None;
        s.error = Some(message.clone());
    });
    if paused.is_some() {
        ctx.emit("browser-guide", Option::<crate::dto::BrowserGuide>::None);
        ctx.toast("info", "Collection paused", Some(message));
    }
}

fn staged_mods(ctx: &Ctx, game: &GameId) -> CmdResult<Vec<ModRecord>> {
    let mods = ctx.store().mods_for_game(game)?;
    Ok(mods
        .into_iter()
        .filter(|m| m.staging_dir.is_dir())
        .collect())
}

fn installed_infos(mods: &[ModRecord]) -> Vec<InstalledModInfo> {
    mods.iter()
        .map(|m| {
            let (mod_id, file_id) = match &m.source {
                Some(ModSource::Nexus(n)) => (Some(n.mod_id), n.file_id),
                _ => (None, None),
            };
            InstalledModInfo {
                mod_id: m.id,
                md5: None,
                nexus_mod_id: mod_id,
                nexus_file_id: file_id,
                logical_name: None,
                version: m.version.clone(),
            }
        })
        .collect()
}

// ---- preview -------------------------------------------------------------

async fn prepare(ctx: &Ctx, slug: &str, revision: Option<u64>) -> CmdResult<Arc<Prepared>> {
    if !slug
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(CmdError::user("Invalid collection slug."));
    }
    let client = ctx.app.state::<crate::nexus::NexusState>().client()?;
    let rev = client
        .collection_revision(slug, revision, true)
        .await
        .map_err(|error| crate::nexus::map_nexus(ctx, error))?;
    let revision = rev.revision_number.or(revision).unwrap_or(0);
    let domain = rev
        .collection
        .game
        .as_ref()
        .and_then(|g| g.domain_name.clone())
        .unwrap_or_default()
        .to_lowercase();
    let game = collection_game(ctx, &domain)?;
    let cols = ctx.app.state::<Collections>();
    let _guard = cols.prepare_lock.lock().await;
    // The cached preview is for one game; switching to another game that
    // shares the domain prepares again (the extracted archive is reused).
    if let Some(p) = lock(&cols.prepared).get(&(slug.to_string(), revision))
        && p.game.id == game.id
        && find_manifest(&p.extracted).is_some()
    {
        return Ok(p.clone());
    }

    // Download the collection archive itself (manifest + bundled files).
    let dir = ctx
        .paths
        .temp()
        .join("collections")
        .join(format!("{slug}-{revision}"));
    let extracted = dir.join("x");
    let manifest = match read_manifest(&extracted).await {
        Ok(manifest) => manifest,
        Err(error @ CmdError::CollectionManifestTooLarge) => return Err(error),
        Err(_) => restore_archive(ctx, &extracted, slug, revision, rev.download_link.clone(), None).await?,
    };

    let prepared = Arc::new(Prepared {
        slug: slug.to_string(),
        revision,
        domain,
        game,
        name: Some(rev.collection.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| manifest.info.name.clone()),
        author: rev
            .collection
            .user
            .as_ref()
            .map(|u| u.name.clone())
            .unwrap_or_else(|| manifest.info.author.clone()),
        summary: rev
            .collection
            .summary
            .clone()
            .unwrap_or_else(|| manifest.info.description.clone()),
        image: rev
            .collection
            .tile_image
            .as_ref()
            .and_then(|t| t.url.clone()),
        adult: rev.adult_content,
        manifest,
        extracted,
    });
    lock(&cols.prepared).insert((slug.to_string(), revision), prepared.clone());
    Ok(prepared)
}

fn preview_of(ctx: &Ctx, p: &Prepared) -> CmdResult<CollectionPreview> {
    // Preview everything, optional mods included, and what's already installed.
    let all_optional: HashSet<ModKey> = p.manifest.mod_keys().into_iter().collect();
    let full = hearth_collections::plan(&p.manifest, &all_optional)?;
    let required = hearth_collections::plan(&p.manifest, &HashSet::new())?;
    let installed: HashSet<String> = hearth_collections::match_existing(
        &full,
        &installed_infos(&staged_mods(ctx, &p.game.id)?),
    )
    .into_iter()
    .map(|(k, _)| k.0)
    .collect();
    let authors: HashMap<String, Option<String>> = p
        .manifest
        .mod_keys()
        .into_iter()
        .zip(p.manifest.mods.iter())
        .map(|(k, m)| (k.0, m.author.clone()))
        .collect();
    let mods = full
        .phases
        .iter()
        .flat_map(|ph| ph.mods.iter().map(move |m| (ph.index, m)))
        .map(|(phase, m)| CollectionModView {
            key: m.key.0.clone(),
            name: m.name.clone(),
            version: Some(m.version.clone()).filter(|v| !v.is_empty()),
            author: authors.get(&m.key.0).cloned().flatten(),
            optional: m.optional,
            source: source_kind(&m.source),
            size_bytes: m.download_size,
            phase,
            instructions: m.instructions.clone(),
            already_installed: installed.contains(&m.key.0),
        })
        .collect();
    Ok(CollectionPreview {
        slug: p.slug.clone(),
        revision: p.revision,
        name: p.name.clone(),
        author: p.author.clone(),
        summary: p.summary.clone(),
        image: p.image.clone(),
        game_id: p.game.id.to_string(),
        game_name: p.game.name.clone(),
        adult: p.adult,
        total_bytes: hearth_collections::requirements_summary(&required).total_download_bytes,
        mods,
        can_auto_download: crate::nexus::is_premium(ctx),
    })
}

#[tauri::command]
pub async fn collection_preview(ctx: State<'_, Ctx>, input: String) -> CmdResult<CollectionPreview> {
    let ctx = ctx.inner().clone();
    let r = hearth_nexus::parse_collection_url(&input)
        .ok_or_else(|| CmdError::user("That doesn't look like a Nexus Mods collection link."))?;
    let p = prepare(&ctx, &r.slug, r.revision).await?;
    preview_of(&ctx, &p)
}

/// Opens a collection archive saved on disk (a Hearth export, or a Vortex zip/7z).
#[tauri::command]
pub async fn collection_open_file(ctx: State<'_, Ctx>, path: String) -> CmdResult<CollectionPreview> {
    let ctx = ctx.inner().clone();
    let archive = PathBuf::from(path.trim());
    if !archive.is_file() {
        return Err(CmdError::user("That collection file is missing."));
    }
    let slug = format!("local-{}", uuid::Uuid::new_v4().simple());
    let extracted = ctx.paths.temp().join("collections").join(&slug).join("x");
    let manifest = cache_local_archive(&ctx, &archive, &extracted, false, None).await?;
    let domain = manifest.info.domain_name.trim().to_ascii_lowercase();
    let game = if domain.is_empty() {
        ctx.active()?.def
    } else {
        collection_game(&ctx, &domain)?
    };
    if ctx.store().install(&game.id)?.is_none() {
        return Err(CmdError::user(format!("Set up {} before installing this collection.", game.name)));
    }
    let prepared = Arc::new(Prepared {
        slug: slug.clone(),
        revision: 1,
        domain: if domain.is_empty() { game.nexus_domain.clone() } else { domain },
        game,
        name: manifest.info.name.clone(),
        author: manifest.info.author.clone(),
        summary: manifest.info.description.clone(),
        image: None,
        adult: false,
        manifest,
        extracted,
    });
    lock(&ctx.app.state::<Collections>().prepared)
        .insert((prepared.slug.clone(), prepared.revision), prepared.clone());
    preview_of(&ctx, &prepared)
}

// ---- install ---------------------------------------------------------------

fn select_game(ctx: &Ctx, game: &GameId) -> CmdResult<ActiveGame> {
    let active = ctx.active_for(game)?;
    let changed = {
        let store = ctx.store();
        if store.get_setting::<GameId>("active_game")?.as_ref() == Some(game) {
            false
        } else {
            crate::assistant::expire_approvals(&store)?;
            store.set_setting("active_game", game)?;
            true
        }
    };
    if changed {
        ctx.emit("state-changed", crate::games::build_state(ctx).ok());
        ctx.emit("mods-changed", ());
    }
    Ok(active)
}

async fn checkpoint(ctx: &Ctx) -> CmdResult<()> {
    let app = ctx.app.clone();
    blocking(move || Ok(app.state::<Collections>().save()?)).await
}

#[tauri::command]
pub async fn collection_install(
    ctx: State<'_, Ctx>,
    slug: String,
    revision: u64,
    optional: Vec<String>,
) -> CmdResult<CollectionProgress> {
    let ctx = ctx.inner().clone();
    let prepared = lock(&ctx.app.state::<Collections>().prepared)
        .get(&(slug.clone(), revision))
        .cloned()
        .ok_or_else(|| CmdError::user("Preview the collection again before installing."))?;

    let include: HashSet<ModKey> = optional.into_iter().map(ModKey).collect();
    let plan = hearth_collections::plan(&prepared.manifest, &include)?;
    let existing: HashMap<String, ModId> = hearth_collections::match_existing(
        &plan,
        &installed_infos(&staged_mods(&ctx, &prepared.game.id)?),
    )
    .into_iter()
    .map(|(k, id)| (k.0, id))
    .collect();
    let items: Vec<Item> = plan
        .phases
        .iter()
        .flat_map(|ph| ph.mods.iter().map(move |m| (ph.index, m)))
        .map(|(phase, m)| {
            let installed = existing.get(&m.key.0).copied();
            Item {
                key: m.key.0.clone(),
                planned: m.clone(),
                phase,
                state: if installed.is_some() {
                    CollectionItemState::Installed
                } else {
                    CollectionItemState::Pending
                },
                received: 0,
                total: m.download_size,
                error: None,
                url: None,
                download: None,
                installed_mod: installed,
                root: None,
            }
        })
        .collect();
    let phases: Vec<u32> = plan.phases.iter().map(|p| p.index).collect();
    let id = uuid::Uuid::new_v4().to_string();
    let cols = ctx.app.state::<Collections>();
    let (active, p) = {
        let _files = lock(&ctx.profile_files_lock);
        let active = select_game(&ctx, &prepared.game.id)?;
        let session = Session {
            id: id.clone(),
            prepared,
            plan,
            items,
            phases,
            phase_pos: 0,
            stage: CollectionStage::Downloading,
            error: None,
            updated_at: persistence::now(),
            target_profile: Some(active.profile),
            paused: false,
            driving: true,
            active: Some(active.clone()),
            notify: Arc::new(Notify::new()),
            cancel: Arc::default(),
            guide_total: 0,
            limited_until: None,
        };
        let p = progress(&session);
        lock(&cols.sessions).insert(id.clone(), session);
        (active, p)
    };
    if let Err(e) = checkpoint(&ctx).await {
        lock(&cols.sessions).remove(&id);
        cols.persistence.dirty.notify_one();
        return Err(e);
    }
    tauri::async_runtime::spawn(drive(ctx.clone(), id, active, None));
    Ok(p)
}

fn bundle_meta(m: &PlannedMod, archive: PathBuf, prepared: &Prepared) -> InstallMeta {
    InstallMeta {
        name: m.name.clone(),
        version: Some(m.version.clone()).filter(|v| !v.is_empty()),
        source: Some(ModSource::Archive { path: archive }),
        collection: Some(prepared.membership(Some(m.version.clone()))),
        ..Default::default()
    }
}

/// The mod an earlier install of this collection, in any revision, made from
/// a bundled archive of the same name. The archive's cached path changes with
/// every revision, so the collection and the file name identify it instead.
/// Collections opened from a file get a new slug each time, so those match
/// by the collection's name.
fn earlier_bundle<'a>(
    mods: &'a [ModRecord],
    members: &[(ModId, CollectionMembership)],
    prepared: (&str, &str),
    archive: &std::path::Path,
) -> Option<&'a ModRecord> {
    let (slug, name) = prepared;
    let file = archive.file_name()?.to_string_lossy();
    let same_collection = |m: &CollectionMembership| {
        if installed::on_nexus(slug) {
            m.slug.as_deref() == Some(slug)
        } else {
            !m.slug.as_deref().is_some_and(installed::on_nexus) && m.name == name
        }
    };
    let ids: HashSet<ModId> = members.iter().filter(|(_, m)| same_collection(m)).map(|(id, _)| *id).collect();
    mods.iter()
        .filter(|m| ids.contains(&m.id))
        .filter(|m| matches!(&m.source, Some(ModSource::Archive { path })
            if path.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(&file))))
        .min_by_key(|m| m.id)
}

/// [`earlier_bundle`] for the collection being installed. A failed lookup
/// installs the bundle again, as before.
fn reusable_bundle(ctx: &Ctx, prepared: &Prepared, archive: &std::path::Path) -> Option<ModRecord> {
    let found = (|| -> CmdResult<Option<ModRecord>> {
        let mods = staged_mods(ctx, &prepared.game.id)?;
        let store = ctx.store();
        let mut members = store.collection_memberships_for_game(&prepared.game.id)?;
        members.extend(store.collection_mods_for_game(&prepared.game.id)?);
        drop(store);
        Ok(earlier_bundle(&mods, &members, (&prepared.slug, &prepared.name), archive).cloned())
    })();
    found.unwrap_or_else(|error| {
        tracing::warn!(%error, "couldn't look for an earlier install of a bundled mod");
        None
    })
}

fn unattended(m: &PlannedMod) -> Unattended {
    match &m.fomod_choices {
        Some(c) => Unattended::Named(c.clone()),
        None => Unattended::Defaults,
    }
}

/// Starts everything in the current phase that can start on its own.
async fn start_phase(ctx: &Ctx, id: &str, active: &ActiveGame) {
    let premium = crate::nexus::is_premium(ctx);
    let Some((prepared, pending, cancel)) = with_running(ctx, id, |s| {
        let phase = s.phases.get(s.phase_pos).copied().unwrap_or(0);
        let pending: Vec<(String, PlannedMod)> = s
            .items
            .iter()
            .filter(|i| i.phase == phase && i.state == CollectionItemState::Pending)
            .map(|i| (i.key.clone(), i.planned.clone()))
            .collect();
        (s.prepared.clone(), pending, s.cancel.flag.clone())
    }) else {
        return;
    };
    let mut clicks = 0;
    for (key, m) in pending {
        if !is_running(ctx, id) {
            return;
        }
        let tag = CollectionTag {
            session: id.to_string(),
            key: key.clone(),
        };
        let domain = if m.domain_name.is_empty() {
            prepared.domain.clone()
        } else {
            m.domain_name.to_lowercase()
        };
        // Already downloaded (an earlier run, or by hand): install that archive
        // instead of downloading again or asking a free account for a click.
        if let Source::Nexus {
            mod_id,
            file_id,
            md5,
            ..
        } = &m.source
            && let Some(dl) = crate::downloads::find_completed(
                ctx,
                &prepared.game.id,
                *mod_id,
                *file_id,
                md5.as_deref().or(m.md5.as_deref()),
            )
            .await
        {
            tracing::info!(mod_name = %m.name, download = dl, "collection reuses an existing download");
            crate::downloads::tag_for_collection(ctx, dl, &tag);
            if !set_item(ctx, &tag, |i| {
                i.download = Some(dl);
                i.state = CollectionItemState::Downloading;
            }) {
                return;
            }
            let (c, t) = (ctx.clone(), tag.clone());
            tauri::async_runtime::spawn(async move { download_finished(&c, &t, dl).await });
            continue;
        }
        match &m.source {
            Source::Nexus {
                mod_id, file_id, ..
            } if premium => {
                if !set_item(ctx, &tag, |i| i.state = CollectionItemState::Downloading) {
                    return;
                }
                // The collection lists each file's version, so the download
                // needn't ask Nexus Mods for the mod's file list.
                let version = Some(m.version.trim().to_string()).filter(|v| !v.is_empty());
                let mut waits = 0;
                let started = loop {
                    let purpose = crate::downloads::DownloadPurpose::Collection(tag.clone());
                    match crate::downloads::start_nexus_file(
                        ctx, &domain, *mod_id, *file_id, None, purpose, version.clone(),
                    )
                    .await
                    {
                        Err(CmdError::RateLimited { .. }) if waits < crate::nexus::LIMIT_WAITS => {
                            waits += 1;
                            if !wait_for_allowance(ctx, id).await {
                                return;
                            }
                        }
                        started => break started,
                    }
                };
                match started {
                    Ok(dl) => record_download(ctx, &tag, dl),
                    Err(CmdError::RateLimited { retry_at, .. }) => {
                        pause_for_limit(ctx, id, retry_at);
                        return;
                    }
                    Err(e) => fail(ctx, &tag, e.to_string()),
                }
            }
            Source::Nexus {
                mod_id, file_id, ..
            } => {
                clicks += 1;
                let url = files_page(&domain, *mod_id, *file_id);
                set_item(ctx, &tag, |i| {
                    i.state = CollectionItemState::WaitingUser;
                    i.url = Some(url);
                });
            }
            Source::Bundle { path } => {
                // Bundled archives ship inside the collection archive.
                match bundled_archive(&prepared.extracted, path) {
                    Some(archive) => {
                        if !set_item(ctx, &tag, |i| i.state = CollectionItemState::Installing) {
                            return;
                        }
                        let mut meta = bundle_meta(&m, archive.clone(), &prepared);
                        // An earlier revision installed it: keep that mod, or
                        // reinstall it in place when the bundled files changed.
                        meta.reuse = reusable_bundle(ctx, &prepared, &archive);
                        let res = crate::install::install_for_with_cancel(
                            ctx.clone(),
                            active.clone(),
                            archive,
                            meta,
                            unattended(&m),
                            Some(cancel.clone()),
                        )
                        .await;
                        finish_install(ctx, &tag, res);
                    }
                    None => fail(
                        ctx,
                        &tag,
                        "The bundled file is missing from the collection.".into(),
                    ),
                }
            }
            Source::Browse { url, instructions }
            | Source::Manual {
                url: Some(url),
                instructions,
            } => {
                let note = instructions.clone().unwrap_or_else(|| {
                    "Download it from this page, then install it from Mods.".into()
                });
                let url = url.clone();
                set_item(ctx, &tag, |i| {
                    i.state = CollectionItemState::WaitingUser;
                    i.url = Some(url);
                    i.error = Some(note);
                });
            }
            Source::Direct { url } => {
                let url = url.clone();
                set_item(ctx, &tag, |i| {
                    i.state = CollectionItemState::WaitingUser;
                    i.url = Some(url);
                    i.error = Some("Download this file, then install it from Mods.".into());
                });
            }
            Source::Manual {
                url: None,
                instructions,
            } => {
                let note = instructions
                    .clone()
                    .unwrap_or_else(|| "Install this mod manually.".into());
                set_item(ctx, &tag, |i| {
                    i.state = CollectionItemState::WaitingUser;
                    i.error = Some(note);
                });
            }
        }
    }
    with_running(ctx, id, |s| s.guide_total = clicks);
}

fn set_item(ctx: &Ctx, tag: &CollectionTag, f: impl FnOnce(&mut Item)) -> bool {
    with_running(ctx, &tag.session, |s| {
        if let Some(i) = s.items.iter_mut().find(|i| i.key == tag.key) {
            f(i);
            true
        } else {
            false
        }
    })
    .unwrap_or(false)
}

fn record_download(ctx: &Ctx, tag: &CollectionTag, download: u64) {
    if !set_item(ctx, tag, |i| i.download = Some(download)) {
        ctx.app
            .state::<crate::downloads::Downloads>()
            .cancel_by_id(download);
    }
}

fn fail(ctx: &Ctx, tag: &CollectionTag, error: String) {
    tracing::warn!(item = %tag.key, %error, "collection item failed");
    set_item(ctx, tag, |i| {
        i.state = CollectionItemState::Failed;
        i.error = Some(error);
    });
}

fn finish_install(ctx: &Ctx, tag: &CollectionTag, res: CmdResult<crate::dto::InstallOutcome>) {
    match res {
        Ok(crate::dto::InstallOutcome::Installed { r#mod }) => {
            with_session(ctx, &tag.session, |s| {
                if let Some(i) = s
                    .items
                    .iter_mut()
                    .find(|i| i.key == tag.key && i.state == CollectionItemState::Installing)
                {
                    i.state = CollectionItemState::Installed;
                    i.installed_mod = Some(r#mod.id);
                    i.error = None;
                }
            });
        }
        Ok(crate::dto::InstallOutcome::NeedsRoot { session, name, tree }) => {
            let waiting = with_session(ctx, &tag.session, |s| {
                let item = s
                    .items
                    .iter_mut()
                    .find(|i| i.key == tag.key && i.state == CollectionItemState::Installing)?;
                item.state = CollectionItemState::WaitingUser;
                item.error = Some(ROOT_NOTE.into());
                item.root = Some(crate::dto::RootChoiceView { session: session.clone(), name, tree });
                Some(())
            })
            .flatten();
            if waiting.is_none() {
                crate::install::discard_session(ctx, &session);
            }
        }
        // Collections never ask about duplicates, so this is unexpected too.
        Ok(crate::dto::InstallOutcome::Duplicate { session, .. }) => {
            crate::install::discard_session(ctx, &session);
            fail(ctx, tag, "Firefellow couldn't tell whether to reuse the installed copy of this mod. Skip it here, then install it from Mods.".into());
        }
        Ok(crate::dto::InstallOutcome::Fomod { fomod }) => {
            // Collections always pass the installer's choices, so this is unexpected.
            crate::install::discard_session(ctx, &fomod.session);
            fail(
                ctx,
                tag,
                "This mod's installer needs choices the collection didn't record. Skip it here, then install it from Mods.".into(),
            );
        }
        Err(e) => fail(ctx, tag, e.to_string()),
    }
}

/// The install record can reach disk before the collection checkpoint. Match
/// it by its source as well as by any installed ID saved with the item.
fn reconcile(session: &mut Session, mods: &[ModRecord]) {
    let sources: HashMap<_, _> = mods.iter().map(|m| (m.id, m.source.as_ref())).collect();
    let archives: HashMap<_, _> = mods
        .iter()
        .filter_map(|m| match &m.source {
            Some(ModSource::Archive { path }) => Some((path.as_path(), m.id)),
            _ => None,
        })
        .collect();
    let matching_domain: Vec<_> = installed_infos(mods)
        .into_iter()
        .filter(|info| matches!(sources.get(&info.mod_id), Some(Some(ModSource::Nexus(n)))
            if n.domain.eq_ignore_ascii_case(&session.prepared.domain)))
        .collect();
    let matched: HashMap<_, _> =
        hearth_collections::match_existing(&session.plan, &matching_domain)
            .into_iter()
            .collect();

    for item in &mut session.items {
        if matches!(
            item.state,
            CollectionItemState::Skipped | CollectionItemState::Failed
        ) {
            continue;
        }
        let bundle = match &item.planned.source {
            Source::Bundle { path } => Some(bundle_paths(&session.prepared.extracted, path)),
            _ => None,
        };
        let paths = bundle.as_ref().map_or(&[][..], |paths| paths.as_slice());
        let domain = if item.planned.domain_name.is_empty() {
            &session.prepared.domain
        } else {
            &item.planned.domain_name
        };
        item.installed_mod = item
            .installed_mod
            .filter(|id| match (&item.planned.source, sources.get(id).copied().flatten()) {
                (Source::Nexus { mod_id, file_id, .. }, Some(ModSource::Nexus(n))) => {
                    n.domain.eq_ignore_ascii_case(domain)
                        && n.mod_id == *mod_id
                        && n.file_id == Some(*file_id)
                }
                (Source::Bundle { .. }, Some(ModSource::Archive { path })) => paths.contains(path),
                _ => false,
            })
            .or_else(|| matched.get(&item.planned.key).copied().filter(|id| {
                matches!(sources.get(id), Some(Some(ModSource::Nexus(n))) if n.domain.eq_ignore_ascii_case(domain))
            }))
            .or_else(|| paths.iter().find_map(|p| archives.get(p.as_path()).copied()));
        item.state = if item.installed_mod.is_some() {
            CollectionItemState::Installed
        } else {
            CollectionItemState::Pending
        };
        item.download = None;
        item.received = 0;
        item.error = None;
        item.url = None;
    }

    if let Some(pos) = session.phases.iter().position(|phase| {
        session
            .items
            .iter()
            .any(|i| i.phase == *phase && i.state == CollectionItemState::Pending)
    }) {
        if pos <= session.phase_pos {
            session.stage = CollectionStage::Downloading;
        }
        session.phase_pos = session.phase_pos.min(pos);
    }
}

#[tauri::command]
pub async fn collection_resume(ctx: State<'_, Ctx>, session: String) -> CmdResult<()> {
    let ctx = ctx.inner().clone();
    let cols = ctx.app.state::<Collections>();
    let _guard = cols.prepare_lock.lock().await;
    let prepared = lock(&cols.sessions)
        .get(&session)
        .filter(|s| s.paused && !s.driving)
        .map(|s| (s.prepared.clone(), s.cancel.clone()));
    let Some((p, session_cancel)) = prepared else { return Ok(()) };
    {
        let _files = lock(&ctx.profile_files_lock);
        let selected = ctx.active_for(&p.game.id)?.profile;
        with_session(&ctx, &session, |s| -> CmdResult<()> {
            if !s.finished() {
                s.check_profile(selected)?;
            }
            Ok(())
        })
        .transpose()?;
    }
    let c = ctx.clone();
    let game = p.game.id.clone();
    let mods = blocking(move || staged_mods(&c, &game)).await?;
    let needs_archive = with_session(&ctx, &session, |s| {
        if !s.paused {
            return None;
        }
        reconcile(s, &mods);
        Some(s.items.iter().any(|i| {
            i.state == CollectionItemState::Pending
                && matches!(&i.planned.source, Source::Bundle { path } if bundled_archive(&p.extracted, path).is_none())
        }))
    }).flatten();
    let Some(needs_archive) = needs_archive else {
        return Ok(());
    };
    if find_manifest(&p.extracted).is_none() || needs_archive {
        match restore_archive(
            &ctx,
            &p.extracted,
            &p.slug,
            p.revision,
            None,
            Some(session_cancel.clone()),
        )
        .await
        {
            Ok(_) => {}
            Err(CmdError::Install(hearth_install::InstallError::Cancelled)) => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    let cancel = hearth_install::ExtractCancel::new(&ctx.extraction_cancelled, Some(&session_cancel.flag));
    let resume = {
        let _files = lock(&ctx.profile_files_lock);
        let selected = ctx.active_for(&p.game.id)?.profile;
        with_session(&ctx, &session, |s| -> CmdResult<_> {
            // Serialize game selection with the user's cancellation of this session.
            if !s.paused || cancel.is_cancelled() {
                return Ok(None);
            }
            s.check_profile(selected)?;
            let active = select_game(&ctx, &p.game.id)?;
            s.paused = false;
            s.driving = true;
            s.error = None;
            s.active = Some(active.clone());
            Ok(Some((active, (s.phase_pos, s.stage == CollectionStage::Ordering))))
        })
        .transpose()?
        .flatten()
    };
    if let Some((active, resume)) = resume {
        tauri::async_runtime::spawn(drive(ctx.clone(), session, active, Some(resume)));
    }
    Ok(())
}

/// Waits until every item of the current phase is done (or the user cancels).
async fn wait_phase(ctx: &Ctx, id: &str) -> bool {
    loop {
        let Some((done, cancelled, notify)) = ({
            let cols = ctx.app.state::<Collections>();
            let sessions = lock(&cols.sessions);
            sessions.get(id).map(|s| {
                let phase = s.phases.get(s.phase_pos).copied().unwrap_or(0);
                let done = s
                    .items
                    .iter()
                    .filter(|i| i.phase == phase)
                    .all(|i| is_terminal(i.state));
                (done, !s.running(), s.notify.clone())
            })
        }) else {
            return false;
        };
        if cancelled {
            return false;
        }
        if done {
            return true;
        }
        // Woken by any item change; the timeout is only a safety net.
        let _ = tokio::time::timeout(Duration::from_secs(2), notify.notified()).await;
    }
}

async fn drive(ctx: Ctx, id: String, active: ActiveGame, resume: Option<(usize, bool)>) {
    let cols = ctx.app.state::<Collections>();
    let _driver = DriverGuard(&cols, &id);
    let (start, ordering) = resume.unwrap_or((0, false));
    let phases = with_running(&ctx, &id, |s| s.phases.len()).unwrap_or(0);
    let end = if ordering { start } else { phases };
    for pos in start..end {
        if with_running(&ctx, &id, |s| {
            s.phase_pos = pos;
            s.stage = CollectionStage::Downloading;
        })
        .is_none()
        {
            return;
        }
        start_phase(&ctx, &id, &active).await;
        if resume.is_some() {
            open_next(&ctx, &id);
        }
        if !wait_phase(&ctx, &id).await {
            return;
        }
        // Each phase is deployed before the next starts (later phases can
        // depend on files from earlier ones, e.g. FOMOD conditions).
        if with_running(&ctx, &id, |s| s.stage = CollectionStage::Deploying).is_none() {
            return;
        }
        let deploy = match profile_ready(&ctx, &id, &active) {
            Ok(true) => crate::deploy::run_for(ctx.clone(), active.clone()).await,
            Ok(false) => return,
            Err(error) => Err(error),
        };
        if let Err(e) = deploy {
            fail_session(
                &ctx,
                &id,
                "Deployment failed during the collection install",
                e,
            );
            return;
        }
    }
    if with_running(&ctx, &id, |s| s.stage = CollectionStage::Ordering).is_none() {
        return;
    }
    ctx.emit("browser-guide", Option::<crate::dto::BrowserGuide>::None);
    if let Err(e) = apply_order(&ctx, &id, active).await {
        fail_session(&ctx, &id, "Couldn't apply the collection's order", e);
        return;
    }
    let Some((failed, name)) = with_running(&ctx, &id, |s| {
        let failed = s
            .items
            .iter()
            .filter(|i| i.state == CollectionItemState::Failed)
            .count();
        s.stage = if failed == s.items.len() && failed > 0 {
            CollectionStage::Failed
        } else {
            CollectionStage::Done
        };
        (failed, s.prepared.name.clone())
    }) else {
        return;
    };
    ctx.emit("mods-changed", ());
    if failed == 0 {
        ctx.toast(
            "ok",
            format!("{name} is installed"),
            Some("Everything is deployed and ready to play.".into()),
        );
    } else {
        ctx.toast(
            "error",
            format!("{name} installed with {failed} problem(s)"),
            Some("See the Collections page for details.".into()),
        );
    }
}

fn profile_ready(ctx: &Ctx, id: &str, active: &ActiveGame) -> CmdResult<bool> {
    let selected = ctx.active_for(&active.def.id)?.profile;
    let checked = with_running(ctx, id, |s| s.check_profile(selected));
    if let Some(Err(error)) = &checked {
        ctx.emit("browser-guide", Option::<crate::dto::BrowserGuide>::None);
        ctx.toast("info", "Collection paused", Some(error.to_string()));
    }
    Ok(matches!(checked, Some(Ok(()))))
}

fn fail_session(ctx: &Ctx, id: &str, title: &str, error: CmdError) {
    let detail = error.to_string();
    if with_running(ctx, id, |s| {
        s.stage = CollectionStage::Failed;
        s.error = Some(format!("{title}. {detail}"));
    })
    .is_some()
    {
        ctx.emit("browser-guide", Option::<crate::dto::BrowserGuide>::None);
        ctx.toast("error", title, Some(detail));
    }
}

/// Puts the collection's mods in the author's order (after the user's other
/// mods), enables them, deploys, then sets the load order.
async fn apply_order(ctx: &Ctx, id: &str, active: ActiveGame) -> CmdResult<()> {
    if !profile_ready(ctx, id, &active)? {
        return Ok(());
    }
    let Some((order, plugins, archive_order, prepared)) = with_running(ctx, id, |s| {
        let by_key: HashMap<&str, ModId> = s
            .items
            .iter()
            .filter_map(|i| Some((i.key.as_str(), i.installed_mod?)))
            .collect();
        let order: Vec<ModId> = s
            .plan
            .mod_order
            .iter()
            .filter_map(|k| by_key.get(k.0.as_str()).copied())
            .collect();
        // Items missing from mod_order still belong after the user's mods.
        let mut order = order;
        for i in &s.items {
            if let Some(m) = i.installed_mod
                && !order.contains(&m)
            {
                order.push(m);
            }
        }
        (order, s.plan.plugins.clone(), s.plan.archive_order.clone(), s.prepared.clone())
    }) else {
        return Ok(());
    };
    {
        let mut store = ctx.store();
        let rows = store.profile_mods(active.profile)?;
        let mine: HashSet<ModId> = order.iter().copied().collect();
        let mut full: Vec<ModId> = rows
            .iter()
            .map(|r| r.mod_id)
            .filter(|m| !mine.contains(m))
            .collect();
        full.extend(
            order
                .iter()
                .copied()
                .filter(|m| rows.iter().any(|r| r.mod_id == *m)),
        );
        for mut row in rows
            .into_iter()
            .filter(|r| mine.contains(&r.mod_id) && !r.enabled)
        {
            row.enabled = true;
            store.set_profile_mod(&row)?;
        }
        store.reorder_profile(active.profile, &full)?;
        // Mods that were installed before this collection ran have another
        // membership (or none); this keeps them listed with the collection.
        let present: Vec<ModId> = order.iter().copied().filter(|m| full.contains(m)).collect();
        store.record_collection_mods(&prepared.slug, &prepared.name, Some(prepared.revision), &present)?;
    }
    if active.def.family == GameFamily::RedEngine
        && let Some(names) = archive_order.as_ref()
    {
        crate::cyberpunk::store_explicit_order(ctx, active.profile, names)?;
    }
    if !profile_ready(ctx, id, &active)? {
        return Ok(());
    }
    crate::deploy::run_for(ctx.clone(), active.clone()).await?;

    if active.def.family.uses_bethesda_plugins() && profile_ready(ctx, id, &active)? {
        // LOOT orders plugins; then the author's enabled/disabled choices apply.
        if let Err(e) = crate::plugins::sort_for(ctx.clone(), active.clone()).await {
            tracing::warn!(error = %e, "LOOT sort after collection failed");
        }
        if let Some(plugins) = plugins && profile_ready(ctx, id, &active)? {
            crate::plugins::with_game_mutation(ctx.clone(), active, move |pm| {
                let present = pm.load()?;
                for p in plugins {
                    let Some(enabled) = p.enabled else { continue };
                    if let Some(found) = present
                        .iter()
                        .find(|x| x.name.eq_ignore_ascii_case(&p.name))
                        && !found.locked
                        && found.active != enabled
                    {
                        pm.set_active(&found.name, enabled)?;
                    }
                }
                Ok(())
            })
            .await?;
        }
        ctx.emit("plugins-changed", ());
    }
    Ok(())
}

// ---- hooks from downloads and nxm links ------------------------------------

/// A download that belongs to a collection item finished: install it.
pub async fn download_finished(ctx: &Ctx, tag: &CollectionTag, download: u64) {
    let install = with_running(ctx, &tag.session, |s| {
        let active = s.active.clone()?;
        let item = s
            .items
            .iter_mut()
            .find(|i| i.key == tag.key && i.state == CollectionItemState::Downloading)?;
        item.state = CollectionItemState::Installing;
        let membership = s.prepared.membership(Some(item.planned.version.clone()));
        Some((active, item.planned.clone(), membership, s.cancel.flag.clone()))
    })
    .flatten();
    let Some((active, planned, membership, cancel)) = install else {
        return;
    };
    // Both newly downloaded and reused archives go through the same install transaction.
    let res = match crate::downloads::archive_for_install(ctx, &active, download) {
        Ok((archive, mut meta)) => {
            meta.collection = Some(membership);
            crate::install::install_for_with_cancel(
                ctx.clone(), active, archive, meta, unattended(&planned), Some(cancel),
            )
            .await
        }
        Err(error) => Err(error),
    };
    finish_install(ctx, tag, res);
}

pub fn download_failed(ctx: &Ctx, tag: &CollectionTag, error: String) {
    fail(ctx, tag, error);
}

pub fn download_progress(ctx: &Ctx, tag: &CollectionTag, received: u64, total: Option<u64>) {
    set_item(ctx, tag, |i| {
        i.received = received;
        i.total = total.or(i.total);
    });
}

/// The game a collection session installs into.
pub fn session_game(ctx: &Ctx, session: &str) -> Option<hearth_core::GameDef> {
    lock(&ctx.app.state::<Collections>().sessions)
        .get(session)
        .map(|s| s.prepared.game.clone())
}

/// The game a collection for `domain` installs into: the active or only
/// set-up game using that domain (Skyrim VR shares Skyrim Special Edition's),
/// or, when none is set up, the first so the preview can say what to set up.
fn collection_game(ctx: &Ctx, domain: &str) -> CmdResult<hearth_core::GameDef> {
    use crate::downloads::DomainGame;
    match crate::downloads::domain_game(ctx, &ctx.games(), domain)? {
        DomainGame::Chosen { game, .. } => Ok(game.clone()),
        DomainGame::NotSetUp(games) => Ok(games[0].clone()),
        DomainGame::Unsupported => Err(CmdError::user(format!(
            "Firefellow doesn't support this collection's game ({domain}) yet."
        ))),
    }
}

/// If an nxm link is for a file a collection is waiting on, claim it so the
/// download is installed as part of the collection.
pub fn claim_nxm(ctx: &Ctx, link: &hearth_nexus::NxmLink) -> Option<CollectionTag> {
    let cols = ctx.app.state::<Collections>();
    let mut sessions = lock(&cols.sessions);
    for s in sessions.values_mut() {
        if !s.running() {
            continue;
        }
        if let Some(i) = s.items.iter_mut().find(|i| {
            let domain = if i.planned.domain_name.is_empty() { &s.prepared.domain } else { &i.planned.domain_name };
            i.state == CollectionItemState::WaitingUser
                && domain.eq_ignore_ascii_case(&link.domain)
                && matches!(i.planned.source, Source::Nexus { mod_id, file_id, .. } if mod_id == link.mod_id && file_id == link.file_id)
        }) {
            i.state = CollectionItemState::Downloading;
            s.updated_at = persistence::now();
            cols.persistence.dirty.notify_one();
            return Some(CollectionTag { session: s.id.clone(), key: i.key.clone() });
        }
    }
    None
}

/// Records the download id for a claimed item, then guides to the next click.
pub fn attach_download(ctx: &Ctx, tag: &CollectionTag, download: u64) {
    record_download(ctx, tag, download);
    open_next(ctx, &tag.session);
}

/// Opens the next file page that needs a click in the embedded browser.
fn open_next(ctx: &Ctx, session: &str) {
    let cols = ctx.app.state::<Collections>();
    let sessions = lock(&cols.sessions);
    let Some(s) = sessions.get(session).filter(|s| s.running()) else {
        return;
    };
    let next = {
        let phase = s.phases.get(s.phase_pos).copied().unwrap_or(0);
        let waiting: Vec<&Item> = s
            .items
            .iter()
            .filter(|i| {
                i.phase == phase && needs_click(i)
            })
            .collect();
        let total = s.guide_total.max(waiting.len());
        waiting.first().map(|i| {
            (
                i.url.clone().unwrap_or_default(),
                i.planned.name.clone(),
                total - waiting.len() + 1,
                total,
            )
        })
    };
    match next {
        Some((url, name, index, count)) => {
            // The Browse view opens (or navigates) the page.
            ctx.emit("open-browser", serde_json::json!({ "url": url }));
            ctx.emit(
                "browser-guide",
                Some(crate::dto::BrowserGuide {
                    kind: "collection",
                    session: session.to_string(),
                    index,
                    count,
                    mod_name: name,
                }),
            );
        }
        None => ctx.emit("browser-guide", Option::<crate::dto::BrowserGuide>::None),
    }
}

// ---- commands ---------------------------------------------------------------

#[tauri::command]
pub fn collection_sessions(cols: State<'_, Collections>) -> Vec<CollectionProgress> {
    let sessions = lock(&cols.sessions);
    let mut ordered: Vec<_> = sessions.values().collect();
    ordered.sort_unstable_by_key(|s| (s.finished(), std::cmp::Reverse(s.updated_at), &s.id));
    ordered.into_iter().map(progress).collect()
}

#[tauri::command]
pub fn collection_open_next(ctx: State<'_, Ctx>, session: String) {
    open_next(ctx.inner(), &session);
}

#[tauri::command]
pub fn collection_skip(ctx: State<'_, Ctx>, session: String, key: String) -> CmdResult<()> {
    let tag = CollectionTag { session, key };
    set_item(ctx.inner(), &tag, |i| {
        if i.state == CollectionItemState::WaitingUser {
            i.state = CollectionItemState::Skipped;
            i.error = None;
        }
    });
    Ok(())
}

/// The folder choice a collection item is waiting on.
#[tauri::command]
pub fn collection_root_choice(
    cols: State<'_, Collections>,
    session: String,
    key: String,
) -> CmdResult<crate::dto::RootChoiceView> {
    lock(&cols.sessions)
        .get(&session)
        .filter(|s| s.running())
        .and_then(|s| s.items.iter().find(|i| i.key == key))
        .and_then(|i| i.root.clone())
        .ok_or_else(|| CmdError::user("This mod no longer needs a folder choice. Check the collection's progress."))
}

/// Installs a collection item from the folder the player picked.
#[tauri::command]
pub async fn collection_install_with_root(
    ctx: State<'_, Ctx>,
    session: String,
    key: String,
    root: String,
) -> CmdResult<()> {
    let ctx = ctx.inner().clone();
    let tag = CollectionTag { session, key };
    let claimed = with_running(&ctx, &tag.session, |s| {
        let active = s.active.clone()?;
        let item = s.items.iter_mut().find(|i| {
            i.key == tag.key && i.state == CollectionItemState::WaitingUser && i.root.is_some()
        })?;
        let choice = item.root.take()?;
        item.state = CollectionItemState::Installing;
        item.error = None;
        Some((active, choice, s.cancel.flag.clone()))
    })
    .flatten();
    let Some((active, choice, flag)) = claimed else {
        return Err(CmdError::user("This mod no longer needs a folder choice. Check the collection's progress."));
    };
    let cancel = hearth_install::ExtractCancel::new(&ctx.extraction_cancelled, Some(&flag));
    let res = crate::install::install_root(&ctx, &active, &choice.session, &root, cancel).await;
    let error = match res {
        // Nothing to install in that folder: the install still waits, so let the player pick again.
        Err(error) if crate::install::session_waiting(&ctx, &choice.session) => error,
        res => {
            finish_install(&ctx, &tag, res.map(|m| crate::dto::InstallOutcome::Installed { r#mod: m }));
            return Ok(());
        }
    };
    let install = choice.session.clone();
    let restored = with_session(&ctx, &tag.session, |s| {
        let item = s
            .items
            .iter_mut()
            .find(|i| i.key == tag.key && i.state == CollectionItemState::Installing)?;
        item.state = CollectionItemState::WaitingUser;
        item.error = Some(ROOT_NOTE.into());
        item.root = Some(choice);
        Some(())
    })
    .flatten();
    if restored.is_none() {
        crate::install::discard_session(&ctx, &install);
    }
    Err(error)
}

#[tauri::command]
pub async fn collection_cancel(ctx: State<'_, Ctx>, session: String) -> CmdResult<()> {
    let cancelled = with_session(ctx.inner(), &session, |s| {
        if s.finished() {
            return None;
        }
        let running = s.running();
        s.paused = false;
        s.cancel.request();
        s.stage = CollectionStage::Cancelled;
        let downloads: Vec<_> = s
            .items
            .iter()
            .filter(|i| matches!(i.state, CollectionItemState::Downloading))
            .filter_map(|i| i.download)
            .collect();
        Some((running, downloads))
    })
    .flatten();
    let Some((running, downloads)) = cancelled else {
        return Ok(());
    };
    let dl = ctx.app.state::<crate::downloads::Downloads>();
    for id in downloads {
        dl.cancel_by_id(id);
    }
    if running {
        ctx.emit("browser-guide", Option::<crate::dto::BrowserGuide>::None);
    }
    checkpoint(ctx.inner()).await
}

//! Downloads from Nexus Mods. The download crate moves bytes; this module
//! keeps a small persistent record per download (so finished archives survive
//! restarts), feeds the UI, and installs archives when they finish.

use crate::ctx::{ActiveGame, Ctx, blocking, lock};
use crate::dto::{DownloadStateView, DownloadView, NexusLinkView};
use crate::error::{CmdError, CmdResult};
use crate::install::{InstallMeta, Unattended};
use hearth_core::store::{CollectionMembership, Store};
use hearth_core::{GameDef, GameId, ModSource, NexusRef};
use hearth_download::{DownloadEvent, DownloadId, DownloadManager, DownloadRequest};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;
use tauri::{Manager, State};

/// Ties a download to a collection install item.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CollectionTag {
    pub session: String,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DlMeta {
    pub game: GameId,
    pub domain: String,
    pub mod_id: u64,
    pub file_id: u64,
    pub mod_name: Option<String>,
    pub version: Option<String>,
    pub author: Option<String>,
    pub collection: Option<CollectionTag>,
    /// Install as soon as it finishes (single downloads; collections drive their own installs).
    pub auto_install: bool,
    /// Keep the intended profile on persisted downloads from older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_profile: Option<hearth_core::ProfileId>,
    #[serde(default)]
    pub mod_update: bool,
    /// Nexus category id from mod info, when that request succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nexus_category_id: Option<u64>,
    /// `game` was a default pick: several set-up games share this Nexus
    /// domain and none of them was active, so any of them may install it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub game_guessed: bool,
    /// What to call a game set up on this PC, which can be removed again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_name: Option<String>,
}

/// Which game a Nexus file belongs to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DomainGame<'a> {
    /// No supported game uses this Nexus domain.
    Unsupported,
    /// Games that use the domain, none of them set up.
    NotSetUp(Vec<&'a GameDef>),
    /// `guessed` when several set-up games share the domain and none is active.
    Chosen { game: &'a GameDef, guessed: bool },
}

/// Several games share one Nexus domain (Skyrim VR uses Skyrim Special
/// Edition's pages, Fallout 4 VR uses Fallout 4's), so the domain alone
/// doesn't name the game. The active game wins when it uses the domain, then
/// the only set-up game that does. With several set up and none active, the
/// first in the supported-games list is picked and marked as a guess.
pub(crate) fn resolve_domain_game<'a>(
    games: &'a [GameDef],
    domain: &str,
    active: Option<&GameId>,
    managed: &HashSet<GameId>,
) -> DomainGame<'a> {
    let candidates: Vec<&GameDef> = games
        .iter()
        .filter(|game| !domain.is_empty() && game.nexus_domain.eq_ignore_ascii_case(domain))
        .collect();
    if candidates.is_empty() {
        return DomainGame::Unsupported;
    }
    if let Some(game) = candidates
        .iter()
        .find(|game| Some(&game.id) == active && managed.contains(&game.id))
    {
        return DomainGame::Chosen { game, guessed: false };
    }
    let set_up: Vec<&GameDef> = candidates
        .iter()
        .copied()
        .filter(|game| managed.contains(&game.id))
        .collect();
    match set_up.as_slice() {
        [] => DomainGame::NotSetUp(candidates),
        [game] => DomainGame::Chosen { game, guessed: false },
        [game, ..] => DomainGame::Chosen { game, guessed: true },
    }
}

/// [`resolve_domain_game`] with the app's active game and set-up games.
pub(crate) fn domain_game<'a>(ctx: &Ctx, games: &'a [GameDef], domain: &str) -> CmdResult<DomainGame<'a>> {
    let active = ctx.active_game_id()?;
    let managed: HashSet<GameId> = ctx.store().installs()?.into_iter().map(|i| i.game).collect();
    Ok(resolve_domain_game(games, domain, active.as_ref(), &managed))
}

/// "Skyrim Special Edition or Skyrim VR".
pub(crate) fn either_name(games: &[&GameDef]) -> String {
    games.iter().map(|game| game.name.as_str()).collect::<Vec<_>>().join(" or ")
}

/// Names for the Downloads page, which shows records from every game.
fn builtin_games() -> &'static [GameDef] {
    static GAMES: std::sync::LazyLock<Vec<GameDef>> =
        std::sync::LazyLock::new(hearth_games::builtin_games);
    &GAMES
}

/// The game, or games when the pick was a guess, a download is for.
fn download_game_label(meta: &DlMeta) -> String {
    let games = builtin_games();
    let Some(game) = games.iter().find(|game| game.id == meta.game) else {
        return meta.game_name.clone().unwrap_or_else(|| meta.game.to_string());
    };
    if !meta.game_guessed {
        return game.name.clone();
    }
    let sharing: Vec<&GameDef> = games
        .iter()
        .filter(|other| other.nexus_domain.eq_ignore_ascii_case(&game.nexus_domain))
        .collect();
    either_name(&sharing)
}

/// Refuses to install a download into a game it wasn't downloaded for. A
/// guessed game also accepts the other games that share its Nexus domain.
fn check_download_game(meta: &DlMeta, active: &GameDef, games: &[GameDef]) -> CmdResult<()> {
    if meta.game == active.id {
        return Ok(());
    }
    let intended = games.iter().find(|game| game.id == meta.game);
    if meta.game_guessed
        && intended.is_some_and(|game| game.nexus_domain.eq_ignore_ascii_case(&active.nexus_domain))
    {
        return Ok(());
    }
    let label = download_game_label(meta);
    let target = if meta.game_guessed { "one of them" } else { label.as_str() };
    Err(CmdError::user(format!(
        "This download is for {label}. Switch to {target} to install it."
    )))
}

pub enum DownloadPurpose {
    Install,
    /// Download only; the player installs it from Downloads.
    Download,
    Collection(CollectionTag),
    Update(GameId),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum RecState {
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

pub enum ArchiveWait {
    Ready,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    id: u64,
    name: String,
    state: RecState,
    received: u64,
    total: Option<u64>,
    error: Option<String>,
    path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    partial_path: Option<PathBuf>,
    md5: Option<String>,
    meta: Option<DlMeta>,
    installed: bool,
    /// The published archive's identity, size and write time, so a file put
    /// in its place later is never taken for it. Older records have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stamp: Option<hearth_deploy::FileStamp>,
    #[serde(skip)]
    speed: f64,
}

#[derive(Default, Serialize, Deserialize)]
struct Book {
    next_id: u64,
    items: BTreeMap<u64, Record>,
    #[serde(skip)]
    by_manager: HashMap<u64, u64>,
    #[serde(skip)]
    to_manager: HashMap<u64, DownloadId>,
    #[serde(skip)]
    last_progress: HashMap<u64, (Instant, u64)>,
}

impl Book {
    fn untrack(&mut self, id: u64) -> Option<DownloadId> {
        let job = self.to_manager.remove(&id)?;
        self.by_manager.remove(&job.0);
        self.last_progress.remove(&id);
        Some(job)
    }
}

fn read_book(path: &Path) -> io::Result<Book> {
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

/// Partials that a queued, running or paused download may still resume.
/// Finished, failed and cancelled records never resume, so their partials
/// stay eligible for cleanup (an interrupted download is marked failed).
/// Includes the final-path field because older records kept the partial
/// there. Resolves aliases before comparing with what cleanup finds.
pub(crate) fn saved_download_paths(path: &Path) -> io::Result<HashSet<PathBuf>> {
    let mut paths = HashSet::new();
    for record in read_book(path)?.items.into_values() {
        if !matches!(record.state, RecState::Queued | RecState::Downloading | RecState::Paused) {
            continue;
        }
        for path in [record.path, record.partial_path].into_iter().flatten() {
            match path.canonicalize() {
                Ok(path) => { paths.insert(path); }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(paths)
}

const MISSING_ARCHIVE: &str = "The downloaded file is missing.";

/// On downloads the last session left unfinished. They can't continue where
/// they stopped: the download links expire, and Hearth can't tell how much of
/// the file on disk was written completely, so they start over.
const INTERRUPTED: &str = "Interrupted when Hearth closed.";
/// What versions up to 0.2.22 saved for the same case.
const LEGACY_INTERRUPTED: &str = "Interrupted when Hearth closed. Download it again from Nexus Mods.";

impl Record {
    /// At startup: nothing from the last session is running any more.
    fn mark_interrupted(&mut self) -> bool {
        if matches!(self.state, RecState::Queued | RecState::Downloading | RecState::Paused) {
            self.state = RecState::Failed;
            self.error = Some(INTERRUPTED.into());
            return true;
        }
        if self.state == RecState::Failed && self.error.as_deref() == Some(LEGACY_INTERRUPTED) {
            self.error = Some(INTERRUPTED.into());
            return true;
        }
        false
    }

    fn interrupted(&self) -> bool {
        self.state == RecState::Failed && self.error.as_deref() == Some(INTERRUPTED)
    }

    fn clear_missing_archive(&mut self) -> bool {
        let missing = match self.path.as_deref() {
            Some(path) => match path.metadata() {
                Ok(meta) => !meta.is_file(),
                Err(error) => error.kind() == ErrorKind::NotFound,
            },
            None => self.state == RecState::Completed,
        };
        if missing {
            self.path = None;
            self.state = RecState::Failed;
            self.error = Some(MISSING_ARCHIVE.into());
        }
        missing
    }
}

pub struct Downloads {
    manager: DownloadManager,
    book: Mutex<Book>,
    file: PathBuf,
    changed: tokio::sync::Notify,
}

fn backfill_collection_membership(
    store: &Store,
    book: &Book,
    collections: &HashMap<String, CollectionMembership>,
) -> CmdResult<()> {
    let mut tagged = HashMap::new();
    for record in book
        .items
        .values()
        .rev()
        .filter(|r| r.state == RecState::Completed || r.error.as_deref() == Some(MISSING_ARCHIVE))
    {
        let Some(meta) = &record.meta else { continue };
        let Some(tag) = &meta.collection else {
            continue;
        };
        let known = collections.get(&tag.session);
        let membership = tagged
            .entry((&meta.game, meta.mod_id, meta.file_id))
            .or_insert(known);
        if membership.is_none() {
            *membership = known;
        }
    }
    if tagged.is_empty() {
        return Ok(());
    }

    let mut memberships = Vec::new();
    for record in store.mods_without_collection()? {
        let Some(ModSource::Nexus(nexus)) = record.source else {
            continue;
        };
        let Some(file_id) = nexus.file_id else {
            continue;
        };
        let Some(known) = tagged.get(&(&record.game, nexus.mod_id, file_id)) else {
            continue;
        };
        let mut membership = known.cloned().unwrap_or_else(|| CollectionMembership {
            slug: None,
            revision: None,
            name: "a collection".into(),
            tested_version: None,
        });
        membership.tested_version = record.version;
        memberships.push((record.id, membership));
    }
    if !memberships.is_empty() {
        store.backfill_collection_memberships(&memberships)?;
    }
    Ok(())
}

fn view(r: &Record) -> DownloadView {
    DownloadView {
        id: r.id,
        name: r.name.clone(),
        state: match r.state {
            RecState::Queued => DownloadStateView::Queued,
            RecState::Downloading => DownloadStateView::Downloading,
            RecState::Paused => DownloadStateView::Paused,
            RecState::Completed => DownloadStateView::Completed,
            RecState::Failed => DownloadStateView::Failed,
            RecState::Cancelled => DownloadStateView::Cancelled,
        },
        received: r.received,
        total: r.total,
        speed: r.speed.max(0.0) as u64,
        error: r.error.clone(),
        path: r.path.as_ref().map(|p| p.display().to_string()),
        nexus: r.meta.as_ref().map(|m| NexusLinkView {
            domain: m.domain.clone(),
            mod_id: m.mod_id,
            file_id: Some(m.file_id),
        }),
        installed: r.installed,
        mod_update: r.meta.as_ref().is_some_and(|m| m.mod_update),
        game: r.meta.as_ref().map(download_game_label),
        mod_name: r.meta.as_ref().and_then(|m| m.mod_name.clone()),
        interrupted: r.interrupted(),
    }
}

impl Downloads {
    pub fn new(
        file: PathBuf,
        store: &Store,
        collections: &crate::collections::Collections,
    ) -> Self {
        // A mirror that never completes the connection moves on to the next
        // one. There is deliberately no total timeout: large archives can
        // take hours. The download manager gives up on a mirror that stops
        // sending headers or bytes.
        let client = reqwest::Client::builder()
            .user_agent(concat!("Hearth/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(30))
            .redirect(hearth_download::redirect_policy())
            .build()
            .unwrap_or_default();
        let mut book = read_book(&file).unwrap_or_default();
        // A deleted archive can still identify a mod that is installed today.
        if let Err(error) =
            backfill_collection_membership(store, &book, &collections.membership_by_session())
        {
            tracing::warn!(%error, "couldn't backfill collection membership");
        }
        // Older versions saved failed mirrors with their full signed URL.
        // Keep only the host, and save the cleaned list straight away.
        let mut cleaned = false;
        for r in book.items.values_mut() {
            if let Some(error) = r.error.as_mut() {
                let clean = crate::redact::legacy_mirror_errors(error);
                if clean != *error {
                    *error = clean;
                    cleaned = true;
                }
            }
        }
        // Anything unfinished from the last session can't be resumed: Nexus
        // links expire. Mark it so the user can start it again.
        for r in book.items.values_mut() {
            cleaned |= r.mark_interrupted();
            cleaned |= r.clear_missing_archive();
        }
        let downloads = Self {
            manager: DownloadManager::new(client, 3),
            book: Mutex::new(book),
            file,
            changed: Default::default(),
        };
        if cleaned {
            downloads.save(&lock(&downloads.book));
        }
        downloads
    }

    fn save(&self, book: &Book) {
        let tmp = self.file.with_extension("json.tmp");
        let ok = serde_json::to_vec_pretty(book)
            .ok()
            .and_then(|b| std::fs::write(&tmp, b).ok())
            .and_then(|_| std::fs::rename(&tmp, &self.file).ok());
        if ok.is_none() {
            tracing::warn!(path = %self.file.display(), "couldn't save downloads list");
        }
    }

    fn update<F: FnOnce(&mut Record)>(
        &self,
        ctx: &Ctx,
        id: u64,
        persist: bool,
        f: F,
    ) -> Option<Record> {
        let mut book = lock(&self.book);
        let rec = book.items.get_mut(&id)?;
        f(rec);
        let snapshot = rec.clone();
        if persist {
            self.save(&book);
        }
        drop(book);
        ctx.emit("download", view(&snapshot));
        Some(snapshot)
    }

    /// Cancels a running download by Hearth's id (used by collection cancel).
    pub fn cancel_by_id(&self, id: u64) {
        if let Some(m) = lock(&self.book).to_manager.get(&id).copied() {
            self.manager.cancel(m);
        }
    }

    /// Starts a download and returns its id.
    pub fn start(
        &self,
        ctx: &Ctx,
        urls: Vec<String>,
        dest: PathBuf,
        file_name: Option<String>,
        meta: DlMeta,
    ) -> u64 {
        let mut req = DownloadRequest::new(urls, dest);
        if let Some(n) = &file_name {
            req = req.hint(n.clone());
        }
        let mut book = lock(&self.book);
        let mgr_id = self.manager.enqueue(req);
        book.next_id += 1;
        let id = book.next_id;
        let rec = Record {
            id,
            name: file_name
                .or_else(|| meta.mod_name.clone())
                .unwrap_or_else(|| "Download".into()),
            state: RecState::Queued,
            received: 0,
            total: None,
            error: None,
            path: None,
            partial_path: None,
            md5: None,
            meta: Some(meta),
            installed: false,
            stamp: None,
            speed: 0.0,
        };
        book.items.insert(id, rec.clone());
        book.by_manager.insert(mgr_id.0, id);
        book.to_manager.insert(id, mgr_id);
        self.save(&book);
        drop(book);
        ctx.emit("download", view(&rec));
        id
    }

    /// Mirrors download-crate events into records and UI events. Runs forever.
    pub async fn pump(ctx: Ctx) {
        let dl = ctx.app.state::<Downloads>();
        let mut rx = dl.manager.subscribe();
        dl.reconcile_terminal(&ctx);
        loop {
            match rx.recv().await {
                Ok(event) => dl.apply_event(&ctx, event),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => dl.reconcile_terminal(&ctx),
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    }

    fn reconcile_terminal(&self, ctx: &Ctx) {
        let tracked: Vec<_> = lock(&self.book).to_manager.values().copied().collect();
        for job in tracked {
            if let Some(event) = self.manager.terminal_event(job) {
                self.apply_event(ctx, event);
            }
        }
    }

    fn apply_event(&self, ctx: &Ctx, ev: DownloadEvent) {
        let mgr = match &ev {
            DownloadEvent::Queued { id }
            | DownloadEvent::Started { id, .. }
            | DownloadEvent::PartialChanged { id, .. }
            | DownloadEvent::Progress { id, .. }
            | DownloadEvent::Paused { id, .. }
            | DownloadEvent::Resumed { id, .. }
            | DownloadEvent::Completed { id, .. }
            | DownloadEvent::Failed { id, .. }
            | DownloadEvent::Cancelled { id } => id.0,
        };
        let Some(id) = lock(&self.book).by_manager.get(&mgr).copied() else {
            return;
        };
        match ev {
            DownloadEvent::Queued { .. } => {}
            DownloadEvent::PartialChanged { path, .. } => {
                let mut book = lock(&self.book);
                if let Some(record) = book.items.get_mut(&id) {
                    record.partial_path = path;
                    self.save(&book);
                }
            }
            DownloadEvent::Started {
                filename,
                total_bytes,
                ..
            } => {
                self.update(ctx, id, false, |r| {
                    r.state = RecState::Downloading;
                    r.error = None;
                    r.name = filename;
                    r.total = total_bytes;
                });
            }
            DownloadEvent::Progress {
                bytes_downloaded,
                total_bytes,
                ..
            }
            | DownloadEvent::Resumed {
                bytes_downloaded,
                total_bytes,
                ..
            } => {
                let now = Instant::now();
                let prev = lock(&self.book)
                    .last_progress
                    .insert(id, (now, bytes_downloaded));
                let rec = self.update(ctx, id, false, |r| {
                    if let Some((t, b)) = prev {
                        let dt = now.duration_since(t).as_secs_f64();
                        if dt > 0.05 && bytes_downloaded >= b {
                            let inst = (bytes_downloaded - b) as f64 / dt;
                            // Smooth so the number doesn't jitter.
                            r.speed = if r.speed == 0.0 {
                                inst
                            } else {
                                r.speed * 0.7 + inst * 0.3
                            };
                        }
                    }
                    r.state = RecState::Downloading;
                    r.error = None;
                    r.received = bytes_downloaded;
                    r.total = total_bytes.or(r.total);
                });
                if let Some(tag) = rec
                    .as_ref()
                    .and_then(|r| r.meta.as_ref())
                    .and_then(|m| m.collection.as_ref())
                {
                    crate::collections::download_progress(
                        ctx,
                        tag,
                        bytes_downloaded,
                        total_bytes,
                    );
                }
            }
            DownloadEvent::Paused {
                bytes_downloaded, ..
            } => {
                self.update(ctx, id, true, |r| {
                    r.state = RecState::Paused;
                    r.received = bytes_downloaded;
                    r.speed = 0.0;
                });
            }
            DownloadEvent::Failed { error, .. } => {
                if lock(&self.book).items.get(&id).is_some_and(|r| {
                    r.state == RecState::Failed && r.error.as_deref() == Some(error.as_str())
                }) {
                    return;
                }
                let rec = self.update(ctx, id, true, |r| {
                    r.state = RecState::Failed;
                    r.error = Some(error.clone());
                    r.speed = 0.0;
                });
                if let Some(tag) = rec.and_then(|r| r.meta.and_then(|m| m.collection)) {
                    crate::collections::download_failed(ctx, &tag, error);
                }
            }
            DownloadEvent::Cancelled { .. } => {
                lock(&self.book).untrack(id);
                let rec = self.update(ctx, id, true, |r| {
                    r.state = RecState::Cancelled;
                    r.partial_path = None;
                    r.speed = 0.0;
                });
                if let Some(tag) = rec.and_then(|r| r.meta.and_then(|m| m.collection)) {
                    crate::collections::download_failed(ctx, &tag, "The download was cancelled.".into());
                }
            }
            DownloadEvent::Completed {
                path, md5, bytes, ..
            } => {
                // Taking the mapping claims completion before starting an install.
                if lock(&self.book).untrack(id).is_none() {
                    return;
                }
                let stamp = match hearth_deploy::file_stamp(&path) {
                    Ok(stamp) => stamp.filter(|_| path.metadata().is_ok_and(|m| m.len() == bytes)),
                    Err(error) => {
                        tracing::warn!(%error, "couldn't record the downloaded archive's identity");
                        None
                    }
                };
                let rec = self.update(ctx, id, true, |r| {
                    r.state = RecState::Completed;
                    r.error = None;
                    r.received = bytes;
                    r.total = Some(bytes);
                    // Publishing numbers the name when another file has it.
                    if let Some(name) = path.file_name() {
                        r.name = name.to_string_lossy().into_owned();
                    }
                    r.path = Some(path);
                    r.partial_path = None;
                    r.md5 = Some(md5);
                    r.stamp = stamp;
                    r.speed = 0.0;
                });
                if let Some(rec) = rec {
                    let ctx2 = ctx.clone();
                    tauri::async_runtime::spawn(async move { after_complete(ctx2, rec).await });
                }
            }
        }
        self.changed.notify_waiters();
    }

    pub async fn wait_for_archive(&self, id: u64) -> CmdResult<ArchiveWait> {
        loop {
            let changed = self.changed.notified();
            {
                let book = lock(&self.book);
                let rec = book
                    .items
                    .get(&id)
                    .ok_or_else(|| CmdError::user("The download was removed."))?;
                match rec.state {
                    RecState::Completed => return Ok(ArchiveWait::Ready),
                    RecState::Cancelled => return Ok(ArchiveWait::Cancelled),
                    RecState::Failed => {
                        return Err(CmdError::user(
                            rec.error.as_deref().filter(|&error| error == MISSING_ARCHIVE)
                                .unwrap_or("The download didn't finish. Try updating again."),
                        ));
                    }
                    _ => {}
                }
            }
            changed.await;
        }
    }
}

/// Collections drive their own installs; single downloads install right away
/// when they're for the active game.
async fn after_complete(ctx: Ctx, rec: Record) {
    let Some(meta) = rec.meta.clone() else { return };
    if let Some(tag) = &meta.collection {
        crate::collections::download_finished(&ctx, tag, rec.id).await;
        return;
    }
    if !meta.auto_install {
        return;
    }
    let Ok(active) = ctx.active() else { return };
    let note = match auto_install_decision(&meta, &active.def.id, active.profile) {
        AutoInstall::Install => None,
        AutoInstall::OtherGame => {
            let game = download_game_label(&meta);
            let target = if meta.game_guessed { "the game you want" } else { game.as_str() };
            Some(format!("It's for {game}. Switch to {target}, then install it from Downloads."))
        }
        AutoInstall::OtherProfile(intended) => {
            let profiles = ctx.store().profiles(&active.def.id).unwrap_or_default();
            let name = |id| profiles.iter().find(|p| p.id == id).map(|p| format!("\"{}\"", p.name));
            let started = name(intended).unwrap_or_else(|| "another profile".into());
            let current = name(active.profile).unwrap_or_else(|| "the current profile".into());
            Some(format!(
                "It was started in profile {started}, so Firefellow didn't install it into {current}. \
                 Install it from Downloads in the profile you want."
            ))
        }
    };
    if let Some(note) = note {
        ctx.toast("info", format!("Downloaded {}", rec.name), Some(note));
        return;
    }
    match install_record_for(&ctx, active, rec.id, Unattended::No).await {
        Ok(outcome) => ctx.emit("install-outcome", outcome),
        Err(e) => ctx.toast(
            "error",
            format!("Couldn't install {}", rec.name),
            Some(e.to_string()),
        ),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AutoInstall {
    Install,
    OtherGame,
    /// Started in this profile; the player has switched since.
    OtherProfile(hearth_core::ProfileId),
}

/// Whether a finished download installs on its own. It waits for a manual
/// install when the player has switched game or profile since it started.
fn auto_install_decision(
    meta: &DlMeta,
    active_game: &GameId,
    active_profile: hearth_core::ProfileId,
) -> AutoInstall {
    if &meta.game != active_game {
        return AutoInstall::OtherGame;
    }
    match meta.install_profile {
        Some(intended) if intended != active_profile => AutoInstall::OtherProfile(intended),
        _ => AutoInstall::Install,
    }
}

pub fn install_meta(meta: &DlMeta, fallback_name: &str, download: u64) -> InstallMeta {
    InstallMeta {
        name: meta
            .mod_name
            .clone()
            .unwrap_or_else(|| fallback_name.to_string()),
        version: meta.version.clone(),
        author: meta.author.clone(),
        source: Some(ModSource::Nexus(NexusRef {
            domain: meta.domain.clone(),
            mod_id: meta.mod_id,
            file_id: Some(meta.file_id),
        })),
        download: Some(download),
        archive_md5: None,
        // Only the archive name is known when Nexus details weren't fetched.
        name_is_guess: meta.mod_name.is_none(),
        nexus_category_id: meta.nexus_category_id,
        ..Default::default()
    }
}

/// Installs a completed download.
pub async fn install_record(
    ctx: &Ctx,
    id: u64,
    unattended: Unattended,
) -> CmdResult<crate::dto::InstallOutcome> {
    let active = ctx.active()?;
    install_record_for(ctx, active, id, unattended).await
}

async fn install_record_for(
    ctx: &Ctx,
    active: ActiveGame,
    id: u64,
    unattended: Unattended,
) -> CmdResult<crate::dto::InstallOutcome> {
    let (path, mut meta) = archive_for_install(ctx, &active, id)?;
    // The player installs this (or it installs as soon as it finishes): if the
    // mod is already installed, the install waits for their choice instead.
    meta.duplicates = crate::install::Duplicates::Ask;
    crate::install::install_for(ctx.clone(), active, path, meta, unattended).await
}

pub fn archive_for_install(
    ctx: &Ctx,
    active: &ActiveGame,
    id: u64,
) -> CmdResult<(PathBuf, InstallMeta)> {
    let dl = ctx.app.state::<Downloads>();
    let (rec, changed) = {
        let mut book = lock(&dl.book);
        let record = book.items.get_mut(&id)
            .ok_or_else(|| CmdError::user("Download not found."))?;
        let changed = record.clear_missing_archive();
        let rec = record.clone();
        if changed {
            dl.save(&book);
        }
        (rec, changed)
    };
    if changed {
        ctx.emit("download", view(&rec));
        dl.changed.notify_waiters();
    }
    if rec.error.as_deref() == Some(MISSING_ARCHIVE) {
        return Err(CmdError::user(MISSING_ARCHIVE));
    }
    let path = rec
        .path
        .clone()
        .filter(|_| rec.state == RecState::Completed)
        .ok_or_else(|| CmdError::user("That download hasn't finished."))?;
    if let Some(meta) = &rec.meta {
        check_download_game(meta, &active.def, &ctx.games())?;
    }
    let mut meta = match &rec.meta {
        Some(m) => install_meta(m, &rec.name, rec.id),
        None => {
            let mut m = crate::install::meta_from_filename(&path, &active.def.nexus_domain);
            m.download = Some(rec.id);
            m
        }
    };
    meta.archive_md5 = rec.md5.clone();
    Ok((path, meta))
}

/// The newest finished download of exactly this Nexus file whose archive is
/// still the file Hearth downloaded (and matches `md5` when both are known).
/// Lets a collection reuse what was already downloaded instead of fetching
/// it again. The archive is hashed again on a worker thread, outside the
/// downloads lock, so a file replaced since is downloaded again instead.
pub async fn find_completed(
    ctx: &Ctx,
    game: &GameId,
    mod_id: u64,
    file_id: u64,
    md5: Option<&str>,
) -> Option<u64> {
    let candidates: Vec<Reusable> = {
        let dl = ctx.app.state::<Downloads>();
        let book = lock(&dl.book);
        book.items
            .values()
            .rev()
            .filter(|r| {
                r.state == RecState::Completed
                    && r.meta
                        .as_ref()
                        .is_some_and(|m| &m.game == game && m.mod_id == mod_id && m.file_id == file_id)
                    && match (md5, r.md5.as_deref()) {
                        (Some(want), Some(have)) => want.eq_ignore_ascii_case(have),
                        _ => true,
                    }
            })
            .filter_map(|r| {
                let hashes = [r.md5.as_deref(), md5].into_iter().flatten().map(str::to_owned).collect();
                Some(Reusable { id: r.id, path: r.path.clone()?, received: r.received, stamp: r.stamp, hashes })
            })
            .collect()
    };
    for archive in candidates {
        let id = archive.id;
        let checked = blocking(move || {
            Ok(archive_unchanged(&archive.path, archive.received, archive.stamp, &archive.hashes)?)
        })
        .await;
        match checked {
            Ok(true) => return Some(id),
            Ok(false) => tracing::warn!(download = id, "a finished download changed on disk; it will be downloaded again"),
            Err(error) => tracing::warn!(download = id, %error, "couldn't check a finished download; it will be downloaded again"),
        }
    }
    None
}

/// A finished download a collection might reuse, checked outside the lock.
struct Reusable {
    id: u64,
    path: PathBuf,
    received: u64,
    stamp: Option<hearth_deploy::FileStamp>,
    hashes: Vec<String>,
}

/// Whether `path` still holds the archive Hearth downloaded: a regular file
/// of the recorded size whose MD5 matches every known hash. With no hash to
/// compare, the recorded identity and write time must match instead.
fn archive_unchanged(
    path: &Path,
    received: u64,
    stamp: Option<hearth_deploy::FileStamp>,
    hashes: &[String],
) -> io::Result<bool> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || redirected(&metadata) || metadata.len() != received {
        return Ok(false);
    }
    if hashes.is_empty() {
        return Ok(match stamp {
            Some(stamp) => hearth_deploy::file_stamp(path)? == Some(stamp),
            None => true,
        });
    }
    let actual = md5_file(path)?;
    Ok(hashes.iter().all(|hash| hash.eq_ignore_ascii_case(&actual)))
}

fn md5_file(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Md5::new();
    let mut buf = vec![0; 1024 * 1024];
    loop {
        match file.read(&mut buf)? {
            0 => return Ok(format!("{:x}", hasher.finalize())),
            read => hasher.update(&buf[..read]),
        }
    }
}

/// Points an existing download at a collection item (so the Downloads page
/// and later collection runs know it belongs to the collection).
pub fn tag_for_collection(ctx: &Ctx, id: u64, tag: &CollectionTag) {
    let dl = ctx.app.state::<Downloads>();
    let tag = tag.clone();
    dl.update(ctx, id, true, move |r| {
        if let Some(m) = r.meta.as_mut() {
            m.collection = Some(tag);
        }
    });
}

/// Called by the install pipeline once a download's mod is in place.
pub fn mark_installed(ctx: &Ctx, id: u64) {
    let dl = ctx.app.state::<Downloads>();
    dl.update(ctx, id, true, |r| r.installed = true);
}

/// Starts downloading one Nexus file. `key` comes from an nxm link (free
/// accounts); premium accounts may pass `None`. A caller that already knows
/// the file's version (a collection lists it, an update check found it)
/// passes it in `known_version`, which saves one request per download.
pub async fn start_nexus_file(
    ctx: &Ctx,
    domain: &str,
    mod_id: u64,
    file_id: u64,
    key: Option<&hearth_nexus::NxmKey>,
    purpose: DownloadPurpose,
    known_version: Option<String>,
) -> CmdResult<u64> {
    let session_game = match &purpose {
        DownloadPurpose::Collection(tag) => crate::collections::session_game(ctx, &tag.session),
        _ => None,
    };
    let games = ctx.games();
    let (game, game_guessed) = match (&purpose, session_game) {
        (DownloadPurpose::Update(game), _) => (ctx.game_def(game)?, false),
        // A collection's files go to the game the collection installs into.
        (_, Some(game)) => (game, false),
        _ => match domain_game(ctx, &games, domain)? {
            DomainGame::Chosen { game, guessed } => {
                if guessed {
                    tracing::info!(domain, game = %game.id, "several set-up games share this Nexus domain; picked the first");
                }
                (game.clone(), guessed)
            }
            DomainGame::NotSetUp(games) => {
                return Err(CmdError::user(format!(
                    "Set up {} in Settings before downloading its mods.",
                    either_name(&games)
                )));
            }
            DomainGame::Unsupported => match crate::custom_games::claim_page(ctx, domain).await? {
                Some(game) => (game, false),
                None => {
                    return Err(CmdError::user(format!(
                        "Firefellow doesn't support the game \"{domain}\" yet."
                    )));
                }
            },
        },
    };
    if ctx.store().install(&game.id)?.is_none() {
        return Err(CmdError::user(format!(
            "Set up {} in Settings before downloading its mods.",
            game.name
        )));
    }
    // An automatic install for the active game goes into the profile that
    // was active when the download started, or waits for a manual install.
    let install_profile = match &purpose {
        DownloadPurpose::Install if ctx.active_game_id()?.as_ref() == Some(&game.id) => {
            Some(ctx.active_for(&game.id)?.profile)
        }
        _ => None,
    };
    let client = ctx.app.state::<crate::nexus::NexusState>().client()?;
    // Links first (they expire), details in parallel; details are optional.
    // The file list only adds the version and a file-name hint (downloads name
    // themselves from the server's answer), so it's skipped when the version
    // is known. Mod details stay: they're the only source of the category.
    let known_version = known_version.filter(|version| !version.trim().is_empty());
    let skip_files = known_version.is_some();
    let files = async {
        if skip_files {
            None
        } else {
            client.mod_files(domain, mod_id).await.ok()
        }
    };
    let (links, info, files) = tokio::join!(
        client.download_links(domain, mod_id, file_id, key),
        client.mod_info(domain, mod_id),
        files,
    );
    let links = links.map_err(|error| crate::nexus::map_nexus(ctx, error))?;
    if links.is_empty() {
        return Err(CmdError::user(
            "Nexus Mods returned no download servers for that file.",
        ));
    }
    let info = info.ok();
    let file = files.and_then(|fs| fs.into_iter().find(|f| f.file_id == file_id));
    let meta = DlMeta {
        game: game.id.clone(),
        domain: domain.to_lowercase(),
        mod_id,
        file_id,
        mod_name: info.as_ref().map(|i| i.name.clone()),
        version: known_version
            .or_else(|| file.as_ref().and_then(|f| f.version.clone()))
            .or_else(|| info.as_ref().and_then(|i| i.version.clone())),
        author: info.as_ref().and_then(|i| i.author.clone()),
        nexus_category_id: info.as_ref().and_then(|i| i.category_id).filter(|id| *id > 0),
        auto_install: matches!(purpose, DownloadPurpose::Install),
        install_profile,
        mod_update: matches!(purpose, DownloadPurpose::Update(_)),
        collection: match purpose {
            DownloadPurpose::Collection(tag) => Some(tag),
            _ => None,
        },
        game_guessed,
        game_name: hearth_games::is_custom(&game.id).then(|| game.name.clone()),
    };
    let dest = ctx.paths.downloads(&game.id);
    std::fs::create_dir_all(&dest)?;
    let dl = ctx.app.state::<Downloads>();
    let id = dl.start(
        ctx,
        links.into_iter().map(|l| l.uri).collect(),
        dest,
        file.and_then(|f| f.file_name),
        meta,
    );
    Ok(id)
}

// ---- commands ------------------------------------------------------------

#[tauri::command]
pub async fn list_downloads(ctx: State<'_, Ctx>) -> CmdResult<Vec<DownloadView>> {
    let ctx = ctx.inner().clone();
    blocking(move || {
        let dl = ctx.app.state::<Downloads>();
        let mut book = lock(&dl.book);
        let mut changed = false;
        for record in book.items.values_mut() {
            changed |= record.clear_missing_archive();
        }
        if changed {
            dl.save(&book);
            dl.changed.notify_waiters();
        }
        Ok(book.items.values().rev().map(view).collect())
    }).await
}

fn manager_id(dl: &Downloads, id: u64) -> Option<DownloadId> {
    lock(&dl.book).to_manager.get(&id).copied()
}

#[tauri::command]
pub fn pause_download(dl: State<'_, Downloads>, id: u64) {
    if let Some(m) = manager_id(&dl, id) {
        dl.manager.pause(m);
    }
}

#[tauri::command]
pub async fn resume_download(
    ctx: State<'_, Ctx>,
    dl: State<'_, Downloads>,
    id: u64,
) -> CmdResult<()> {
    // After a failure the update queue has moved on. Retrying only the
    // transfer would leave a new archive with nobody to install it.
    if lock(&dl.book).items.get(&id).is_some_and(|r| {
        r.state == RecState::Failed && r.meta.as_ref().is_some_and(|m| m.mod_update)
    }) {
        return Err(CmdError::user("Start this update again from the Mods page."));
    }
    if let Some(m) = manager_id(&dl, id) {
        dl.manager.resume(m);
        return Ok(());
    }
    // From a previous session: fetch fresh links (works for premium accounts).
    let meta = lock(&dl.book).items.get(&id).and_then(|r| r.meta.clone());
    let Some(meta) = meta else {
        return Err(CmdError::user(
            "This download can't be restarted. Download it again from Nexus Mods.",
        ));
    };
    if !crate::nexus::is_premium(&ctx) {
        return Err(CmdError::user(
            "Free accounts need a fresh click: use \"Mod Manager Download\" on the file's Nexus Mods page.",
        ));
    }
    if meta.mod_update {
        return Err(CmdError::user(
            "Start this update again from the Mods page.",
        ));
    }
    start_nexus_file(&ctx, &meta.domain, meta.mod_id, meta.file_id, None, restart_purpose(&meta), meta.version.clone()).await?;
    let mut book = lock(&dl.book);
    // The new download starts over, so nothing can use the old partial file.
    if let Some(old) = book.items.remove(&id) {
        dispose_partial(&book.items, &old, download_dir(&ctx.games(), &ctx.paths, &old).as_deref());
    }
    dl.save(&book);
    Ok(())
}

/// A restarted download does what it was started for: a link Hearth only
/// downloaded still waits for the player to install it.
fn restart_purpose(meta: &DlMeta) -> DownloadPurpose {
    match &meta.collection {
        Some(tag) => DownloadPurpose::Collection(tag.clone()),
        None if meta.auto_install => DownloadPurpose::Install,
        None => DownloadPurpose::Download,
    }
}

#[tauri::command]
pub fn cancel_download(dl: State<'_, Downloads>, id: u64) {
    if let Some(m) = manager_id(&dl, id) {
        dl.manager.cancel(m);
    }
}

/// Whether another remaining record still points at this archive. Older
/// versions could publish two same-named downloads to one path, so removing
/// one record must not delete the file the other still needs.
fn path_in_use(items: &BTreeMap<u64, Record>, path: &Path) -> bool {
    items.values().any(|r| r.path.as_deref() == Some(path))
}

/// What happened to a forgotten record's archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Disposal {
    /// Deleted, freeing this many bytes.
    Freed(u64),
    /// Left alone: missing, still used by another record, or not Hearth's.
    Kept,
    /// Looks like the archive, but an older record can't prove it is: kept,
    /// and the record should stay so the player still sees the file.
    Unproven,
}

/// Deletes a forgotten record's archive unless a remaining record still uses
/// it or it can't be shown to be the file Hearth downloaded.
fn dispose_archive(items: &BTreeMap<u64, Record>, rec: &Record, download_dir: Option<&Path>) -> Disposal {
    let Some(path) = rec.path.as_deref().filter(|path| !path_in_use(items, path)) else {
        return Disposal::Kept;
    };
    match owned_archive(path, download_dir, rec).and_then(|owned| match owned {
        Ownership::Owned => {
            std::fs::remove_file(path)?;
            Ok(Disposal::Freed(rec.received))
        }
        Ownership::NotOwned => {
            tracing::warn!(path = %path.display(), "kept a file that no longer matches its download record");
            Ok(Disposal::Kept)
        }
        Ownership::Unproven => Ok(Disposal::Unproven),
    }) {
        Ok(disposal) => disposal,
        Err(e) if e.kind() == ErrorKind::NotFound => Disposal::Kept,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "couldn't verify or delete archive");
            Disposal::Kept
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Ownership {
    Owned,
    NotOwned,
    /// Everything cheap matches, but the record has no identity to compare
    /// and the archive is too large to hash under the downloads lock.
    Unproven,
}

fn owned_archive(path: &Path, download_dir: Option<&Path>, rec: &Record) -> io::Result<Ownership> {
    const HASH_LIMIT: u64 = 1024 * 1024;
    let Some(dir) = download_dir else { return Ok(Ownership::NotOwned) };
    let Some(parent) = dir.parent() else { return Ok(Ownership::NotOwned) };
    let metadata = path.symlink_metadata()?;
    if rec.state != RecState::Completed
        || !metadata.is_file()
        || metadata.len() != rec.received
        || redirected(&metadata)
        || redirected(&dir.symlink_metadata()?)
        || redirected(&parent.symlink_metadata()?)
        || path.canonicalize()?.parent() != Some(dir.canonicalize()?.as_path())
    {
        return Ok(Ownership::NotOwned);
    }
    match rec.stamp {
        // Same name and size is not enough: the file must be the one published.
        Some(recorded) => {
            if hearth_deploy::file_stamp(path)? != Some(recorded) {
                return Ok(Ownership::NotOwned);
            }
        }
        // Older records kept no identity, and hashing a large archive here
        // would hold the downloads lock.
        None if rec.received > HASH_LIMIT => return Ok(Ownership::Unproven),
        None => {}
    }
    if let Some(hash) = &rec.md5 && rec.received <= HASH_LIMIT {
        let mut data = Vec::new();
        std::fs::File::open(path)?.take(HASH_LIMIT + 1).read_to_end(&mut data)?;
        let same = data.len() as u64 == rec.received
            && hash.eq_ignore_ascii_case(&format!("{:x}", Md5::digest(data)));
        return Ok(if same { Ownership::Owned } else { Ownership::NotOwned });
    }
    Ok(Ownership::Owned)
}

/// Proves an older record's archive by hashing it (slow: run it outside the
/// downloads lock). Returns the file's stamp when the recorded MD5 matches and
/// the file didn't change while it was read, so the normal ownership check
/// can then delete it.
fn prove_by_hash(rec: &Record) -> io::Result<Option<hearth_deploy::FileStamp>> {
    let (Some(path), Some(hash)) = (rec.path.as_deref(), rec.md5.as_ref()) else {
        return Ok(None);
    };
    let Some(before) = hearth_deploy::file_stamp(path)? else { return Ok(None) };
    if !archive_unchanged(path, rec.received, None, std::slice::from_ref(hash))? {
        return Ok(None);
    }
    Ok((hearth_deploy::file_stamp(path)? == Some(before)).then_some(before))
}

#[cfg(windows)]
fn redirected(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn redirected(metadata: &std::fs::Metadata) -> bool {
    metadata.is_symlink()
}

/// A game set up on this PC keeps its folder after it was removed, so that
/// its archives can still be deleted from Downloads.
fn download_dir(games: &[GameDef], paths: &hearth_core::AppPaths, rec: &Record) -> Option<PathBuf> {
    rec.meta.as_ref()
        .filter(|meta| hearth_games::is_custom(&meta.game) || games.iter().any(|game| game.id == meta.game))
        .map(|meta| paths.downloads(&meta.game))
}

/// Removes a record and disposes of its archive. A record whose archive is
/// [`Disposal::Unproven`] is put back.
/// Deletes a forgotten record's partial download, which nothing can resume:
/// the record is gone, no other record names the file, and no job in this
/// session owns it (cancelling a job deletes its own). Only a
/// `.hearth-<16 alphanumerics>.part` file directly in the game's download
/// folder qualifies. Returns the bytes freed.
fn dispose_partial(items: &BTreeMap<u64, Record>, rec: &Record, download_dir: Option<&Path>) -> u64 {
    let Some(path) = rec.partial_path.as_deref() else { return 0 };
    if items.values().any(|r| r.partial_path.as_deref() == Some(path) || r.path.as_deref() == Some(path)) {
        return 0;
    }
    let remove = || -> io::Result<u64> {
        let Some(dir) = download_dir else { return Ok(0) };
        let named = path.file_name().and_then(|name| name.to_str()).is_some_and(crate::temp_work::download_partial_name);
        let metadata = path.symlink_metadata()?;
        if !named
            || !metadata.is_file()
            || redirected(&metadata)
            || redirected(&dir.symlink_metadata()?)
            || path.canonicalize()?.parent() != Some(dir.canonicalize()?.as_path())
        {
            return Ok(0);
        }
        std::fs::remove_file(path)?;
        Ok(metadata.len())
    };
    match remove() {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => 0,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "couldn't delete a partial download");
            0
        }
    }
}

fn forget_record(
    book: &mut Book,
    id: u64,
    dir_for: &dyn Fn(&Record) -> Option<PathBuf>,
) -> Option<(Disposal, Option<DownloadId>)> {
    let rec = book.items.remove(&id)?;
    let dir = dir_for(&rec);
    let disposal = dispose_archive(&book.items, &rec, dir.as_deref());
    if disposal == Disposal::Unproven {
        book.items.insert(id, rec);
        return Some((disposal, None));
    }
    let job = book.untrack(id);
    if job.is_some() {
        return Some((disposal, job));
    }
    let partial = dispose_partial(&book.items, &rec, dir.as_deref());
    let disposal = match disposal {
        Disposal::Freed(bytes) => Disposal::Freed(bytes + partial),
        _ if partial > 0 => Disposal::Freed(partial),
        other => other,
    };
    Some((disposal, None))
}

/// Shown when Remove leaves an older download's file in place.
fn kept_file_note(path: &Path) -> String {
    format!(
        "Firefellow couldn't confirm that {} is still the file it downloaded, so it left the file in place. \
         Delete it yourself if you don't need it.",
        path.display()
    )
}

/// Forgets a finished download and deletes its archive (installed mods stay).
/// An older record's large archive is hashed first, outside the lock. If it
/// can't be confirmed, the entry goes but the file stays, and the returned
/// note says where it is.
#[tauri::command]
pub async fn remove_download(ctx: State<'_, Ctx>, id: u64) -> CmdResult<Option<String>> {
    let ctx = ctx.inner().clone();
    blocking(move || {
        let dl = ctx.app.state::<Downloads>();
        let games = ctx.games();
        let dir_for = |rec: &Record| download_dir(&games, &ctx.paths, rec);
        let unproven = {
            let mut book = lock(&dl.book);
            match forget_record(&mut book, id, &dir_for) {
                Some((Disposal::Unproven, _)) => book.items.get(&id).cloned(),
                Some((_, job)) => {
                    if let Some(job) = job {
                        dl.manager.cancel(job);
                    }
                    dl.save(&book);
                    dl.changed.notify_waiters();
                    None
                }
                None => None,
            }
        };
        let Some(rec) = unproven else { return Ok(None) };
        let proven = prove_by_hash(&rec)?;
        let mut book = lock(&dl.book);
        let note = remove_proven(&mut book, id, &rec, proven, &dir_for);
        dl.save(&book);
        dl.changed.notify_waiters();
        Ok(note)
    })
    .await
}

/// Second half of removing an older record: deletes the archive only when
/// hashing proved it, otherwise forgets the entry and names the kept file.
fn remove_proven(
    book: &mut Book,
    id: u64,
    hashed: &Record,
    proven: Option<hearth_deploy::FileStamp>,
    dir_for: &dyn Fn(&Record) -> Option<PathBuf>,
) -> Option<String> {
    let current = book.items.remove(&id)?;
    let path = current.path.clone()?;
    let disposal = match proven {
        Some(stamp) if current.path == hashed.path && current.received == hashed.received => {
            let proven = Record { stamp: Some(stamp), ..current };
            dispose_archive(&book.items, &proven, dir_for(&proven).as_deref())
        }
        _ => Disposal::Kept,
    };
    match disposal {
        Disposal::Freed(_) => None,
        _ if !path.exists() => None,
        _ => Some(kept_file_note(&path)),
    }
}

/// What "Clear installed" removed.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearedDownloads {
    pub count: u32,
    pub bytes: u64,
    /// Older downloads kept because their files can't be confirmed cheaply.
    pub kept: u32,
}

/// Forgets every download whose mod is installed (deleting its archive to
/// free space) plus failed and cancelled ones. Returns the jobs to cancel.
fn clear_book(
    book: &mut Book,
    dir_for: &dyn Fn(&Record) -> Option<PathBuf>,
) -> (ClearedDownloads, Vec<DownloadId>) {
    let gone: Vec<u64> = book
        .items
        .values()
        .filter(|r| match r.state {
            RecState::Completed => r.installed,
            RecState::Failed | RecState::Cancelled => true,
            _ => false,
        })
        .map(|r| r.id)
        .collect();
    let mut cleared = ClearedDownloads::default();
    let mut jobs = Vec::new();
    for id in gone {
        match forget_record(book, id, dir_for) {
            Some((Disposal::Unproven, _)) => cleared.kept += 1,
            Some((disposal, job)) => {
                cleared.count += 1;
                if let Disposal::Freed(bytes) = disposal {
                    cleared.bytes += bytes;
                }
                jobs.extend(job);
            }
            None => {}
        }
    }
    (cleared, jobs)
}

/// Clears installed, failed and cancelled downloads in one save. Downloads
/// that are still waiting to be installed or running are kept, and so are
/// older ones whose large archives can't be confirmed without hashing: they
/// stay listed so Remove can check and delete them one at a time.
#[tauri::command]
pub fn clear_installed_downloads(ctx: State<'_, Ctx>, dl: State<'_, Downloads>) -> CmdResult<ClearedDownloads> {
    let games = ctx.games();
    let mut book = lock(&dl.book);
    let (cleared, jobs) = clear_book(&mut book, &|rec| download_dir(&games, &ctx.paths, rec));
    for job in jobs {
        dl.manager.cancel(job);
    }
    dl.save(&book);
    dl.changed.notify_waiters();
    Ok(cleared)
}

#[tauri::command]
pub async fn install_download(
    ctx: State<'_, Ctx>,
    id: u64,
) -> CmdResult<crate::dto::InstallOutcome> {
    let dl = ctx.app.state::<Downloads>();
    if lock(&dl.book)
        .items
        .get(&id)
        .and_then(|r| r.meta.as_ref())
        .is_some_and(|m| m.mod_update)
    {
        return Err(CmdError::user("Install this update from the Mods page."));
    }
    install_record(ctx.inner(), id, Unattended::No).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::DeployTarget;
    use hearth_core::store::NewMod;

    #[test]
    fn backfills_only_exact_completed_collection_downloads() {
        let store = Store::open_in_memory().unwrap();
        let install = |game: &str, mod_id, file_id| {
            store
                .insert_mod(&NewMod {
                    game: GameId::new(game),
                    name: "Example Mod".into(),
                    version: Some("1.0".into()),
                    author: None,
                    source: Some(ModSource::Nexus(NexusRef {
                        domain: game.into(),
                        mod_id,
                        file_id: Some(file_id),
                    })),
                    staging_dir: "mods/example".into(),
                    target: DeployTarget::ModDir,
                    installed_at: 1,
                    category_id: None,
                })
                .unwrap()
                .id
        };
        let known = install("cyberpunk2077", 3, 4);
        let unknown = install("cyberpunk2077", 3, 5);
        let different_game = install("witcher3", 3, 4);
        let different_mod = install("cyberpunk2077", 2, 4);
        let different_file = install("cyberpunk2077", 3, 6);
        let interrupted = install("cyberpunk2077", 3, 7);
        let untagged = install("cyberpunk2077", 3, 8);

        let mut book = Book::default();
        for (file_id, state, session) in [
            (4, RecState::Completed, Some("known")),
            (5, RecState::Completed, Some("old")),
            (7, RecState::Failed, Some("known")),
            (8, RecState::Completed, None),
        ] {
            book.items.insert(
                file_id,
                Record {
                    id: file_id,
                    name: "Example archive".into(),
                    state,
                    received: 0,
                    total: None,
                    error: None,
                    path: Some("downloads/example.zip".into()),
                    partial_path: None,
                    md5: None,
                    meta: Some(DlMeta {
                        game: GameId::new("cyberpunk2077"),
                        domain: "cyberpunk2077".into(),
                        mod_id: 3,
                        file_id,
                        mod_name: None,
                        version: None,
                        author: None,
                        collection: session.map(|session| CollectionTag {
                            session: session.into(),
                            key: "item".into(),
                        }),
                        auto_install: false,
                        install_profile: None,
                        mod_update: false,
                         nexus_category_id: None,
                        game_guessed: false,
                        game_name: None,
                    }),
                    installed: false,
                    stamp: None,
                    speed: 0.0,
                },
            );
        }
        let collection = CollectionMembership {
            name: "Example Collection".into(),
            slug: Some("example".into()),
            revision: Some(2),
            tested_version: None,
        };

        backfill_collection_membership(
            &store,
            &book,
            &HashMap::from([("known".into(), collection.clone())]),
        )
        .unwrap();
        backfill_collection_membership(&store, &book, &HashMap::new()).unwrap();
        assert_eq!(
            store.collection_membership(known).unwrap(),
            Some(CollectionMembership {
                tested_version: Some("1.0".into()),
                ..collection
            })
        );
        assert_eq!(
            store.collection_membership(unknown).unwrap(),
            Some(CollectionMembership {
                name: "a collection".into(),
                slug: None,
                revision: None,
                tested_version: Some("1.0".into()),
            })
        );
        for id in [
            different_game,
            different_mod,
            different_file,
            interrupted,
            untagged,
        ] {
            assert!(store.collection_membership(id).unwrap().is_none());
        }
    }

    fn delete_unused_archive(items: &BTreeMap<u64, Record>, rec: &Record, dir: Option<&Path>) -> u64 {
        match dispose_archive(items, rec, dir) {
            Disposal::Freed(bytes) => bytes,
            Disposal::Kept | Disposal::Unproven => 0,
        }
    }

    fn game(id: &str) -> GameDef {
        hearth_games::find_game(&GameId::new(id)).unwrap()
    }

    fn meta_for(game: &str, guessed: bool) -> DlMeta {
        DlMeta {
            game: GameId::new(game),
            domain: "skyrimspecialedition".into(),
            mod_id: 1,
            file_id: 2,
            mod_name: None,
            version: None,
            author: None,
            collection: None,
            auto_install: true,
            install_profile: None,
            mod_update: false,
            nexus_category_id: None,
            game_guessed: guessed,
            game_name: None,
        }
    }

    #[test]
    fn games_sharing_a_nexus_domain_resolve_to_the_one_the_player_uses() {
        let games = vec![game("skyrimse"), game("fallout4"), game("skyrimvr"), game("fallout4vr")];
        let ids = |ids: &[&str]| ids.iter().map(|id| GameId::new(*id)).collect::<HashSet<_>>();
        let chosen = |domain, active: Option<&str>, managed: &[&str]| {
            match resolve_domain_game(&games, domain, active.map(GameId::new).as_ref(), &ids(managed)) {
                DomainGame::Chosen { game, guessed } => Some((game.id.to_string(), guessed)),
                _ => None,
            }
        };
        let pick = |id: &str, guessed| Some((id.to_string(), guessed));

        // VR-only players get VR, not a request to set up the flat edition.
        assert_eq!(chosen("skyrimspecialedition", None, &["skyrimvr"]), pick("skyrimvr", false));
        assert_eq!(chosen("FALLOUT4", Some("fallout4vr"), &["fallout4vr"]), pick("fallout4vr", false));
        // The active game wins when both editions are set up.
        assert_eq!(chosen("skyrimspecialedition", Some("skyrimvr"), &["skyrimse", "skyrimvr"]), pick("skyrimvr", false));
        assert_eq!(chosen("skyrimspecialedition", Some("skyrimse"), &["skyrimse", "skyrimvr"]), pick("skyrimse", false));
        // Another game is active: the only set-up edition, or a marked guess.
        assert_eq!(chosen("skyrimspecialedition", Some("fallout4"), &["fallout4", "skyrimvr"]), pick("skyrimvr", false));
        assert_eq!(chosen("skyrimspecialedition", Some("fallout4"), &["fallout4", "skyrimvr", "skyrimse"]), pick("skyrimse", true));
        // An active game that isn't set up doesn't count.
        assert_eq!(chosen("skyrimspecialedition", Some("skyrimvr"), &["skyrimse"]), pick("skyrimse", false));

        let not_set_up = resolve_domain_game(&games, "skyrimspecialedition", None, &ids(&["fallout4"]));
        let DomainGame::NotSetUp(candidates) = not_set_up else { panic!("{not_set_up:?}") };
        assert_eq!(either_name(&candidates), "Skyrim Special Edition or Skyrim VR");
        assert_eq!(resolve_domain_game(&games, "witcher3", None, &ids(&["fallout4"])), DomainGame::Unsupported);
    }

    #[test]
    fn a_game_without_a_nexus_page_gets_no_downloads_by_mistake() {
        let own = GameDef { id: GameId::new("custom-example-quest"), nexus_domain: String::new(), ..game("skyrimse") };
        let managed = HashSet::from([own.id.clone()]);
        assert_eq!(resolve_domain_game(std::slice::from_ref(&own), "", Some(&own.id), &managed), DomainGame::Unsupported);
        let linked = GameDef { nexus_domain: "examplequest".into(), ..own };
        let games = [linked.clone()];
        let found = resolve_domain_game(&games, "examplequest", None, &managed);
        assert!(matches!(found, DomainGame::Chosen { game, guessed: false } if game.id == linked.id), "{found:?}");
    }

    #[test]
    fn a_download_outlives_the_game_it_was_for() {
        let mut meta = meta_for("custom-example-quest", false);
        assert_eq!(download_game_label(&meta), "custom-example-quest");
        meta.game_name = Some("Example Quest".into());
        assert_eq!(download_game_label(&meta), "Example Quest");

        // Its archives can still be deleted after the game was removed.
        let paths = hearth_core::AppPaths::at(PathBuf::from("hearth"));
        let mut rec = Record {
            id: 1,
            name: "Better Lanterns.zip".into(),
            state: RecState::Completed,
            received: 7,
            total: Some(7),
            error: None,
            path: None,
            partial_path: None,
            md5: None,
            meta: Some(meta),
            installed: false,
            stamp: None,
            speed: 0.0,
        };
        assert_eq!(download_dir(&[], &paths, &rec), Some(paths.downloads(&GameId::new("custom-example-quest"))));
        rec.meta = Some(meta_for("skyrimse", false));
        assert_eq!(download_dir(&[], &paths, &rec), None);
    }

    #[test]
    fn a_download_installs_only_into_the_game_it_was_downloaded_for() {
        let games = vec![game("skyrimse"), game("fallout4"), game("skyrimvr")];
        assert!(check_download_game(&meta_for("skyrimvr", false), &game("skyrimvr"), &games).is_ok());
        for active in ["fallout4", "skyrimse"] {
            let error = check_download_game(&meta_for("skyrimvr", false), &game(active), &games).unwrap_err();
            assert_eq!(error.to_string(), "This download is for Skyrim VR. Switch to Skyrim VR to install it.");
        }
        // A guessed edition can go to either edition, never another game.
        let guessed = meta_for("skyrimse", true);
        assert!(check_download_game(&guessed, &game("skyrimvr"), &games).is_ok());
        assert_eq!(
            check_download_game(&guessed, &game("fallout4"), &games).unwrap_err().to_string(),
            "This download is for Skyrim Special Edition or Skyrim VR. Switch to one of them to install it."
        );
    }

    #[test]
    fn automatic_installs_wait_when_the_game_or_profile_changed() {
        let skyrim = GameId::new("skyrimse");
        let mut meta = meta_for("skyrimse", false);
        meta.install_profile = Some(3);
        assert_eq!(auto_install_decision(&meta, &skyrim, 3), AutoInstall::Install);
        assert_eq!(auto_install_decision(&meta, &skyrim, 4), AutoInstall::OtherProfile(3));
        assert_eq!(auto_install_decision(&meta, &GameId::new("skyrimvr"), 3), AutoInstall::OtherGame);
        // Started while another game was active: no profile was captured.
        meta.install_profile = None;
        assert_eq!(auto_install_decision(&meta, &skyrim, 4), AutoInstall::Install);
    }

    #[test]
    fn a_restarted_download_does_what_it_was_started_for() {
        let mut meta = meta_for("skyrimse", false);
        assert!(matches!(restart_purpose(&meta), DownloadPurpose::Install));
        // A link from outside Hearth that it only downloaded.
        meta.auto_install = false;
        assert!(matches!(restart_purpose(&meta), DownloadPurpose::Download));
        let tag = CollectionTag { session: "s".into(), key: "k".into() };
        meta.collection = Some(tag.clone());
        assert!(matches!(restart_purpose(&meta), DownloadPurpose::Collection(t) if t == tag));
    }

    #[test]
    fn a_shared_archive_is_deleted_only_with_its_last_record() {
        // Version 0.2.15 could publish two same-named downloads to one path.
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("shared.zip");
        std::fs::write(&shared, b"archive").unwrap();
        let record = |id| Record {
            id,
            name: "shared.zip".into(),
            state: RecState::Completed,
            received: 7,
            total: Some(7),
            error: None,
            path: Some(shared.clone()),
            partial_path: None,
            md5: None,
            meta: None,
            installed: id == 1,
            stamp: None,
            speed: 0.0,
        };
        let mut items = BTreeMap::from([(1, record(1)), (2, record(2))]);

        let installed = items.remove(&1).unwrap();
        assert_eq!(delete_unused_archive(&items, &installed, Some(dir.path())), 0);
        assert_eq!(std::fs::read(&shared).unwrap(), b"archive");

        let survivor = items.remove(&2).unwrap();
        assert_eq!(delete_unused_archive(&items, &survivor, Some(dir.path())), 7);
        assert!(!shared.exists());
    }

    #[test]
    fn clearing_an_archive_keeps_replacements_and_files_outside_the_game_folder() {
        let dir = tempfile::tempdir().unwrap();
        let downloads = dir.path().join("downloads");
        std::fs::create_dir(&downloads).unwrap();
        let path = downloads.join("archive.zip");
        let mut record = Record {
            id: 1,
            name: "archive.zip".into(),
            state: RecState::Completed,
            received: 3,
            total: Some(3),
            error: None,
            path: Some(path.clone()),
            partial_path: None,
            md5: Some(format!("{:x}", Md5::digest(b"mod"))),
            meta: None,
            installed: true,
            stamp: None,
            speed: 0.0,
        };
        let remaining = BTreeMap::new();
        for replacement in [b"replacement".as_slice(), b"new"] {
            std::fs::write(&path, replacement).unwrap();
            assert_eq!(delete_unused_archive(&remaining, &record, Some(&downloads)), 0);
            assert_eq!(std::fs::read(&path).unwrap(), replacement);
        }
        let outside = dir.path().join("archive.zip");
        std::fs::write(&outside, b"mod").unwrap();
        record.path = Some(outside.clone());
        assert_eq!(delete_unused_archive(&remaining, &record, Some(&downloads)), 0);
        assert!(outside.is_file());
        std::fs::write(&path, b"mod").unwrap();
        record.path = Some(path.clone());
        assert_eq!(delete_unused_archive(&remaining, &record, Some(&downloads)), 3);
        assert!(!path.exists());
    }

    fn large_record(path: &Path, bytes: &[u8]) -> Record {
        Record {
            id: 1,
            name: "large.zip".into(),
            state: RecState::Completed,
            received: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            error: None,
            path: Some(path.to_path_buf()),
            partial_path: None,
            md5: Some(format!("{:x}", Md5::digest(bytes))),
            meta: None,
            installed: true,
            stamp: hearth_deploy::file_stamp(path).unwrap(),
            speed: 0.0,
        }
    }

    #[test]
    fn clearing_keeps_a_large_same_size_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let downloads = dir.path().join("downloads");
        std::fs::create_dir(&downloads).unwrap();
        let path = downloads.join("large.zip");
        let original = vec![1_u8; 2 * 1024 * 1024];
        std::fs::write(&path, &original).unwrap();
        let record = large_record(&path, &original);
        assert!(record.stamp.is_some());

        // Another file of the same size takes the archive's name.
        std::fs::rename(&path, dir.path().join("moved.zip")).unwrap();
        let replacement = vec![2_u8; original.len()];
        std::fs::write(&path, &replacement).unwrap();
        assert_eq!(delete_unused_archive(&BTreeMap::new(), &record, Some(&downloads)), 0);
        assert_eq!(std::fs::read(&path).unwrap(), replacement);

        // Records from before identities were kept can't prove ownership.
        let legacy = Record { stamp: None, ..large_record(&path, &replacement) };
        assert_eq!(delete_unused_archive(&BTreeMap::new(), &legacy, Some(&downloads)), 0);
        assert!(path.is_file());

        // The archive Hearth published is still deleted.
        let owned = large_record(&path, &replacement);
        assert_eq!(delete_unused_archive(&BTreeMap::new(), &owned, Some(&downloads)), replacement.len() as u64);
        assert!(!path.exists());
    }

    #[test]
    fn clear_keeps_older_downloads_it_cannot_confirm_and_remove_checks_them() {
        let dir = tempfile::tempdir().unwrap();
        let downloads = dir.path().join("downloads");
        std::fs::create_dir(&downloads).unwrap();
        let path = downloads.join("large.zip");
        let bytes = vec![3_u8; 2 * 1024 * 1024];
        std::fs::write(&path, &bytes).unwrap();
        let legacy = Record { stamp: None, ..large_record(&path, &bytes) };
        let dir_for = |_: &Record| Some(downloads.clone());
        let mut book = Book::default();
        book.items.insert(1, legacy.clone());

        // Clear leaves both the file and its entry, and says so.
        let (cleared, _) = clear_book(&mut book, &dir_for);
        assert_eq!((cleared.count, cleared.bytes, cleared.kept), (0, 0, 1));
        assert!(book.items.contains_key(&1));
        assert!(path.is_file());

        // Remove hashes it; a match proves it and the file is deleted.
        let proven = prove_by_hash(&legacy).unwrap();
        assert!(proven.is_some());
        assert_eq!(remove_proven(&mut book, 1, &legacy, proven, &dir_for), None);
        assert!(book.items.is_empty());
        assert!(!path.exists());

        // A same-size file that isn't the download stays, and the note names it.
        std::fs::write(&path, vec![4_u8; bytes.len()]).unwrap();
        book.items.insert(1, legacy.clone());
        let proven = prove_by_hash(&legacy).unwrap();
        assert_eq!(proven, None);
        let note = remove_proven(&mut book, 1, &legacy, proven, &dir_for).unwrap();
        assert!(note.contains(&path.display().to_string()), "{note}");
        assert!(book.items.is_empty());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), bytes.len() as u64);
    }

    #[test]
    fn a_changed_archive_is_not_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mod.zip");
        std::fs::write(&path, b"original").unwrap();
        let record = large_record(&path, b"original");
        let hashes = vec![record.md5.clone().unwrap()];
        let unchanged = |stamp, hashes: &[String]| archive_unchanged(&path, 8, stamp, hashes).unwrap();
        assert!(unchanged(record.stamp, &hashes));

        // Same size, different bytes.
        std::fs::write(&path, b"replaced").unwrap();
        assert!(!unchanged(record.stamp, &hashes));
        // Without a hash, a different file in its place doesn't count either.
        // (The old file stays alive so its identity can't be reused.)
        std::fs::rename(&path, dir.path().join("kept.zip")).unwrap();
        std::fs::write(&path, b"original").unwrap();
        assert!(!unchanged(record.stamp, &[]));
        assert!(unchanged(record.stamp, &hashes));
        // A collection expecting other bytes, or a truncated file, downloads again.
        assert!(!unchanged(record.stamp, &[hashes[0].clone(), format!("{:x}", Md5::digest(b"other"))]));
        std::fs::write(&path, b"orig").unwrap();
        assert!(!unchanged(None, &hashes));
        std::fs::remove_file(&path).unwrap();
        assert!(!unchanged(None, &hashes));
    }

    #[test]
    fn startup_clears_removed_archives_without_removing_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("downloads.json");
        let gone = dir.path().join("gone.zip");
        let kept = dir.path().join("kept.zip");
        std::fs::write(&gone, b"removed outside Hearth").unwrap();
        std::fs::write(&kept, b"another archive").unwrap();
        let records = serde_json::json!({
            "next_id": 3,
            "items": {
                "1": {
                    "id": 1, "name": "gone.zip", "state": "completed",
                    "received": 22, "path": gone, "installed": true
                },
                "2": {
                    "id": 2, "name": "gone.zip", "state": "failed",
                    "received": 22, "path": gone, "installed": false
                },
                "3": {
                    "id": 3, "name": "kept.zip", "state": "completed",
                    "received": 15, "path": kept, "installed": true
                }
            }
        });
        std::fs::write(&file, records.to_string()).unwrap();
        std::fs::remove_file(&gone).unwrap();
        let before = read_book(&file).unwrap();
        assert_eq!(delete_unused_archive(&before.items, &before.items[&1], Some(dir.path())), 0);
        assert_eq!(delete_unused_archive(&BTreeMap::new(), &before.items[&1], Some(dir.path())), 0);

        let store = Store::open_in_memory().unwrap();
        let collections = crate::collections::Collections::load(dir.path().join("collections.json"), &store);
        let downloads = Downloads::new(file.clone(), &store, &collections);
        let book = lock(&downloads.book);
        let missing = view(&book.items[&1]);
        assert!(matches!(missing.state, DownloadStateView::Failed));
        assert_eq!(missing.error.as_deref(), Some(MISSING_ARCHIVE));
        assert!(missing.path.is_none() && missing.installed);
        assert!(!path_in_use(&book.items, &gone));
        assert!(path_in_use(&book.items, &kept));
        assert_eq!(std::fs::read(&kept).unwrap(), b"another archive");

        let saved = read_book(&file).unwrap();
        for id in [1, 2] {
            assert_eq!(saved.items[&id].state, RecState::Failed);
            assert!(saved.items[&id].path.is_none());
        }
        assert_eq!(saved.items[&3].path.as_deref(), Some(kept.as_path()));

        // A new file with the old name is not owned by the failed records.
        std::fs::write(&gone, b"replacement").unwrap();
        assert_eq!(delete_unused_archive(&saved.items, &saved.items[&1], Some(dir.path())), 0);
        assert_eq!(std::fs::read(&gone).unwrap(), b"replacement");
    }

    fn failed_with_partial(id: u64, partial: &Path) -> Record {
        Record {
            id,
            name: "Better Armor-1234-1-0.zip".into(),
            state: RecState::Failed,
            received: 0,
            total: None,
            error: Some(INTERRUPTED.into()),
            path: None,
            partial_path: Some(partial.to_path_buf()),
            md5: None,
            meta: None,
            installed: false,
            stamp: None,
            speed: 0.0,
        }
    }

    #[test]
    fn interrupted_downloads_are_marked_once_and_show_the_mod_name() {
        let mut rec = failed_with_partial(1, Path::new("downloads/.hearth-AbC123dEf456GhI7.part"));
        rec.state = RecState::Downloading;
        rec.error = None;
        rec.received = 23;
        rec.meta = Some(DlMeta {
            game: GameId::new("skyrimse"),
            domain: "skyrimspecialedition".into(),
            mod_id: 1234,
            file_id: 11,
            mod_name: Some("Better Armor".into()),
            version: None,
            author: None,
            collection: None,
            auto_install: true,
            install_profile: None,
            mod_update: false,
            nexus_category_id: None,
            game_guessed: false,
            game_name: None,
        });
        assert!(rec.mark_interrupted());
        assert!(!rec.mark_interrupted());
        let shown = view(&rec);
        assert!(shown.interrupted);
        assert_eq!(shown.error.as_deref(), Some(INTERRUPTED));
        assert_eq!(shown.mod_name.as_deref(), Some("Better Armor"));
        assert_eq!(shown.name, "Better Armor-1234-1-0.zip");

        // Saved by an older version: same meaning, current wording.
        rec.error = Some(LEGACY_INTERRUPTED.into());
        assert!(rec.mark_interrupted());
        assert!(view(&rec).interrupted);
        rec.error = Some("Link expired.".into());
        assert!(!rec.mark_interrupted() && !view(&rec).interrupted);
    }

    #[test]
    fn forgetting_an_interrupted_download_deletes_only_its_own_partial() {
        let dir = tempfile::tempdir().unwrap();
        let downloads = dir.path().join("downloads");
        std::fs::create_dir(&downloads).unwrap();
        let partial = downloads.join(".hearth-AbC123dEf456GhI7.part");
        let shared = downloads.join(".hearth-ZyX987wVu654TsR3.part");
        let lookalike = downloads.join("notes.part");
        let outside = dir.path().join(".hearth-QwE123rTy456UiO7.part");
        for path in [&partial, &shared, &lookalike, &outside] {
            std::fs::write(path, b"half").unwrap();
        }
        let mut book = Book::default();
        book.items.insert(1, failed_with_partial(1, &partial));
        book.items.insert(2, failed_with_partial(2, &shared));
        let mut paused = failed_with_partial(3, &shared);
        paused.state = RecState::Paused;
        paused.error = None;
        book.items.insert(3, paused);
        book.items.insert(4, failed_with_partial(4, &lookalike));
        book.items.insert(5, failed_with_partial(5, &outside));

        let (cleared, jobs) = clear_book(&mut book, &|_| Some(downloads.clone()));
        assert!(jobs.is_empty());
        assert_eq!((cleared.count, cleared.bytes), (4, 4));
        assert!(!partial.exists());
        // Still named by a paused download, not Hearth's name, or elsewhere.
        assert!(shared.exists() && lookalike.exists() && outside.exists());
        assert_eq!(book.items.keys().copied().collect::<Vec<_>>(), [3]);
    }
}

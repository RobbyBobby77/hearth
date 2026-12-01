//! Shared application state. One `AppCtx` lives in Tauri's managed state;
//! commands borrow it. Locks are held briefly; anything slow runs on
//! `spawn_blocking` or a tokio task.

use crate::error::{CmdError, CmdResult};
use hearth_core::store::{GameInstall, Store};
use hearth_core::{AppPaths, GameDef, GameId, ModId, Progress, ProfileId, ProgressSink};
use hearth_games::DetectedInstall;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{AppHandle, Emitter};

/// Cached per-mod file statistics (walking staging folders is not free).
#[derive(Debug, Clone, Copy, Default)]
pub struct ModStats {
    pub files: u64,
    pub bytes: u64,
}

/// Per-mod conflict counts from the last deployment plan.
#[derive(Debug, Clone, Copy, Default)]
pub struct ConflictStats {
    /// Files this mod provides that override another mod's copy.
    pub overwrites: u64,
    /// Files this mod ships that a higher-priority mod overrides.
    pub overwritten_by: u64,
}

/// The currently selected, managed game with everything commands need.
#[derive(Debug, Clone)]
pub struct ActiveGame {
    pub def: GameDef,
    pub install: GameInstall,
    pub profile: ProfileId,
    pub staging_root: PathBuf,
}

pub struct AppCtx {
    pub app: AppHandle,
    pub paths: AppPaths,
    pub(crate) store: Mutex<Store>,
    pub games: Vec<GameDef>,
    pub detected: Mutex<Vec<DetectedInstall>>,
    pub installs: Mutex<HashMap<String, crate::install::InstallSession>>,
    pub extraction_cancelled: AtomicBool,
    pub deploy_lock: tokio::sync::Mutex<()>,
    pub profile_files_lock: Mutex<()>,
    pub stats: Mutex<HashMap<ModId, ModStats>>,
    pub conflicts: Mutex<HashMap<ModId, ConflictStats>>,
    seq: AtomicU64,
}

pub type Ctx = Arc<AppCtx>;

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding a lock must not wedge the whole app.
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl AppCtx {
    pub fn new(app: AppHandle, paths: AppPaths, store: Store) -> Self {
        Self {
            app,
            paths,
            store: Mutex::new(store),
            games: hearth_games::supported_games(),
            detected: Mutex::new(Vec::new()),
            installs: Mutex::new(HashMap::new()),
            extraction_cancelled: AtomicBool::new(false),
            deploy_lock: tokio::sync::Mutex::new(()),
            profile_files_lock: Mutex::new(()),
            stats: Mutex::new(HashMap::new()),
            conflicts: Mutex::new(HashMap::new()),
            seq: AtomicU64::new(1),
        }
    }

    pub fn store(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }

    pub fn game_def(&self, id: &GameId) -> CmdResult<GameDef> {
        self.games
            .iter()
            .find(|g| &g.id == id)
            .cloned()
            .ok_or_else(|| CmdError::user(format!("Unknown game: {id}")))
    }

    pub fn active_game_id(&self) -> CmdResult<Option<GameId>> {
        Ok(self.store().get_setting::<GameId>("active_game")?)
    }

    /// Resolves the active managed game, creating a default profile if needed.
    pub fn active(&self) -> CmdResult<ActiveGame> {
        let id = self
            .active_game_id()?
            .ok_or_else(|| CmdError::user("No game selected. Add a game in Settings."))?;
        self.active_for(&id)
    }

    pub fn active_for(&self, id: &GameId) -> CmdResult<ActiveGame> {
        let def = self.game_def(id)?;
        let store = self.store();
        let mut install = store
            .install(id)?
            .ok_or_else(|| CmdError::user(format!("{} isn't set up yet.", def.name)))?;
        let profiles = store.profiles(id)?;
        let profile = match install.active_profile.filter(|p| profiles.iter().any(|x| x.id == *p)) {
            Some(p) => p,
            None => {
                let p = match profiles.first() {
                    Some(p) => p.id,
                    None => store.create_profile(id, "Default")?.id,
                };
                install.active_profile = Some(p);
                store.upsert_install(&install)?;
                p
            }
        };
        let staging_root = install
            .staging_dir
            .clone()
            .unwrap_or_else(|| self.paths.default_staging(id));
        Ok(ActiveGame { def, install, profile, staging_root })
    }

    pub fn next_id(&self, prefix: &str) -> String {
        format!("{prefix}-{}", self.seq.fetch_add(1, Ordering::Relaxed))
    }

    pub fn emit<T: Serialize + Clone>(&self, event: &str, payload: T) {
        if let Err(e) = self.app.emit(event, payload) {
            tracing::warn!(event, error = %e, "emit failed");
        }
    }

    /// A progress sink that forwards to the UI's `progress` event.
    pub fn progress_sink(&self) -> ProgressSink {
        let app = self.app.clone();
        Arc::new(move |p: Progress| {
            let _ = app.emit("progress", p);
        })
    }

    pub fn toast(&self, kind: &str, title: impl Into<String>, body: Option<String>) {
        #[derive(Serialize, Clone)]
        struct Toast {
            kind: String,
            title: String,
            body: Option<String>,
        }
        self.emit("toast", Toast { kind: kind.into(), title: title.into(), body });
    }
}

/// Runs blocking work off the async runtime, flattening the join error.
pub async fn blocking<T, F>(f: F) -> CmdResult<T>
where
    F: FnOnce() -> CmdResult<T> + Send + 'static,
    T: Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f).await?
}

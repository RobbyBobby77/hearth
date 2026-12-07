//! The collection checkpoint book. Download byte updates share a short write
//! window so large collections don't rewrite the book on every progress event.

use super::{Collections, Session};
use crate::ctx::lock;
use hearth_core::store::Store;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};
use tokio::sync::Notify;

const RECENT_HISTORY: usize = 5;
const HISTORY_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
const SAVE_INTERVAL: Duration = Duration::from_millis(250);

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub(super) struct Checkpoints {
    file: PathBuf,
    writer: Mutex<()>,
    pub(super) dirty: Notify,
}

fn prune(sessions: &mut HashMap<String, Session>, now: u64) {
    let mut finished: Vec<_> = sessions.values().filter(|s| s.finished()).collect();
    finished.sort_unstable_by_key(|s| (std::cmp::Reverse(s.updated_at), &s.id));
    let expired: Vec<_> = finished
        .into_iter()
        .skip(RECENT_HISTORY)
        .filter(|s| now.saturating_sub(s.updated_at) > HISTORY_AGE_MS)
        .map(|s| s.id.clone())
        .collect();
    for id in expired {
        sessions.remove(&id);
    }
}

impl Collections {
    pub fn load(file: PathBuf, store: &Store) -> Self {
        let mut sessions: HashMap<String, Session> = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "couldn't read collection checkpoints");
                HashMap::new()
            }),
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(error = %e, "couldn't open collection checkpoints");
                }
                HashMap::new()
            }
        };
        prune(&mut sessions, now());
        let mut migrated = false;
        for s in sessions.values_mut() {
            s.paused = !s.finished();
            if s.paused && s.target_profile.is_none() {
                let game = &s.prepared.game.id;
                match (store.install(game), store.profiles(game)) {
                    (Ok(Some(install)), Ok(profiles)) => {
                        s.target_profile = install.active_profile
                            .filter(|id| profiles.iter().any(|p| p.id == *id))
                            .or_else(|| profiles.first().map(|p| p.id));
                        migrated |= s.target_profile.is_some();
                    }
                    (Err(error), _) | (_, Err(error)) => {
                        tracing::warn!(%error, "couldn't resolve the profile for a saved collection");
                    }
                    _ => {}
                }
            }
        }
        let collections = Self {
            prepared: Mutex::default(),
            sessions: Mutex::new(sessions),
            persistence: Checkpoints {
                file,
                writer: Mutex::new(()),
                dirty: Notify::new(),
            },
            prepare_lock: tokio::sync::Mutex::new(()),
        };
        // Save any migrated profile before another startup can select a different one.
        if migrated && let Err(error) = collections.save() {
            tracing::warn!(%error, "couldn't save restored collection checkpoints");
        }
        collections
    }

    pub fn save(&self) -> io::Result<()> {
        // Snapshot after acquiring the writer so an older snapshot can't
        // replace a newer one, even when saving on shutdown.
        let _writer = lock(&self.persistence.writer);
        let bytes = {
            let mut sessions = lock(&self.sessions);
            prune(&mut sessions, now());
            if sessions.is_empty() && !self.persistence.file.exists() {
                return Ok(());
            }
            serde_json::to_vec(&*sessions)?
        };
        let file = &self.persistence.file;
        let tmp = file.with_extension("json.tmp");
        let mut handle = std::fs::File::create(&tmp)?;
        use std::io::Write;
        handle.write_all(&bytes)?;
        handle.sync_all()?;
        drop(handle);
        std::fs::rename(&tmp, file)
    }

    pub async fn save_changes(app: AppHandle) {
        let cols = app.state::<Collections>();
        loop {
            cols.persistence.dirty.notified().await;
            tokio::time::sleep(SAVE_INTERVAL).await;
            let app = app.clone();
            if let Err(e) =
                crate::ctx::blocking(move || Ok(app.state::<Collections>().save()?)).await
            {
                tracing::warn!(error = %e, "couldn't save collection checkpoints");
                tokio::time::sleep(Duration::from_secs(2)).await;
                cols.persistence.dirty.notify_one();
            }
        }
    }
}

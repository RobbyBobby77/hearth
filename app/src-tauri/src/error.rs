//! Command errors. Every subsystem error becomes a human-readable message for
//! the UI; details go to the log.

use serde::{Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
pub enum CmdError {
    #[error("{0}")]
    User(String),
    /// Nexus Mods' request limit held the request back. `retry_at` is the
    /// Unix time requests can start again, when known.
    #[error("{message}")]
    RateLimited { message: String, retry_at: Option<u64> },
    #[error(transparent)]
    Core(#[from] hearth_core::Error),
    #[error(transparent)]
    Game(#[from] hearth_games::GameError),
    #[error(transparent)]
    Install(#[from] hearth_install::InstallError),
    #[error(transparent)]
    Deploy(#[from] hearth_deploy::DeployError),
    #[error(transparent)]
    Plugins(#[from] hearth_plugins::PluginError),
    #[error(transparent)]
    BaldursGate3(#[from] hearth_bg3::Error),
    #[error(transparent)]
    Collections(#[from] hearth_collections::CollectionError),
    #[error("This collection's collection.json is larger than the 32 MiB limit.")]
    CollectionManifestTooLarge,
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("background task failed: {0}")]
    Join(#[from] tauri::Error),
}

impl CmdError {
    pub fn user(msg: impl Into<String>) -> Self {
        CmdError::User(msg.into())
    }
}

impl Serialize for CmdError {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        tracing::warn!(error = ?self, "command failed");
        s.serialize_str(&self.to_string())
    }
}

pub type CmdResult<T> = Result<T, CmdError>;

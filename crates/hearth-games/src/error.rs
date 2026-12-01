use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Failure from [`crate::launch`]. Detection never returns this: it skips a bad
/// store entry and logs instead.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GameError {
    #[error("Start the game once through Steam so Proton can set it up.")]
    MissingProtonPrefix,

    #[error("Choose the game folder from a Steam library.")]
    NotSteamInstall,

    #[error("install directory not found: {path}")]
    InstallNotFound { path: PathBuf },

    #[error("executable not found: {path}")]
    ExecutableNotFound { path: PathBuf },

    #[error("failed to launch {path}: {message}")]
    Launch { path: PathBuf, message: String },
}

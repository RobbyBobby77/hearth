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

    /// `message` is already plain advice; the path stays for the log.
    #[error("Couldn't start {}. {message}", file_name(path))]
    Launch { path: PathBuf, message: String },
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// Plain advice for a failed process start. Windows' own text can hold a raw
/// `%1` placeholder and an error number, so it goes to the log instead.
#[cfg(not(target_os = "linux"))]
pub(crate) fn launch_advice(error: &std::io::Error) -> String {
    const VERIFY: &str = "Verify the game's files in Steam or the store you got it from, then try again.";
    match (error.raw_os_error(), error.kind()) {
        // ERROR_BAD_EXE_FORMAT, ERROR_EXE_MACHINE_TYPE_MISMATCH
        (Some(193 | 216), _) => format!("Windows says this program can't run on this PC. The file may be damaged or replaced by a mod. {VERIFY}"),
        // ERROR_ELEVATION_REQUIRED
        (Some(740), _) => "It asks to run as administrator. Start the game once from its store, or start Firefellow as administrator.".into(),
        (_, std::io::ErrorKind::NotFound) => format!("The file is missing. {VERIFY}"),
        (_, std::io::ErrorKind::PermissionDenied) => {
            "Windows blocked it. Check whether your antivirus quarantined it, then try again.".into()
        }
        (Some(code), _) => format!("Windows couldn't start it (error {code}). {VERIFY}"),
        _ => format!("It couldn't be started. {VERIFY}"),
    }
}

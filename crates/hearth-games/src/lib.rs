//! Game definitions and install detection for Hearth.
//!
//! [`builtin_games`] is the supported set. [`detect_installs`] looks for those
//! games on Steam, GOG, the Epic Games Launcher, and Xbox. A bad manifest,
//! a missing registry key, or an offline library is logged with `tracing` and
//! skipped. The call does not fail and does not panic on store data.
//!
//! Store ids were checked against `vortex/extensions/games/`.

mod community_imported;
mod defs;
mod epic;
mod error;
mod imported;
mod ini_profile;
mod launch;
mod sims;
mod steam;
mod util;
mod vdf;
mod xbox;

#[cfg(windows)]
mod registry;
#[cfg(windows)]
mod winutil;

pub use defs::{
    StoreLayout, builtin_games, find_game, local_app_data_dir, my_games_dir, store_layout,
};
pub use ini_profile::{ProfileFiles, decode_ini, ini_get, ini_set, manages_inis, manages_local_saves, validate_ini};
pub use error::GameError;
pub use hearth_core::{GameDef, GameFamily, GameId, GameStore, GameSupport, StoreIds};
pub use launch::{game_is_running, launch, launch_for_store, verify_install};

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;

use crate::util::identity_key;

/// Resolve Windows' known folder, including a redirected Documents folder.
///
/// `HEARTH_DOCUMENTS_DIR` replaces that folder for tests and portable runs so
/// Hearth never reads the real Documents directory while a fixture is in use.
pub fn documents_directory() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("HEARTH_DOCUMENTS_DIR").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    dirs::document_dir()
}

/// Path for games whose regular mod files live outside the installation.
pub fn external_mod_directory(def: &GameDef) -> Option<PathBuf> {
    match def.family {
        GameFamily::BaldursGate3 => {
            let local = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty())?;
            Some(
                PathBuf::from(local)
                    .join(def.local_app_data_dir.as_ref()?)
                    .join(&def.mod_dir),
            )
        }
        GameFamily::Sims4 => {
            #[cfg(windows)]
            let locale = registry::sims4_registry_value("Locale");
            #[cfg(not(windows))]
            let locale: Option<String> = None;
            Some(sims::mods_folder(
                &documents_directory()?,
                locale.as_deref(),
            ))
        }
        _ => None,
    }
}

/// A game install found on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedInstall {
    pub game: GameId,
    pub path: PathBuf,
    pub store: GameStore,
}

/// Find installs of `defs`. Never fails: unreadable stores are logged and skipped.
pub fn detect_installs(defs: &[GameDef]) -> Vec<DetectedInstall> {
    if std::env::var_os("HEARTH_SKIP_GAME_DISCOVERY").as_deref() == Some(std::ffi::OsStr::new("1")) {
        return Vec::new();
    }
    with_quiet_io(|| detect_installs_inner(defs))
}

fn detect_installs_inner(defs: &[GameDef]) -> Vec<DetectedInstall> {
    let mut found = Vec::new();
    #[cfg(windows)]
    {
        if let Some(root) = registry::steam_install_dir() {
            found.extend(steam::scan_steam_root(&root, defs));
        }
        found.extend(registry::gog_installs(defs));
        for dir in registry::epic_manifest_dirs() {
            found.extend(epic::scan_manifests_dir(&dir, defs));
        }
        found.extend(xbox::scan_installed(defs));
        found.extend(registry::bethesda_installs(defs));
        if let Some(def) = defs.iter().find(|game| game.family == GameFamily::Sims4)
            && let Some(raw) = registry::sims4_registry_value("Install Dir")
            && let Some(path) = crate::util::trim_path(&raw)
        {
            crate::util::push_install(&mut found, &def.id, path, GameStore::Manual);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (defs, &mut found);
    }
    found.retain(|install| {
        defs.iter()
            .find(|def| def.id == install.game)
            .is_some_and(|def| verify_install(def, &install.path))
    });
    dedupe(found)
}

#[cfg(windows)]
fn with_quiet_io<T>(f: impl FnOnce() -> T) -> T {
    let _guard = winutil::quiet_io();
    f()
}

#[cfg(not(windows))]
fn with_quiet_io<T>(f: impl FnOnce() -> T) -> T {
    f()
}

fn dedupe(installs: Vec<DetectedInstall>) -> Vec<DetectedInstall> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for install in installs {
        let key = (
            install.game.as_str().to_string(),
            identity_key(&install.path),
        );
        if seen.insert(key) {
            out.push(install);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_installs_does_not_panic() {
        let found = detect_installs(&builtin_games());
        let mut seen = HashSet::new();
        for install in &found {
            assert!(!install.game.as_str().is_empty());
            assert!(install.path.is_dir());
            assert!(seen.insert((
                install.game.as_str().to_string(),
                identity_key(&install.path)
            )));
            let json = serde_json::to_string(install).unwrap();
            let back: DetectedInstall = serde_json::from_str(&json).unwrap();
            assert_eq!(install, &back);
        }
    }

    #[test]
    fn game_error_roundtrip() {
        let err = GameError::ExecutableNotFound {
            path: PathBuf::from(r"D:\Games\SkyrimSE.exe"),
        };
        let back: GameError = serde_json::from_str(&serde_json::to_string(&err).unwrap()).unwrap();
        assert_eq!(err, back);
    }
}

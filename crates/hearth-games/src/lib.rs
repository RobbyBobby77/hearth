//! Game definitions and install detection for Hearth.
//!
//! [`builtin_games`] is the supported set. [`detect_installs`] looks for those
//! games on Steam, GOG, the Epic Games Launcher, and Xbox. A bad manifest,
//! a missing registry key, or an offline library is logged with `tracing` and
//! skipped. The call does not fail and does not panic on store data.
//!
//! Store ids were checked against `vortex/extensions/games/`.

pub mod bannerlord;
mod community;
mod community_imported;
mod custom;
mod defs;
#[cfg(any(windows, test))]
mod epic;
mod error;
mod imported;
mod ini_profile;
mod launch;
mod library;
mod probe;
#[cfg(any(not(target_os = "linux"), test))]
mod sims;
mod steam;
mod util;
mod vdf;
#[cfg(any(windows, test))]
mod xbox;
mod paths;
#[cfg(target_os = "linux")]
mod linux_steam;

#[cfg(windows)]
mod registry;
#[cfg(windows)]
mod winutil;

pub use custom::{ModLayout, SetupProblem, SetupRequest, custom_game, is_custom, same_game};
pub use library::{InstalledTitle, containing_title, find_titles, installed_titles};
pub use probe::{FolderListing, FolderProblem, GameFindings, list_folder, probe_game};
pub use defs::{
    StoreLayout, builtin_games, find_game, local_app_data_dir, my_games_dir, store_layout,
};
pub use ini_profile::{IniText, ProfileFiles, decode_ini, ini_get, ini_set, manages_inis, manages_local_saves, validate_ini};
pub use error::GameError;
pub use hearth_core::{GameDef, GameFamily, GameId, GameStore, GameSupport, StoreIds};
pub use launch::{game_executable, game_is_running, launch, launch_for_store, verify_install};
pub use hearth_core::paths::game_path;
pub use paths::{game_external_mods, game_local_data, game_my_games};

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;

use crate::util::identity_key;

/// Game definitions exposed by the desktop app on this platform.
pub fn supported_games() -> Vec<GameDef> {
    let games = builtin_games();
    #[cfg(target_os = "linux")]
    let games = games.into_iter().filter(linux_steam::supports).collect();
    games
}

#[cfg(target_os = "linux")]
pub use linux_steam::require_proton;

/// Resolve Windows' known folder, including a redirected Documents folder.
///
/// `HEARTH_DOCUMENTS_DIR` replaces that folder for tests and portable runs so
/// Hearth never reads the real Documents directory while a fixture is in use.
/// On Linux each game has its own Documents inside its Proton prefix; use
/// [`game_my_games`] there.
#[cfg(not(target_os = "linux"))]
pub fn documents_directory() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("HEARTH_DOCUMENTS_DIR").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    dirs::document_dir()
}

/// Path for games whose regular mod files live outside the installation.
#[cfg(not(target_os = "linux"))]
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
    #[cfg(debug_assertions)]
    if std::env::var_os("HEARTH_SKIP_INSTALL_DISCOVERY").is_some() {
        return Vec::new();
    }
    with_quiet_io(|| detect_installs_inner(defs))
}

fn detect_installs_inner(defs: &[GameDef]) -> Vec<DetectedInstall> {
    let mut found: Vec<DetectedInstall> = Vec::new();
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
        if let Some(def) = defs.iter().find(|game| game.id.as_str() == "reddeadredemption2")
            && let Some(path) = registry::rockstar_install()
        {
            crate::util::push_install(&mut found, &def.id, path, GameStore::Manual);
        }
        if let Some(def) = defs.iter().find(|game| game.family == GameFamily::Sims4)
            && let Some(raw) = registry::sims4_registry_value("Install Dir")
            && let Some(path) = crate::util::trim_path(&raw)
        {
            crate::util::push_install(&mut found, &def.id, path, GameStore::Manual);
        }
    }
    #[cfg(target_os = "linux")]
    for root in linux_steam::steam_roots() {
        found.extend(steam::scan_steam_root(&root, defs));
    }
    #[cfg(not(any(windows, target_os = "linux")))]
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
    fn deduplicated_installs_roundtrip() {
        let fixture = tempfile::tempdir().unwrap();
        let install = DetectedInstall {
            game: GameId::new("skyrimse"),
            path: fixture.path().to_path_buf(),
            store: GameStore::Steam,
        };
        let found = dedupe(vec![install.clone(), install.clone()]);
        assert_eq!(found, vec![install]);
        let json = serde_json::to_string(&found).unwrap();
        assert_eq!(serde_json::from_str::<Vec<DetectedInstall>>(&json).unwrap(), found);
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

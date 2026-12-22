//! Registry lookups for Steam, GOG, Epic, and the Bethesda installer key.
//! Missing keys are "not installed", not errors. Anything else is logged and
//! skipped.

use std::path::PathBuf;

use hearth_core::{GameDef, GameStore};
use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE};

use crate::DetectedInstall;
use crate::defs::bethesda_registry_subkey;
use crate::util::{push_install, push_unique, trim_path};

pub(crate) fn rockstar_install() -> Option<PathBuf> {
    [r"SOFTWARE\Rockstar Games\Red Dead Redemption 2", r"SOFTWARE\WOW6432Node\Rockstar Games\Red Dead Redemption 2"]
        .iter()
        .find_map(|key| existing_dir(&reg_string(LOCAL_MACHINE, key, "InstallFolder")?))
}

pub(crate) fn steam_install_dir() -> Option<PathBuf> {
    if let Some(path) = reg_string(CURRENT_USER, r"Software\Valve\Steam", "SteamPath")
        && let Some(path) = existing_dir(&path)
    {
        return Some(path);
    }
    // Some installs only write the machine-wide InstallPath.
    for key in [r"SOFTWARE\WOW6432Node\Valve\Steam", r"SOFTWARE\Valve\Steam"] {
        if let Some(path) = reg_string(LOCAL_MACHINE, key, "InstallPath")
            && let Some(path) = existing_dir(&path)
        {
            return Some(path);
        }
    }
    None
}

pub(crate) fn sims4_registry_value(name: &str) -> Option<String> {
    // https://github.com/Nexus-Mods/Vortex/blob/master/extensions/games/game-sims4/src/index.js
    [
        r"SOFTWARE\Maxis\The Sims 4",
        r"SOFTWARE\WOW6432Node\Maxis\The Sims 4",
    ]
    .into_iter()
    .find_map(|key| reg_string(LOCAL_MACHINE, key, name).filter(|value| !value.trim().is_empty()))
}

pub(crate) fn gog_installs(defs: &[GameDef]) -> Vec<DetectedInstall> {
    let mut found = Vec::new();
    for entry in gog_entries() {
        let Some(def) = defs.iter().find(|def| {
            def.store_ids
                .gog
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&entry.id) || id.eq_ignore_ascii_case(&entry.key))
        }) else {
            continue;
        };
        push_install(&mut found, &def.id, entry.path, GameStore::Gog);
    }
    found
}

pub(crate) struct GogEntry {
    /// The registry key's own name, usually the same as `id`.
    pub key: String,
    pub id: String,
    pub name: Option<String>,
    pub path: PathBuf,
    /// An add-on for another game.
    pub add_on: bool,
}

pub(crate) fn gog_entries() -> Vec<GogEntry> {
    let mut found = Vec::new();
    for root in [
        r"SOFTWARE\WOW6432Node\GOG.com\Games",
        r"SOFTWARE\GOG.com\Games",
    ] {
        let Some(key) = open_key(LOCAL_MACHINE, root) else {
            continue;
        };
        let names = match key.keys() {
            Ok(keys) => keys.collect::<Vec<_>>(),
            Err(err) => {
                tracing::warn!(key = root, error = %err, "skipping GOG game list");
                continue;
            }
        };
        for name in names {
            let Some(game_key) = open_key(&key, &name) else {
                continue;
            };
            let Some(path) = reg_value(&game_key, &name, "path") else {
                continue;
            };
            if let Some(path) = trim_path(&path) {
                found.push(GogEntry {
                    id: game_key.get_string("gameID").unwrap_or_else(|_| name.clone()),
                    name: reg_value(&game_key, &name, "gameName").filter(|name| !name.trim().is_empty()),
                    add_on: reg_value(&game_key, &name, "dependsOn").is_some_and(|id| !id.trim().is_empty()),
                    key: name,
                    path,
                });
            }
        }
    }
    found
}

/// Manifest directories. The launcher's `AppDataPath` wins when it is set;
/// `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests` is always included.
pub(crate) fn epic_manifest_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for key in [
        r"SOFTWARE\Epic Games\EpicGamesLauncher",
        r"SOFTWARE\WOW6432Node\Epic Games\EpicGamesLauncher",
    ] {
        if let Some(data) = reg_string(LOCAL_MACHINE, key, "AppDataPath")
            && let Some(data) = trim_path(&data)
        {
            let manifests = if data
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("Manifests"))
            {
                data
            } else {
                data.join("Manifests")
            };
            push_unique(&mut dirs, manifests);
        }
    }
    let program_data = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    push_unique(
        &mut dirs,
        program_data
            .join("Epic")
            .join("EpicGamesLauncher")
            .join("Data")
            .join("Manifests"),
    );
    dirs
}

/// Bethesda's own installer key. Reported as [`GameStore::Manual`] because it
/// is not a store. Vortex queries the same `Installed Path` values.
pub(crate) fn bethesda_installs(defs: &[GameDef]) -> Vec<DetectedInstall> {
    let mut found = Vec::new();
    if let Some(def) = defs.iter().find(|game| game.id.as_str() == "enderalse")
        && let Some(path) = reg_string(CURRENT_USER, r"Software\SureAI\EnderalSE", "Install_Path")
        && let Some(path) = trim_path(&path)
    {
        // https://github.com/ModOrganizer2/modorganizer/issues/1455
        push_install(&mut found, &def.id, path, GameStore::Manual);
    }
    for hive in [
        r"SOFTWARE\WOW6432Node\Bethesda Softworks",
        r"SOFTWARE\Bethesda Softworks",
    ] {
        for def in defs {
            let Some(subkey) = bethesda_registry_subkey(&def.id) else {
                continue;
            };
            let key_path = format!("{hive}\\{subkey}");
            let Some(key) = open_key(LOCAL_MACHINE, &key_path) else {
                continue;
            };
            let Some(path) = reg_value(&key, &key_path, "Installed Path") else {
                continue;
            };
            if let Some(install) = trim_path(&path) {
                push_install(&mut found, &def.id, install, GameStore::Manual);
            }
        }
    }
    found
}

fn existing_dir(raw: &str) -> Option<PathBuf> {
    let path = trim_path(raw)?;
    if path.is_dir() {
        Some(path)
    } else {
        tracing::warn!(path = %path.display(), "registry install path is not a directory");
        None
    }
}

fn reg_string(root: &Key, subkey: &str, value: &str) -> Option<String> {
    let key = open_key(root, subkey)?;
    reg_value(&key, subkey, value)
}

fn reg_value(key: &Key, key_path: &str, value: &str) -> Option<String> {
    match key.get_string(value) {
        Ok(text) => Some(text),
        Err(err) if is_absent(err.code().0) => None,
        Err(err) => {
            tracing::warn!(key = key_path, value, error = %err, "skipping registry value");
            None
        }
    }
}

fn open_key(root: &Key, path: &str) -> Option<Key> {
    match root.open(path) {
        Ok(key) => Some(key),
        Err(err) if is_absent(err.code().0) => None,
        Err(err) => {
            tracing::warn!(key = path, error = %err, "skipping registry key");
            None
        }
    }
}

fn is_absent(code: i32) -> bool {
    const NOT_FOUND: i32 = 0x8007_0002u32 as i32;
    const PATH_NOT_FOUND: i32 = 0x8007_0003u32 as i32;
    code == NOT_FOUND || code == PATH_NOT_FOUND || code == 2 || code == 3
}

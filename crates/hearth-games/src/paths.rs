use std::path::{Path, PathBuf};

use crate::{GameDef, GameError, GameStore};

/// Resolve an existing Windows game path using its physical casing on Linux.
/// A missing component retains the requested spelling for a new file or folder.
pub fn game_path(root: &Path, relative: impl AsRef<Path>) -> PathBuf {
    #[cfg(not(target_os = "linux"))]
    return root.join(relative);
    #[cfg(target_os = "linux")]
    {
        let mut path = root.to_path_buf();
        for part in relative.as_ref().components() {
            let exact = path.join(part);
            if exact.symlink_metadata().is_err()
                && let Some(name) = part.as_os_str().to_str()
                && let Ok(entries) = path.read_dir()
            {
                let folded = name.to_lowercase();
                let mut matches = entries
                    .flatten()
                    .map(|entry| entry.file_name())
                    .filter(|file| {
                        file.to_str()
                            .is_some_and(|file| file.to_lowercase() == folded)
                    });
                if let Some(found) = matches.next()
                    && matches.next().is_none()
                {
                    path.push(found);
                    continue;
                }
            }
            path = exact;
        }
        path
    }
}

pub fn game_local_data(
    def: &GameDef,
    install: &Path,
    store: GameStore,
) -> Result<Option<PathBuf>, GameError> {
    let Some(folder) = crate::local_app_data_dir(def, store) else {
        return Ok(None);
    };
    #[cfg(target_os = "linux")]
    let root = Some(game_path(
        &crate::linux_steam::steam_user(def, install)?,
        "AppData/Local",
    ));
    #[cfg(not(target_os = "linux"))]
    let root = {
        let _ = install;
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    };
    Ok(root.map(|root| game_path(&root, folder)))
}

pub fn game_my_games(
    def: &GameDef,
    install: &Path,
    store: GameStore,
) -> Result<Option<PathBuf>, GameError> {
    let Some(folder) = crate::my_games_dir(def, store) else {
        return Ok(None);
    };
    #[cfg(target_os = "linux")]
    let root = Some(game_path(
        &crate::linux_steam::steam_user(def, install)?,
        "Documents",
    ));
    #[cfg(not(target_os = "linux"))]
    let root = {
        let _ = install;
        crate::documents_directory()
    };
    Ok(root.map(|root| game_path(&root, Path::new("My Games").join(folder))))
}

pub fn game_external_mods(
    def: &GameDef,
    install: &Path,
    store: GameStore,
) -> Result<Option<PathBuf>, GameError> {
    #[cfg(target_os = "linux")]
    {
        if def.family == crate::GameFamily::BaldursGate3 {
            return Ok(
                game_local_data(def, install, store)?.map(|root| game_path(&root, &def.mod_dir))
            );
        }
        Ok(None)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (install, store);
        Ok(crate::external_mod_directory(def))
    }
}

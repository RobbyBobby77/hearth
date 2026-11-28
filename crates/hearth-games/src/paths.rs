use std::path::{Path, PathBuf};

use crate::{GameDef, GameError, GameStore, game_path};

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

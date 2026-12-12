use std::path::{Path, PathBuf};

use crate::steam::{is_steamapps_common, read_install_dir, steam_libraries};
use crate::{GameDef, GameError};

pub(crate) fn supports(def: &GameDef) -> bool {
    matches!(
        def.id.as_str(),
        "skyrimse"
            | "fallout4"
            | "cyberpunk2077"
            | "baldursgate3"
            | "monsterhunterwilds"
            | "eldenring"
            | "hogwartslegacy"
    )
}

pub(crate) fn steam_roots() -> Vec<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(fixture) = std::env::var_os("HEARTH_E2E_FIXTURE") {
        return vec![PathBuf::from(fixture).join("Steam")];
    }
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    discover_roots(&home, dirs::data_dir())
}

fn discover_roots(home: &Path, xdg_data: Option<PathBuf>) -> Vec<PathBuf> {
    // Steam layouts observed in Amethyst's Utils/launchers/steam.py.
    let candidates = [
        ".local/share/Steam",
        ".steam/steam",
        ".steam/root",
        ".steam/debian-installation",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        ".var/app/com.valvesoftware.Steam/data/Steam",
        "snap/steam/common/.local/share/Steam",
        "snap/steam/common/.steam/root",
    ];
    let mut roots = Vec::new();
    for root in xdg_data
        .map(|dir| dir.join("Steam"))
        .into_iter()
        .chain(candidates.iter().map(|dir| home.join(dir)))
    {
        if let Ok(root) = root.canonicalize()
            && root.join("steamapps").is_dir()
            && !roots.contains(&root)
        {
            roots.push(root);
        }
    }
    roots
}

/// Identify the app manifest for this install, including when a game is
/// selected by browsing to its folder before Hearth has completed discovery.
pub(crate) fn steam_app_id(def: &GameDef, install: &Path) -> Result<u32, GameError> {
    let common = install
        .parent()
        .filter(|path| is_steamapps_common(path))
        .ok_or(GameError::NotSteamInstall)?;
    let steamapps = common.parent().ok_or(GameError::NotSteamInstall)?;
    let canonical = install
        .canonicalize()
        .map_err(|_| GameError::NotSteamInstall)?;
    def.store_ids
        .steam
        .iter()
        .copied()
        .find(|id| {
            read_install_dir(&steamapps.join(format!("appmanifest_{id}.acf")))
                .ok()
                .flatten()
                .and_then(|name| common.join(name).canonicalize().ok())
                .is_some_and(|path| path == canonical)
        })
        .ok_or(GameError::NotSteamInstall)
}

pub fn require_proton(def: &GameDef, install: &Path) -> Result<(), GameError> {
    steam_user(def, install).map(|_| ())
}

pub(crate) fn steam_user(def: &GameDef, install: &Path) -> Result<PathBuf, GameError> {
    steam_user_in(def, install, steam_roots)
}

fn steam_user_in(
    def: &GameDef,
    install: &Path,
    roots: impl FnOnce() -> Vec<PathBuf>,
) -> Result<PathBuf, GameError> {
    let id = steam_app_id(def, install)?;
    let suffix = PathBuf::from(format!("compatdata/{id}/pfx/drive_c/users/steamuser"));
    // The game's own library takes precedence over the client library.
    let adjacent = install
        .parent()
        .and_then(Path::parent)
        .map(|dir| dir.join(&suffix));
    if let Some(path) = adjacent.filter(|path| path.is_dir()) {
        return Ok(path);
    }
    let library = install
        .ancestors()
        .nth(3)
        .and_then(|path| path.canonicalize().ok())
        .ok_or(GameError::MissingProtonPrefix)?;
    roots()
        .into_iter()
        .filter(|root| {
            steam_libraries(root)
                .iter()
                .any(|path| path.canonicalize().is_ok_and(|path| path == library))
        })
        .map(|root| root.join("steamapps").join(&suffix))
        .find(|path| path.is_dir())
        .ok_or(GameError::MissingProtonPrefix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GameId, GameStore, find_game, game_external_mods, game_local_data, game_my_games};
    use std::fs;

    #[test]
    fn discovers_each_client_layout_and_deduplicates_symlinks() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path();
        let roots = [
            home.join(".local/share/Steam"),
            home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
            home.join("snap/steam/common/.steam/root"),
            home.join("xdg/Steam"),
        ];
        for root in &roots {
            fs::create_dir_all(root.join("steamapps")).unwrap();
        }
        fs::create_dir(home.join(".steam")).unwrap();
        std::os::unix::fs::symlink(&roots[0], home.join(".steam/steam")).unwrap();
        let found = discover_roots(home, Some(home.join("xdg")));
        assert_eq!(found.len(), roots.len());
        assert!(
            roots
                .iter()
                .all(|path| found.contains(&path.canonicalize().unwrap()))
        );
    }

    #[test]
    fn uses_a_client_prefix_only_if_that_client_lists_the_game_library() {
        let fixture = tempfile::tempdir().unwrap();
        let library = fixture.path().join("external library");
        let declared_root = fixture.path().join("client");
        let other_root = fixture.path().join("other client");
        let install = library.join("steamapps/common/Skyrim Special Edition");
        fs::create_dir_all(&install).unwrap();
        fs::write(
            library.join("steamapps/appmanifest_489830.acf"),
            r#""AppState" { "appid" "489830" "installdir" "Skyrim Special Edition" }"#,
        )
        .unwrap();
        let suffix = "steamapps/compatdata/489830/pfx/drive_c/users/steamuser";
        for root in [&declared_root, &other_root] {
            fs::create_dir_all(root.join(suffix)).unwrap();
        }
        fs::write(
            declared_root.join("steamapps/libraryfolders.vdf"),
            format!(
                r#""libraryfolders" {{ "1" {{ "path" "{}" }} }}"#,
                library.display()
            ),
        )
        .unwrap();
        let def = find_game(&GameId::new("skyrimse")).unwrap();
        let user = steam_user_in(&def, &install, || vec![other_root, declared_root.clone()]);
        assert_eq!(user, Ok(declared_root.join(suffix)));
    }

    #[test]
    fn resolves_paths_for_supported_steam_games() {
        let fixture = tempfile::tempdir().unwrap();
        let steamapps = fixture.path().join("steamapps");
        for (game, id, local, docs) in [
            (
                "skyrimse",
                489830,
                Some("Skyrim Special Edition"),
                Some("Skyrim Special Edition"),
            ),
            ("fallout4", 377160, Some("Fallout4"), Some("Fallout4")),
            ("cyberpunk2077", 1091500, None, None),
            (
                "baldursgate3",
                1086940,
                Some("Larian Studios/Baldur's Gate 3"),
                None,
            ),
            ("monsterhunterwilds", 2246340, None, None),
            ("monsterhunterwilds", 3424520, None, None),
            ("eldenring", 1245620, None, None),
            ("hogwartslegacy", 990080, None, None),
        ] {
            let def = find_game(&GameId::new(game)).unwrap();
            assert!(supports(&def));
            let name = format!("{game}-{id}");
            let install = steamapps.join("common").join(&name);
            fs::create_dir_all(&install).unwrap();
            fs::write(
                steamapps.join(format!("appmanifest_{id}.acf")),
                format!(r#""AppState" {{ "appid" "{id}" "installdir" "{name}" }}"#),
            )
            .unwrap();
            assert_eq!(steam_app_id(&def, &install), Ok(id));
            assert_eq!(
                steam_user_in(&def, &install, Vec::new),
                Err(GameError::MissingProtonPrefix),
            );
            let user = steamapps.join(format!("compatdata/{id}/pfx/drive_c/users/steamuser"));
            fs::create_dir_all(user.join("appdata/Local")).unwrap();
            fs::create_dir_all(user.join("Documents/My Games")).unwrap();
            assert_eq!(
                steam_user_in(&def, &install, || panic!("adjacent prefix must win")),
                Ok(user.clone())
            );
            assert_eq!(
                game_local_data(&def, &install, GameStore::Steam).unwrap(),
                local.map(|name| user.join("appdata/Local").join(name)),
            );
            assert_eq!(
                game_my_games(&def, &install, GameStore::Steam).unwrap(),
                docs.map(|name| user.join("Documents/My Games").join(name)),
            );
            if let Some(local) = local.filter(|_| game == "baldursgate3") {
                assert_eq!(
                    game_external_mods(&def, &install, GameStore::Steam).unwrap(),
                    Some(user.join("appdata/Local").join(local).join("Mods")),
                );
            }
        }
    }
}

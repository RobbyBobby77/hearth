//! Steam install scan: `libraryfolders.vdf` plus `appmanifest_<id>.acf`.

use std::path::{Path, PathBuf};

use hearth_core::GameDef;

use crate::DetectedInstall;
use crate::util::{is_not_found, push_install, push_unique, read_text, warn_skip};
use crate::vdf::{self, acf_install_dir};

/// Libraries under a Steam root. The root itself is always included. Further
/// libraries come from `steamapps/libraryfolders.vdf` and, if present,
/// `config/libraryfolders.vdf` (the file current Vortex reads).
pub(crate) fn steam_libraries(steam_root: &Path) -> Vec<PathBuf> {
    let mut libraries = vec![steam_root.to_path_buf()];
    for relative in ["steamapps/libraryfolders.vdf", "config/libraryfolders.vdf"] {
        let path = steam_root.join(relative);
        if !drive_readable(&path) {
            tracing::debug!(path = %path.display(), "skipping steam library file on an offline drive");
            continue;
        }
        let text = match read_text(&path) {
            Ok(text) => text,
            Err(err) if is_not_found(&err) => continue,
            Err(err) => {
                warn_skip("libraryfolders", &path, &err);
                continue;
            }
        };
        match vdf::parse(&text) {
            Ok(doc) => {
                for raw in vdf::library_paths(&doc) {
                    let library = absolute_library(steam_root, &raw);
                    if drive_readable(&library) {
                        push_unique(&mut libraries, library);
                    } else {
                        tracing::debug!(
                            path = %library.display(),
                            "skipping steam library on an offline drive"
                        );
                    }
                }
            }
            Err(err) => warn_skip("libraryfolders", &path, &err),
        }
    }
    libraries
}

pub(crate) fn scan_steam_root(steam_root: &Path, defs: &[GameDef]) -> Vec<DetectedInstall> {
    let wanted: Vec<(&GameDef, u32)> = defs
        .iter()
        .flat_map(|def| def.store_ids.steam.iter().map(move |id| (def, *id)))
        .collect();
    if wanted.is_empty() {
        return Vec::new();
    }

    let mut found = Vec::new();
    for library in steam_libraries(steam_root) {
        if !drive_readable(&library) {
            continue;
        }
        for (def, app_id) in &wanted {
            let manifest = library
                .join("steamapps")
                .join(format!("appmanifest_{app_id}.acf"));
            match read_install_dir(&manifest) {
                Ok(Some(install_dir)) => {
                    let install = library.join("steamapps").join("common").join(install_dir);
                    push_install(&mut found, &def.id, install, hearth_core::GameStore::Steam);
                }
                Ok(None) => {
                    tracing::warn!(path = %manifest.display(), "appmanifest has no installdir");
                }
                Err(err) if is_not_found(&err) => {}
                Err(err) => warn_skip("appmanifest", &manifest, &err),
            }
        }
    }
    found
}

pub(crate) fn read_install_dir(path: &Path) -> std::io::Result<Option<String>> {
    let text = read_text(path)?;
    let doc = vdf::parse(&text)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err.to_string()))?;
    Ok(acf_install_dir(&doc))
}

fn absolute_library(steam_root: &Path, raw: &str) -> PathBuf {
    let path = PathBuf::from(raw.trim());
    if path.is_absolute() {
        path
    } else {
        steam_root.join(path)
    }
}

/// Whether `path` is a library's `steamapps/common` folder. Older Steam
/// clients created `SteamApps`, which a case-sensitive file system keeps.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn is_steamapps_common(path: &Path) -> bool {
    let mut names = path.components().rev().map(|part| part.as_os_str().to_str());
    matches!(names.next(), Some(Some(name)) if name.eq_ignore_ascii_case("common"))
        && matches!(names.next(), Some(Some(name)) if name.eq_ignore_ascii_case("steamapps"))
}

fn drive_readable(path: &Path) -> bool {
    #[cfg(windows)]
    {
        crate::winutil::drive_readable(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin_games;
    use hearth_core::GameId;

    fn quote_path(path: &Path) -> String {
        let escaped = path
            .display()
            .to_string()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        format!("\"{escaped}\"")
    }

    #[test]
    fn recognises_steamapps_common_in_any_casing() {
        for path in [
            "/srv/Steam/steamapps/common",
            "/mnt/games/SteamLibrary/SteamApps/common",
            "/mnt/games/SteamLibrary/STEAMAPPS/Common",
        ] {
            assert!(is_steamapps_common(Path::new(path)), "{path}");
        }
        for path in ["/mnt/games/common", "/mnt/steamapps", "/mnt/steamapps/common/Game", "common"] {
            assert!(!is_steamapps_common(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn finds_cyberpunk_in_a_secondary_steam_library() {
        let tmp = tempfile::tempdir().unwrap();
        let steam = tmp.path().join("Steam");
        let library = tmp.path().join("Games");
        let install = library.join("steamapps/common/Cyberpunk 2077");
        let def = crate::find_game(&GameId::new("cyberpunk2077")).unwrap();
        std::fs::create_dir_all(steam.join("steamapps")).unwrap();
        std::fs::create_dir_all(install.join("bin/x64")).unwrap();
        std::fs::write(
            steam.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\" {{ \"1\" {{ \"path\" {} }} }}",
                quote_path(&library)
            ),
        )
        .unwrap();
        std::fs::write(
            library.join("steamapps/appmanifest_1091500.acf"),
            "\"AppState\" { \"appid\" \"1091500\" \"installdir\" \"Cyberpunk 2077\" }",
        )
        .unwrap();
        std::fs::write(install.join(&def.executable), []).unwrap();

        let found = scan_steam_root(&steam, std::slice::from_ref(&def));
        let [detected] = found.as_slice() else {
            panic!("expected one install, got {found:?}");
        };
        assert_eq!(detected.store, hearth_core::GameStore::Steam);
        assert_eq!(detected.game, def.id);
        assert_eq!(
            detected.path.canonicalize().unwrap(),
            install.canonicalize().unwrap()
        );
        assert!(crate::verify_install(&def, &detected.path));
    }

    #[test]
    fn finds_two_imported_games_and_checks_required_install_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let steam = tmp.path().join("Steam");
        let library = tmp.path().join("Extra Library");
        let wheel = steam.join("steamapps/common/Breaking Wheel");
        let kerbal = library.join("steamapps/common/Kerbal Space Program");
        for install in [&wheel, &kerbal] {
            std::fs::create_dir_all(install).unwrap();
        }
        std::fs::write(
            steam.join("steamapps/libraryfolders.vdf"),
            format!(r#""libraryfolders" {{ "1" {{ "path" {} }} }}"#, quote_path(&library)),
        )
        .unwrap();
        for (root, id, name, exe) in [
            (&steam, 545890, "Breaking Wheel", "Ellie_Ball_Project.exe"),
            (&library, 220200, "Kerbal Space Program", "KSP_x64.exe"),
        ] {
            std::fs::write(
                root.join(format!("steamapps/appmanifest_{id}.acf")),
                format!(r#""AppState" {{ "appid" "{id}" "installdir" "{name}" }}"#),
            )
            .unwrap();
            std::fs::write(root.join("steamapps/common").join(name).join(exe), []).unwrap();
        }

        let defs = builtin_games();
        let found = scan_steam_root(&steam, &defs);
        assert_eq!(found.len(), 2);
        for (id, path) in [("breakingwheel", wheel), ("kerbalspaceprogram", kerbal)] {
            let def = crate::find_game(&GameId::new(id)).unwrap();
            let install = found.iter().find(|install| install.game == def.id).unwrap();
            assert_eq!(install.store, hearth_core::GameStore::Steam);
            assert_eq!(install.path, path);
            if id == "kerbalspaceprogram" {
                assert!(!crate::verify_install(&def, &install.path));
                std::fs::create_dir_all(path.join("GameData/Squad")).unwrap();
            }
            assert!(crate::verify_install(&def, &install.path));
        }
    }

    #[test]
    fn finds_oblivion_remastered_by_steam_app_id() {
        use hearth_core::oblivion_remastered as obr;

        let steam = tempfile::tempdir().unwrap();
        let root = steam.path();
        let install = root.join("steamapps/common/Oblivion Remastered");
        let exe = install.join(obr::STEAM_SHIPPING);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(exe, []).unwrap();
        std::fs::write(
            root.join("steamapps/appmanifest_2623190.acf"),
            r#""AppState" { "appid" "2623190" "installdir" "Oblivion Remastered" }"#,
        )
        .unwrap();
        let def = crate::find_game(&GameId::new("oblivionremastered")).unwrap();
        let found = scan_steam_root(root, &[def]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].game, GameId::new("oblivionremastered"));
        assert_eq!(found[0].path, install);
    }

    #[test]
    fn scans_two_libraries_and_skips_a_bad_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let steam = tmp.path().join("Steam");
        let library = tmp.path().join("lib two");
        std::fs::create_dir_all(
            steam
                .join("steamapps")
                .join("common")
                .join("Skyrim Special Edition"),
        )
        .unwrap();
        std::fs::create_dir_all(library.join("steamapps").join("common").join("Fallout 4"))
            .unwrap();

        let vdf = format!(
            "\"libraryfolders\"\n{{\n\"0\"\n{{\n\"path\" {}\n}}\n\"1\"\n{{\n\"path\" {}\n}}\n}}\n",
            quote_path(&steam),
            quote_path(&library),
        );
        std::fs::write(steam.join("steamapps").join("libraryfolders.vdf"), vdf).unwrap();
        std::fs::write(
            steam.join("steamapps").join("appmanifest_489830.acf"),
            "\"AppState\"\n{\n\"appid\" \"489830\"\n\"installdir\" \"Skyrim Special Edition\"\n}\n",
        )
        .unwrap();
        // Known app id, but the manifest is garbage. The other library still counts.
        std::fs::write(
            steam.join("steamapps").join("appmanifest_377160.acf"),
            "{{{not vdf",
        )
        .unwrap();
        std::fs::write(
            library.join("steamapps").join("appmanifest_377160.acf"),
            "\"AppState\"\n{\n\"appid\" \"377160\"\n\"installdir\" \"Fallout 4\"\n}\n",
        )
        .unwrap();
        // Parsed, but the folder was never created.
        std::fs::write(
            steam.join("steamapps").join("appmanifest_611670.acf"),
            "\"AppState\"\n{\n\"installdir\" \"Missing Game\"\n}\n",
        )
        .unwrap();

        let found = scan_steam_root(&steam, &builtin_games());
        let skyrim: Vec<_> = found
            .iter()
            .filter(|install| install.game == GameId::new("skyrimse"))
            .collect();
        assert_eq!(
            skyrim.len(),
            1,
            "steam root listed twice must not duplicate"
        );
        assert!(skyrim[0].path.ends_with("Skyrim Special Edition"));
        assert!(found.iter().any(|install| {
            install.game == GameId::new("fallout4") && install.path.ends_with("Fallout 4")
        }));
        assert!(
            !found
                .iter()
                .any(|install| install.game == GameId::new("skyrimvr"))
        );
    }

    #[test]
    fn a_broken_libraryfolders_file_still_scans_the_root() {
        let tmp = tempfile::tempdir().unwrap();
        let steam = tmp.path().join("Steam");
        std::fs::create_dir_all(
            steam
                .join("steamapps")
                .join("common")
                .join("Skyrim Special Edition"),
        )
        .unwrap();
        std::fs::create_dir_all(steam.join("config")).unwrap();
        std::fs::write(steam.join("steamapps").join("libraryfolders.vdf"), "{{{").unwrap();
        std::fs::write(
            steam.join("config").join("libraryfolders.vdf"),
            "\"libraryfolders\" { \"1\" { \"path\" \"Z:\\\\NotARealLibrary\" } }",
        )
        .unwrap();
        std::fs::write(
            steam.join("steamapps").join("appmanifest_489830.acf"),
            "\"AppState\" { \"installdir\" \"Skyrim Special Edition\" }",
        )
        .unwrap();

        let found = scan_steam_root(&steam, &builtin_games());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].game, GameId::new("skyrimse"));
    }
}

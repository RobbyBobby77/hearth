//! Epic Games Launcher `.item` manifests.

use std::path::{Path, PathBuf};

use hearth_core::{GameDef, GameStore};
use serde::Deserialize;

use crate::DetectedInstall;
use crate::util::{is_not_found, localized_install, push_install, read_text, trim_path, warn_skip};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EpicInstall {
    pub app_name: String,
    pub catalog_item_id: String,
    pub namespace: String,
    pub install_location: String,
    pub display_name: String,
    /// The game an add-on belongs to. The same as `app_name` for a game.
    pub main_game: String,
}

#[derive(Debug, Deserialize)]
struct EpicItemFile {
    #[serde(default, rename = "InstallLocation", alias = "installLocation")]
    install_location: String,
    #[serde(default, rename = "AppName", alias = "appName")]
    app_name: String,
    #[serde(default, rename = "CatalogItemId", alias = "catalogItemId")]
    catalog_item_id: String,
    #[serde(default, rename = "CatalogNamespace", alias = "catalogNamespace")]
    namespace: String,
    #[serde(default, rename = "DisplayName", alias = "displayName")]
    display_name: String,
    #[serde(default, rename = "MainGameAppName", alias = "mainGameAppName")]
    main_game: String,
}

pub(crate) fn parse_item(text: &str) -> Result<EpicInstall, serde_json::Error> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let item: EpicItemFile = serde_json::from_str(text)?;
    Ok(EpicInstall {
        app_name: item.app_name,
        catalog_item_id: item.catalog_item_id,
        namespace: item.namespace,
        install_location: item.install_location,
        display_name: item.display_name,
        main_game: item.main_game,
    })
}

pub(crate) fn scan_manifests_dir(dir: &Path, defs: &[GameDef]) -> Vec<DetectedInstall> {
    let mut found = Vec::new();
    for (path, item) in read_manifests(dir) {
        let Some(def) = defs.iter().find(|def| matches_epic(def, &item)) else {
            continue;
        };
        let Some(install) = trim_path(&item.install_location) else {
            tracing::warn!(path = %path.display(), "epic manifest has no InstallLocation");
            continue;
        };
        let install = localized_install(def, &install).unwrap_or(install);
        push_install(&mut found, &def.id, install, GameStore::Epic);
    }
    found
}

/// Every manifest in the launcher's folder that can be read.
pub(crate) fn read_manifests(dir: &Path) -> Vec<(PathBuf, EpicInstall)> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if is_not_found(&err) => return Vec::new(),
        Err(err) => {
            warn_skip("epic manifests", dir, &err);
            return Vec::new();
        }
    };

    let mut found = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                warn_skip("epic manifests", dir, &err);
                continue;
            }
        };
        let path = entry.path();
        if !is_item_file(&path) {
            continue;
        }
        let text = match read_text(&path) {
            Ok(text) => text,
            Err(err) => {
                warn_skip("epic manifest", &path, &err);
                continue;
            }
        };
        match parse_item(&text) {
            Ok(item) => found.push((path, item)),
            Err(err) => warn_skip("epic manifest", &path, &err),
        }
    }
    found
}

fn matches_epic(def: &GameDef, item: &EpicInstall) -> bool {
    def.store_ids.epic.iter().any(|id| {
        (!item.app_name.is_empty() && id.eq_ignore_ascii_case(&item.app_name))
            || (!item.catalog_item_id.is_empty() && id.eq_ignore_ascii_case(&item.catalog_item_id))
            || (def.family == hearth_core::GameFamily::Sims4
                && id.eq_ignore_ascii_case(&item.namespace))
    })
}

fn is_item_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("item"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin_games;
    use hearth_core::GameId;

    /// Shape of a real launcher manifest. Backslashes are JSON escapes.
    const SKYRIM_ITEM: &str = r#"{
  "FormatVersion": 0,
  "bIsIncompleteInstall": false,
  "LaunchCommand": "",
  "LaunchExecutable": "SkyrimSE.exe",
  "ManifestLocation": "C:\\ProgramData\\Epic\\EpicGamesLauncher\\Data\\Manifests\\skyrim.item",
  "AppName": "ac82db5035584c7f8a2c548d98c86b2c",
  "CatalogNamespace": "728d76daa5c4466fbae1d1b0e3c3a6d3",
  "CatalogItemId": "4b7b36d18c4a4d5b9a0e0a0e0a0e0a0e",
  "DisplayName": "The Elder Scrolls V: Skyrim Special Edition",
  "InstallLocation": "D:\\Epic Games\\Skyrim Special Edition"
}"#;

    #[test]
    fn parses_a_realistic_item() {
        let item = parse_item(SKYRIM_ITEM).unwrap();
        assert_eq!(item.app_name, "ac82db5035584c7f8a2c548d98c86b2c");
        assert_eq!(
            item.install_location,
            r"D:\Epic Games\Skyrim Special Edition"
        );
    }

    #[test]
    fn scan_matches_app_name_or_catalog_id_and_skips_junk() {
        let tmp = tempfile::tempdir().unwrap();
        let manifests = tmp.path().join("Manifests");
        let skyrim = tmp.path().join("Skyrim");
        let fallout = tmp.path().join("Fallout");
        std::fs::create_dir_all(&manifests).unwrap();
        std::fs::create_dir_all(&skyrim).unwrap();
        std::fs::create_dir_all(&fallout).unwrap();

        let skyrim_json = serde_json::json!({
            "DisplayName": "Skyrim Special Edition",
            "AppName": "ac82db5035584c7f8a2c548d98c86b2c",
            "CatalogItemId": "catalog-skyrim",
            "CatalogNamespace": "ns",
            "InstallLocation": skyrim,
            "LaunchExecutable": "SkyrimSE.exe",
        });
        std::fs::write(
            manifests.join("skyrim.item"),
            serde_json::to_vec(&skyrim_json).unwrap(),
        )
        .unwrap();
        let fallout_json = serde_json::json!({
            "AppName": "not-the-vortex-id",
            "CatalogItemId": "61d52ce4d09d41e48800c22784d13ae8",
            "InstallLocation": fallout,
        });
        std::fs::write(
            manifests.join("FO4.ITEM"),
            serde_json::to_vec(&fallout_json).unwrap(),
        )
        .unwrap();
        std::fs::write(manifests.join("broken.item"), b"{ not json").unwrap();
        std::fs::write(manifests.join("notes.txt"), b"ignore me").unwrap();
        std::fs::write(
            manifests.join("missing.item"),
            serde_json::json!({
                "AppName": "5daeb974a22a435988892319b3a4f476",
                "InstallLocation": tmp.path().join("does-not-exist"),
            })
            .to_string(),
        )
        .unwrap();

        let found = scan_manifests_dir(&manifests, &builtin_games());
        assert_eq!(found.len(), 2);
        assert!(found.iter().any(|install| {
            install.game == GameId::new("skyrimse")
                && install.store == GameStore::Epic
                && install.path == skyrim
        }));
        assert!(
            found.iter().any(|install| {
                install.game == GameId::new("fallout4") && install.path == fallout
            })
        );
    }
}
#[test]
fn finds_fallout_3_goty_inside_the_epic_locale_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let install = tmp.path().join("Fallout3");
    let german = install.join("Fallout 3 GOTY German");
    std::fs::create_dir_all(&german).unwrap();
    std::fs::write(german.join("Fallout3ng.exe"), []).unwrap();
    std::fs::write(
        tmp.path().join("Fallout3.item"),
        serde_json::json!({
            "CatalogItemId": "adeae8bbfc94427db57c7dfecce3f1d4",
            "InstallLocation": install,
        })
        .to_string(),
    )
    .unwrap();
    let found = scan_manifests_dir(tmp.path(), &crate::builtin_games());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, german);
}
#[test]
fn finds_sims_4_using_the_store_namespace() {
    let tmp = tempfile::tempdir().unwrap();
    let install = tmp.path().join("The Sims 4");
    std::fs::create_dir_all(install.join("Game/Bin")).unwrap();
    std::fs::write(install.join("Game/Bin/TS4_x64.exe"), []).unwrap();
    std::fs::write(
        tmp.path().join("Sims.item"),
        serde_json::json!({
            "CatalogNamespace": "2a14cf8a83b149919a2399504e5686a6",
            "AppName": "App",
            "InstallLocation": install,
        })
        .to_string(),
    )
    .unwrap();
    let found = scan_manifests_dir(tmp.path(), &crate::builtin_games());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path, install);
    assert_eq!(found[0].game.as_str(), "thesims4");
}

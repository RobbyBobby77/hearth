//! Every game the stores say is installed, whether Hearth knows it or not.
//! Used only when the player asks Ask Hearth about a game by name.

use crate::util::{identity_key, normalized};
use crate::vdf;
use hearth_core::{GameStore, StoreIds};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledTitle {
    pub name: String,
    pub path: PathBuf,
    pub store: GameStore,
    pub store_ids: StoreIds,
}

/// Installed games from Steam, GOG, Epic Games and Xbox. Never fails: a store
/// that can't be read is skipped.
pub fn installed_titles() -> Vec<InstalledTitle> {
    let mut found = Vec::new();
    for root in steam_roots() {
        found.extend(steam_titles(&root));
    }
    #[cfg(windows)]
    if !discovery_off() {
        let _quiet = crate::winutil::quiet_io();
        found.extend(crate::registry::gog_entries().into_iter().filter(|entry| !entry.add_on).filter_map(|entry| {
            let name = entry.name.or_else(|| folder_name(&entry.path))?;
            title(name, entry.path, GameStore::Gog, StoreIds { gog: vec![entry.id], ..Default::default() })
        }));
        for dir in crate::registry::epic_manifest_dirs() {
            found.extend(epic_titles(&dir));
        }
        found.extend(crate::xbox::installed_titles().into_iter().filter_map(|(name, path, identity)| {
            title(name, path, GameStore::Xbox, StoreIds { xbox: identity.into_iter().collect(), ..Default::default() })
        }));
    }
    let mut seen = HashSet::new();
    found.retain(|title| seen.insert(identity_key(&title.path)));
    found
}

/// The titles that fit what the player typed, best first.
pub fn find_titles<'a>(titles: &'a [InstalledTitle], query: &str) -> Vec<&'a InstalledTitle> {
    let wanted = normalized(query);
    let words: Vec<String> = query.split_whitespace().map(normalized).filter(|word| !word.is_empty()).collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let rank = |name: &str| {
        let name = normalized(name);
        if name == wanted {
            Some(0)
        } else if name.starts_with(&wanted) {
            Some(1)
        } else if name.contains(&wanted) || (name.len() >= 4 && wanted.contains(&name)) {
            Some(2)
        } else {
            words.iter().all(|word| name.contains(word.as_str())).then_some(3)
        }
    };
    let mut found: Vec<_> = titles
        .iter()
        .filter_map(|title| {
            // A store can list a game under its translated name.
            let folder = folder_name(&title.path).unwrap_or_default();
            let best = [rank(&title.name), rank(&folder)].into_iter().flatten().min()?;
            Some((best, title))
        })
        .collect();
    found.sort_by_key(|(rank, title)| (*rank, title.name.len()));
    found.into_iter().map(|(_, title)| title).collect()
}

/// The installed game a folder belongs to, for when someone picks a folder
/// inside the game, such as the one its program is in.
pub fn containing_title<'a>(titles: &'a [InstalledTitle], folder: &Path) -> Option<&'a InstalledTitle> {
    let folder = folder.canonicalize().ok()?;
    titles.iter().find(|title| title.path.canonicalize().is_ok_and(|path| folder.starts_with(path)))
}

fn discovery_off() -> bool {
    cfg!(debug_assertions) && std::env::var_os("HEARTH_SKIP_INSTALL_DISCOVERY").is_some()
}

fn steam_roots() -> Vec<PathBuf> {
    // The end-to-end tests bring their own Steam folder, on every system.
    #[cfg(debug_assertions)]
    if let Some(fixture) = std::env::var_os("HEARTH_E2E_FIXTURE") {
        return vec![PathBuf::from(fixture).join("Steam")];
    }
    if discovery_off() {
        return Vec::new();
    }
    #[cfg(windows)]
    return crate::registry::steam_install_dir().into_iter().collect();
    #[cfg(target_os = "linux")]
    return crate::linux_steam::steam_roots();
    #[cfg(not(any(windows, target_os = "linux")))]
    Vec::new()
}

fn steam_titles(root: &Path) -> Vec<InstalledTitle> {
    let mut found = Vec::new();
    for library in crate::steam::steam_libraries(root) {
        let steamapps = crate::game_path(&library, "steamapps");
        let manifests = std::fs::read_dir(&steamapps).into_iter().flatten().filter_map(Result::ok).filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| name.starts_with("appmanifest_") && name.ends_with(".acf"))
        });
        for manifest in manifests {
            let Some(doc) = crate::util::read_text(&manifest.path()).ok().and_then(|text| vdf::parse(&text).ok()) else { continue };
            let (Some((name, id)), Some(folder)) = (vdf::acf_title(&doc), vdf::acf_install_dir(&doc)) else { continue };
            if is_steam_tool(id, &name) {
                continue;
            }
            found.extend(title(name, steamapps.join("common").join(folder), GameStore::Steam, StoreIds { steam: vec![id], ..Default::default() }));
        }
    }
    found
}

/// Runtimes Steam installs next to the games.
fn is_steam_tool(id: u32, name: &str) -> bool {
    id == 228980 || name.starts_with("Proton ") || name.starts_with("Steam Linux Runtime") || name.starts_with("Steamworks Common")
}

#[cfg(any(windows, test))]
fn epic_titles(dir: &Path) -> Vec<InstalledTitle> {
    crate::epic::read_manifests(dir)
        .into_iter()
        .filter(|(_, item)| item.main_game.is_empty() || item.main_game.eq_ignore_ascii_case(&item.app_name))
        .filter_map(|(_, item)| {
            let path = crate::util::trim_path(&item.install_location)?;
            let name = Some(item.display_name).filter(|name| !name.trim().is_empty()).or_else(|| folder_name(&path))?;
            let ids = [item.app_name, item.catalog_item_id].into_iter().filter(|id| !id.is_empty()).collect();
            title(name, path, GameStore::Epic, StoreIds { epic: ids, ..Default::default() })
        })
        .collect()
}

fn title(name: String, path: PathBuf, store: GameStore, store_ids: StoreIds) -> Option<InstalledTitle> {
    path.is_dir().then(|| InstalledTitle { name: name.trim().to_owned(), path, store, store_ids })
}

fn folder_name(path: &Path) -> Option<String> {
    path.file_name().map(|name| name.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn steam_game(root: &Path, id: u32, name: &str, folder: &str) -> PathBuf {
        let install = root.join("steamapps/common").join(folder);
        fs::create_dir_all(&install).unwrap();
        fs::write(
            root.join(format!("steamapps/appmanifest_{id}.acf")),
            format!(r#""AppState" {{ "appid" "{id}" "name" "{name}" "installdir" "{folder}" }}"#),
        )
        .unwrap();
        install
    }

    #[test]
    fn lists_steam_games_hearth_does_not_know_and_skips_runtimes() {
        let temp = tempfile::tempdir().unwrap();
        let install = steam_game(temp.path(), 999001, "Example Quest", "ExampleQuest");
        steam_game(temp.path(), 228980, "Steamworks Common Redistributables", "Steamworks Shared");
        steam_game(temp.path(), 999002, "Proton 11.0", "Proton 11.0");
        steam_game(temp.path(), 999003, "Uninstalled", "Uninstalled");
        fs::remove_dir(temp.path().join("steamapps/common/Uninstalled")).unwrap();
        fs::write(temp.path().join("steamapps/appmanifest_999004.acf"), "{{{").unwrap();
        let titles = steam_titles(temp.path());
        assert_eq!(titles.len(), 1, "{titles:?}");
        assert_eq!((titles[0].name.as_str(), &titles[0].path, &titles[0].store_ids.steam), ("Example Quest", &install, &vec![999001]));
    }

    #[test]
    fn lists_epic_games_without_their_add_ons() {
        let temp = tempfile::tempdir().unwrap();
        let install = temp.path().join("Example Quest");
        fs::create_dir(&install).unwrap();
        for (file, app, main) in [("game.item", "quest", "quest"), ("addon.item", "hats", "quest")] {
            let item = serde_json::json!({
                "DisplayName": "Example Quest", "AppName": app, "MainGameAppName": main, "InstallLocation": install,
            });
            fs::write(temp.path().join(file), item.to_string()).unwrap();
        }
        let titles = epic_titles(temp.path());
        assert_eq!(titles.len(), 1);
        assert_eq!((titles[0].store, &titles[0].store_ids.epic), (GameStore::Epic, &vec!["quest".to_owned()]));
    }

    #[test]
    fn xbox_games_are_named_after_their_folder() {
        let temp = tempfile::tempdir().unwrap();
        let content = temp.path().join("Example Quest/Content");
        fs::create_dir_all(&content).unwrap();
        fs::create_dir(temp.path().join("GameSave")).unwrap();
        fs::write(content.join("appxmanifest.xml"), r#"<Package><Identity Name="Example.Quest" /></Package>"#).unwrap();
        assert_eq!(crate::xbox::titles_in(temp.path()), [("Example Quest".to_owned(), content, Some("Example.Quest".to_owned()))]);
    }

    fn named(names: &[(&str, &str)]) -> Vec<InstalledTitle> {
        names
            .iter()
            .map(|(name, folder)| InstalledTitle {
                name: (*name).into(),
                path: Path::new("library").join(folder),
                store: GameStore::Steam,
                store_ids: StoreIds::default(),
            })
            .collect()
    }

    #[test]
    fn finds_a_game_by_the_name_a_person_would_type() {
        let titles = named(&[
            ("Example Quest™ II: Lanterns", "ExampleQuest2"),
            ("Example Quest", "Example Quest"),
            ("エグザンプル", "Lantern Keeper"),
            ("Hex", "Hex"),
        ]);
        let names = |query: &str| find_titles(&titles, query).iter().map(|title| title.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names("example quest"), ["Example Quest", "Example Quest™ II: Lanterns"]);
        assert_eq!(names("Example Quest II"), ["Example Quest™ II: Lanterns", "Example Quest"]);
        assert_eq!(names("quest lanterns"), ["Example Quest™ II: Lanterns"]);
        assert_eq!(names("lantern keeper"), ["エグザンプル"]);
        assert!(names("something else").is_empty());
        assert!(names(" ™ ").is_empty());
    }

    #[test]
    fn a_folder_inside_a_game_leads_back_to_it() {
        let temp = tempfile::tempdir().unwrap();
        let install = steam_game(temp.path(), 999001, "Example Quest", "ExampleQuest");
        let deep = install.join("Bin/Win64");
        fs::create_dir_all(&deep).unwrap();
        let titles = steam_titles(temp.path());
        assert_eq!(containing_title(&titles, &deep).unwrap().path, install);
        assert_eq!(containing_title(&titles, temp.path()), None);
    }
}

//! Health checks for Hogwarts Legacy.
//!
//! Asset paks in `Phoenix/Content/Paks/~mods` do not need UE4SS. Blueprint
//! mods in `LogicMods` and lua scripts under `Win64/Mods` do. The injector is
//! `Phoenix/Binaries/Win64/dwmapi.dll` from RE-UE4SS (Nexus hogwartslegacy
//! mods/942, Narknon). Hearth does not download it.
//!
//! File conflicts compare paths inside each `~mods` folder. The later folder
//! wins because Unreal loads those folders in name order and Vortex's prefix
//! makes the last mod sort last. Hearth does not open the pak.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use crate::{ArchiveOverride, Fix, Issue, ModCheck, Severity};

const UE4SS_MOD: u64 = 942;

/// Game folders that hold LogicMods paks and UE4SS lua mods. The setup check
/// walks only these, not the whole install.
const SCAN_DIRS: &[&str] = &["Phoenix/Binaries/Win64", "Phoenix/Content/Paks"];

const DLLS: &[&str] = &[
    "Phoenix/Binaries/Win64/dwmapi.dll",
    "Phoenix/Binaries/Win64/UE4SS.dll",
    "Phoenix/Binaries/Win64/ue4ss/UE4SS.dll",
];

pub fn pak_override_issues(pairs: &[ArchiveOverride]) -> Vec<Issue> {
    pairs
        .iter()
        .filter(|pair| pair.files > 0 && pair.winner != pair.loser)
        .map(|pair| {
            let files = if pair.files == 1 {
                "1 file".to_string()
            } else {
                format!("{} files", pair.files)
            };
            Issue::new(
                "mod-file-override",
                Severity::Warning,
                &format!("{} overrides {files} from {}", pair.winner, pair.loser),
                format!(
                    "Both mods include the same path. Unreal loads Phoenix/Content/Paks/~mods in folder order, and the last folder wins. The copies in {} do nothing. Drag {} below {} on the Load order page to use its files instead.",
                    pair.loser, pair.loser, pair.winner
                ),
            )
        })
        .collect()
}

/// Later entries win a shared relative path. `ordered` is low priority first.
pub fn file_override_pairs(ordered: &[(&str, &BTreeSet<String>)]) -> Vec<ArchiveOverride> {
    let mut owner: HashMap<&str, &str> = HashMap::new();
    let mut counts: HashMap<(&str, &str), u64> = HashMap::new();
    for &(id, files) in ordered {
        for path in files {
            if let Some(prev) = owner.get(path.as_str())
                && *prev != id
            {
                *counts.entry((id, *prev)).or_default() += 1;
            }
            owner.insert(path.as_str(), id);
        }
    }
    let mut pairs: Vec<_> = counts
        .into_iter()
        .map(|((winner, loser), files)| ArchiveOverride {
            winner: winner.to_string(),
            loser: loser.to_string(),
            files,
        })
        .collect();
    pairs.sort_by(|left, right| left.winner.cmp(&right.winner).then(left.loser.cmp(&right.loser)));
    pairs
}

pub(super) fn check_mod(input: &ModCheck<'_>, issues: &mut Vec<Issue>) {
    let files = rel_files(input.staging_dir);
    if files.is_empty() || !needs_ue4ss(&files) || has_ue4ss(input) {
        return;
    }
    issues.push(missing_ue4ss(&format!("{} needs UE4SS", input.mod_name)).shared(
        "Blueprint and Lua mods need UE4SS",
        MISSING_UE4SS_DETAIL,
    ));
}

pub(super) fn setup_issues(game_root: &Path) -> Vec<Issue> {
    let files = game_files(game_root);
    if needs_ue4ss(&files) && !dll_present(game_root) {
        vec![missing_ue4ss("Blueprint and Lua mods need UE4SS")]
    } else {
        Vec::new()
    }
}

const MISSING_UE4SS_DETAIL: &str = "LogicMods paks and Win64/Mods lua scripts load through RE-UE4SS. Install it into the Hogwarts Legacy folder so Phoenix/Binaries/Win64/dwmapi.dll is present. Asset paks in ~mods do not need it. Firefellow does not download UE4SS.";

fn missing_ue4ss(title: &str) -> Issue {
    Issue::new(
        "missing-ue4ss",
        Severity::Warning,
        title,
        MISSING_UE4SS_DETAIL,
    ).with_fix(Fix::OpenNexusMod {
        domain: "hogwartslegacy".into(),
        mod_id: UE4SS_MOD,
        name: "RE-UE4SS for Hogwarts Legacy".into(),
    })
}

fn needs_ue4ss(files: &[String]) -> bool {
    files.iter().any(|rel| is_lua_script(rel) || is_logic_pak(rel))
}

fn has_ue4ss(input: &ModCheck<'_>) -> bool {
    dll_present(input.game_root)
        || std::iter::once(input.staging_dir)
            .chain(input.other_enabled_staging.iter().copied())
            .any(dll_present)
}

fn dll_present(root: &Path) -> bool {
    DLLS.iter().any(|rel| hearth_core::paths::game_path(root, rel).is_file())
}

fn is_lua_script(rel: &str) -> bool {
    let lower = rel.replace('\\', "/").to_ascii_lowercase();
    lower.ends_with("/scripts/main.lua")
        && (lower.contains("/mods/") || lower.contains("/ue4ss/"))
}

fn is_logic_pak(rel: &str) -> bool {
    let lower = rel.replace('\\', "/").to_ascii_lowercase();
    lower.contains("/paks/logicmods/")
        && (lower.ends_with(".pak") || lower.ends_with(".ucas") || lower.ends_with(".utoc"))
}

fn rel_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    walk(root, root, 0, &mut out);
    out
}

/// Files under [`SCAN_DIRS`], relative to the game root like [`rel_files`].
/// Each folder starts at its own depth so the depth limit matches a full walk.
fn game_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for rel in SCAN_DIRS {
        let dir = hearth_core::paths::game_path(root, rel);
        if std::fs::symlink_metadata(&dir).is_ok_and(|info| info.is_dir()) {
            walk(root, &dir, rel.split('/').count(), &mut out);
        }
    }
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > 10 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            walk(root, &entry.path(), depth + 1, out);
        } else if kind.is_file()
            && let Ok(rel) = entry.path().strip_prefix(root)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModCheck, check_mod, check_setup};
    use hearth_core::{DeployTarget, GameDef, GameFamily, GameId, GameStore, StoreIds};

    fn game() -> GameDef {
        GameDef {
            id: GameId::new("hogwartslegacy"),
            name: "Hogwarts Legacy".into(),
            nexus_domain: "hogwartslegacy".into(),
            family: GameFamily::HogwartsLegacy,
            support: hearth_core::GameSupport::Full,
            store_ids: StoreIds { steam: vec![990_080], ..StoreIds::default() },
            executable: "HogwartsLegacy.exe".into(),
            required_files: vec![],
            install_rules: Default::default(),
            mod_dir: String::new(),
            script_extender: None,
            local_app_data_dir: None,
            my_games_dir: None,
        }
    }

    fn touch(dir: &Path, rel: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, rel).unwrap();
    }

    fn check<'a>(def: &'a GameDef, root: &'a Path, staging: &'a Path, others: &'a [&'a Path]) -> Vec<Issue> {
        check_mod(&ModCheck {
            game: def,
            store: GameStore::Steam,
            my_games: None,
            external_mods: None,
            game_root: root,
            mod_id: 7,
            mod_name: "Spells",
            staging_dir: staging,
            target: DeployTarget::GameRoot,
            archive_md5: None,
            expected_md5: None,
            available_plugins: &[],
            other_enabled_staging: others,
        })
    }

    #[test]
    fn lua_warns_until_ue4ss_is_present() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        let staging = temp.path().join("mod");
        touch(&staging, "Phoenix/Binaries/Win64/Mods/Spells/Scripts/main.lua");
        let issues = check(&def, temp.path(), &staging, &[]);
        assert!(issues.iter().any(|issue| issue.code == "missing-ue4ss" && issue.title.contains("Spells")));
        let provider = temp.path().join("other");
        touch(&provider, "Phoenix/Binaries/Win64/dwmapi.dll");
        let others = [provider.as_path()];
        let issues = check(&def, temp.path(), &staging, &others);
        assert!(!issues.iter().any(|issue| issue.code == "missing-ue4ss"));
    }

    #[test]
    fn asset_paks_do_not_need_ue4ss() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        let staging = temp.path().join("mod");
        touch(&staging, "Phoenix/Content/Paks/~mods/lanterns/outfit_P.pak");
        let issues = check(&def, temp.path(), &staging, &[]);
        assert!(!issues.iter().any(|issue| issue.code == "missing-ue4ss"));
    }

    #[test]
    fn the_later_folder_wins_the_shared_file() {
        let lanterns = BTreeSet::from(["outfit_p.pak".into(), "lanterns_p.pak".into()]);
        let robes = BTreeSet::from(["outfit_p.pak".into()]);
        let ordered = [("Lanterns", &lanterns), ("Robes", &robes)];
        let pairs = file_override_pairs(&ordered);
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].winner, "Robes");
        assert_eq!(pairs[0].loser, "Lanterns");
        assert_eq!(pairs[0].files, 1);
        let issues = pak_override_issues(&pairs);
        assert_eq!(issues[0].title, "Robes overrides 1 file from Lanterns");
        assert!(issues[0].detail.contains("last folder wins"));
    }

    #[test]
    fn setup_warns_when_logicmods_have_no_injector() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("game");
        touch(&root, "Phoenix/Content/Paks/LogicMods/spell.pak");
        touch(&root, "HogwartsLegacy.exe");
        let def = game();
        let issues = check_setup(&crate::SetupCheck {
            game: &def,
            game_root: &root,
            mod_dir: &root,
            plugins: &[],
        });
        assert!(issues.iter().any(|issue| issue.code == "missing-ue4ss"));
        touch(&root, "Phoenix/Binaries/Win64/dwmapi.dll");
        let issues = check_setup(&crate::SetupCheck {
            game: &def,
            game_root: &root,
            mod_dir: &root,
            plugins: &[],
        });
        assert!(!issues.iter().any(|issue| issue.code == "missing-ue4ss"));
    }

    #[test]
    fn setup_reads_only_the_ue4ss_folders() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("game");
        touch(&root, "HogwartsLegacy.exe");
        // A copy outside the game's own folders is not loaded and is not walked.
        touch(&root, "Backup/Phoenix/Content/Paks/LogicMods/spell.pak");
        touch(&root, "Backup/Phoenix/Binaries/Win64/Mods/Spells/Scripts/main.lua");
        assert!(setup_issues(&root).is_empty());
        touch(&root, "Phoenix/Binaries/Win64/Mods/Spells/Scripts/main.lua");
        assert_eq!(
            game_files(&root),
            ["Phoenix/Binaries/Win64/Mods/Spells/Scripts/main.lua"]
        );
        assert!(setup_issues(&root).iter().any(|issue| issue.code == "missing-ue4ss"));
    }
}

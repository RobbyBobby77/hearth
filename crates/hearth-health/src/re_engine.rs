//! Health checks for Monster Hunter Wilds (RE Engine).
//!
//! Loose `natives/` files, `reframework/autorun` scripts, `reframework/plugins`,
//! and `pak_mods/*.pak` load through REFramework (`dinput8.dll` in the game
//! folder). The Nexus page is monsterhunterwilds/mods/93, the same id Vortex
//! uses as `REF_PAGE_NO`:
//! <https://www.nexusmods.com/monsterhunterwilds/mods/93>
//! <https://github.com/ChemGuy1611/ChemBoy1-Vortex-Games/blob/main/game-monsterhunterwilds/index.js>
//!
//! `pak_mods/` comes from REFramework PR 1548. Issue 1782 (open, 2026-06-25)
//! says some builds list those paks and do not apply them; the engine loads
//! `re_chunk_000.pak.sub_000.pak.patch_<digits>.pak` from the game root.
//! Hearth does not renumber paks and does not delete Capcom's chunk files.
//! Official patches use that same name, so a patch-shaped file is warned
//! about only when a mod shipped it.
//!
//! Loose File Loader has shown a black screen (REFramework issues 1545 and
//! 1272). A later nightly addressed it. Hearth does not read
//! `re2_fw_config.txt`, so it does not claim the loader is on or off.
//! Pak contents are RE Engine packs, not zips, and are not opened.

use std::path::Path;

use hearth_core::paths::game_path;
use walkdir::WalkDir;

use crate::{Fix, Issue, ModCheck, Severity};

const REFRAMEWORK_MOD: u64 = 93;

pub(super) fn check_mod(input: &ModCheck<'_>, issues: &mut Vec<Issue>) {
    let files = rel_files(input.staging_dir);
    let natives = files.iter().any(|rel| under(rel, "natives"));
    let scripts = files.iter().any(|rel| under(rel, "reframework/autorun") || under(rel, "reframework/plugins"));
    let pak_mods = files.iter().any(|rel| is_pak_mods(rel));
    let patch = files.iter().any(|rel| is_patch_pak(file_name(rel)));
    if (natives || scripts || pak_mods || patch) && !has_loader(input) {
        issues.push(framework(
            input,
            "missing-reframework",
            &format!("{} needs REFramework", input.mod_name),
            "Loose files, scripts, and pak mods load through REFramework. Install it and leave dinput8.dll in the game folder. Firefellow does not download it.",
        ).shared(
            "Installed mods need REFramework",
            "Loose files, scripts, and pak mods load through REFramework. Install it and leave dinput8.dll in the game folder. Firefellow does not download it.",
        ));
    }
    if natives {
        issues.push(Issue::new(
            "loose-file-loader",
            Severity::Info,
            "Loose files use the Loose File Loader",
            "These files are deployed under natives/ for REFramework's Loose File Loader. Some builds show a black screen with that loader. If the game is black, update REFramework or use a pak version of the mod. Firefellow does not change loader settings.",
        ));
    }
    if pak_mods {
        issues.push(Issue::new(
            "pak-mods-hook",
            Severity::Info,
            "Pak mods load from pak_mods",
            "This pak is deployed to pak_mods/ so it does not replace Capcom's re_chunk files. REFramework can list paks there, and some builds list them without applying them. The form the game loads is re_chunk_000.pak.sub_000.pak.patch_NNN.pak next to the official chunks. Firefellow does not rename paks.",
        ));
    }
    if patch {
        issues.push(Issue::new(
            "patch-pak-number",
            Severity::Warning,
            "Patch pak number has to match the game",
            "This file is named like a game patch. It loads only when the number matches the current title update, and the same number replaces Capcom's file. Firefellow leaves the number as the mod shipped it and does not delete other re_chunk paks.",
        ));
    }
}

pub(super) fn setup_issues(game_root: &Path) -> Vec<Issue> {
    let needs = any_file(&game_path(game_root, "natives"))
        || any_file(&game_path(game_root, "reframework/autorun"))
        || any_file(&game_path(game_root, "reframework/plugins"))
        || pak_mods_present(&game_path(game_root, "pak_mods"));
    if !needs || game_path(game_root, "dinput8.dll").is_file() {
        return Vec::new();
    }
    vec![Issue::new(
        "missing-reframework",
        Severity::Warning,
        "Installed mods need REFramework",
        "The game folder has natives, REFramework scripts, or pak mods, and no dinput8.dll. Those files load through REFramework. Install it into the game folder. Firefellow does not download it.",
    )
    .with_fix(Fix::OpenNexusMod {
        domain: "monsterhunterwilds".into(),
        mod_id: REFRAMEWORK_MOD,
        name: "REFramework".into(),
    })]
}

fn framework(input: &ModCheck<'_>, code: &str, title: &str, detail: &str) -> Issue {
    Issue::new(code, Severity::Warning, title, detail).with_fix(Fix::OpenNexusMod {
        domain: input.game.nexus_domain.clone(),
        mod_id: REFRAMEWORK_MOD,
        name: "REFramework".into(),
    })
}

fn has_loader(input: &ModCheck<'_>) -> bool {
    game_path(input.game_root, "dinput8.dll").is_file()
        || std::iter::once(input.staging_dir)
            .chain(input.other_enabled_staging.iter().copied())
            .any(|root| game_path(root, "dinput8.dll").is_file())
}

fn rel_files(root: &Path) -> Vec<String> {
    WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            if !entry.file_type().is_file() {
                return None;
            }
            let rel = entry.path().strip_prefix(root).ok()?;
            Some(rel.to_string_lossy().replace('\\', "/"))
        })
        .collect()
}

fn any_file(dir: &Path) -> bool {
    dir.is_dir()
        && WalkDir::new(dir).min_depth(1).into_iter().any(|entry| {
            entry.ok().is_some_and(|entry| entry.file_type().is_file())
        })
}

fn pak_mods_present(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.path().extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pak"))
    })
}

fn under(rel: &str, prefix: &str) -> bool {
    rel.len() > prefix.len()
        && rel.as_bytes().get(prefix.len()) == Some(&b'/')
        && rel.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn is_pak_mods(rel: &str) -> bool {
    under(rel, "pak_mods") && file_name(rel).to_ascii_lowercase().ends_with(".pak")
}

fn is_patch_pak(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("re_chunk_000.pak.sub_000.pak.patch_") else {
        return false;
    };
    let Some(number) = rest.strip_suffix(".pak") else {
        return false;
    };
    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) && !name.contains('/') && !name.contains('\\')
}

fn file_name(rel: &str) -> &str {
    rel.rsplit(['/', '\\']).next().unwrap_or(rel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModCheck, SetupCheck, check_mod, check_setup};
    use hearth_core::{DeployTarget, GameDef, GameFamily, GameId, GameStore, StoreIds};
    use std::path::Path;

    fn game() -> GameDef {
        GameDef {
            id: GameId::new("monsterhunterwilds"),
            name: "Monster Hunter Wilds".into(),
            nexus_domain: "monsterhunterwilds".into(),
            family: GameFamily::ReEngine,
            support: hearth_core::GameSupport::Full,
            store_ids: StoreIds {
                steam: vec![2_246_340, 3_424_520],
                ..StoreIds::default()
            },
            executable: "MonsterHunterWilds.exe".into(),
            required_files: vec![],
            install_rules: Default::default(),
            mod_dir: String::new(),
            script_extender: None,
            local_app_data_dir: None,
            my_games_dir: None,
        }
    }

    fn touch(dir: &Path, rel: &str, bytes: &[u8]) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn check<'a>(def: &'a GameDef, root: &'a Path, staging: &'a Path, others: &'a [&'a Path]) -> Vec<Issue> {
        check_mod(&ModCheck {
            game: def,
            store: GameStore::Steam,
            my_games: None,
            external_mods: None,
            game_root: root,
            mod_id: 7,
            mod_name: "Armor",
            staging_dir: staging,
            target: DeployTarget::GameRoot,
            archive_md5: None,
            expected_md5: None,
            available_plugins: &[],
            other_enabled_staging: others,
        })
    }

    #[test]
    fn natives_and_paks_need_reframework_until_dinput8_is_present() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        let staging = temp.path().join("mod");
        touch(&staging, "natives/STM/player/body.tex", b"tex");
        touch(&staging, "pak_mods/cool.pak", b"not a zip");
        let issues = check(&def, temp.path(), &staging, &[]);
        assert!(issues.iter().any(|issue| issue.code == "missing-reframework"));
        assert!(issues.iter().any(|issue| issue.code == "loose-file-loader"));
        assert!(issues.iter().any(|issue| issue.code == "pak-mods-hook"));
        assert!(issues.iter().all(|issue| issue.severity != Severity::Error));
        let fix = issues.iter().find(|issue| issue.code == "missing-reframework").unwrap();
        assert_eq!(
            fix.fix,
            Some(Fix::OpenNexusMod {
                domain: "monsterhunterwilds".into(),
                mod_id: 93,
                name: "REFramework".into(),
            })
        );

        touch(temp.path(), "dinput8.dll", b"loader");
        let cleared = check(&def, temp.path(), &staging, &[]);
        assert!(cleared.iter().all(|issue| issue.code != "missing-reframework"));
    }

    #[test]
    fn another_enabled_mod_can_provide_the_loader() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        let staging = temp.path().join("mod");
        let framework = temp.path().join("ref");
        touch(&staging, "reframework/autorun/mark.lua", b"print(1)");
        touch(&framework, "dinput8.dll", b"loader");
        let others = [framework.as_path()];
        let issues = check(&def, temp.path(), &staging, &others);
        assert!(issues.iter().all(|issue| issue.code != "missing-reframework"));
    }

    #[test]
    fn a_patch_pak_warns_and_an_unreadable_pak_does_not_fail() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        let staging = temp.path().join("mod");
        touch(&staging, "re_chunk_000.pak.sub_000.pak.patch_016.pak", b"this is not a zip");
        touch(temp.path(), "dinput8.dll", b"loader");
        let issues = check(&def, temp.path(), &staging, &[]);
        assert!(issues.iter().any(|issue| issue.code == "patch-pak-number"));
        assert!(issues.iter().all(|issue| issue.severity != Severity::Error));
    }

    #[test]
    fn the_game_folder_warns_when_mod_files_have_no_loader() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        touch(temp.path(), "re_chunk_000.pak", b"official");
        touch(temp.path(), "re_chunk_000.pak.sub_000.pak.patch_001.pak", b"official patch");
        let setup = SetupCheck {
            game: &def,
            game_root: temp.path(),
            mod_dir: temp.path(),
            plugins: &[],
        };
        assert!(check_setup(&setup).is_empty());

        touch(temp.path(), "natives/STM/player/body.tex", b"tex");
        let issues = check_setup(&setup);
        assert!(issues.iter().any(|issue| issue.code == "missing-reframework"));

        touch(temp.path(), "dinput8.dll", b"loader");
        assert!(check_setup(&setup).is_empty());
    }

    #[test]
    fn pak_mods_in_the_game_folder_need_the_loader_too() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        touch(temp.path(), "pak_mods/cool.pak", b"pak");
        let setup = SetupCheck {
            game: &def,
            game_root: temp.path(),
            mod_dir: temp.path(),
            plugins: &[],
        };
        assert!(check_setup(&setup).iter().any(|issue| issue.code == "missing-reframework"));
    }
}

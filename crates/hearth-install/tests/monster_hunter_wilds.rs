use hearth_core::{DeployTarget, GameId};
use hearth_install::{Analysis, analyze, plan_from_root};
use std::fs;
use std::path::Path;

fn game() -> hearth_core::GameDef {
    hearth_games::find_game(&GameId::new("monsterhunterwilds")).unwrap()
}

fn write(root: &Path, files: &[&str]) {
    for rel in files {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, rel).unwrap();
    }
}

fn destinations(root: &Path) -> Vec<String> {
    let Analysis::Simple { plan } = analyze(root, &game()).unwrap() else {
        panic!("expected a Monster Hunter Wilds plan");
    };
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert!(plan.files.iter().all(|file| file.src.is_absolute()));
    plan.files.into_iter().map(|file| file.dst).collect()
}

fn manual(root: &Path) -> bool {
    matches!(analyze(root, &game()).unwrap(), Analysis::NeedsManual { .. })
}

#[test]
fn fluffy_natives_layout_drops_modinfo_and_docs() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &[
        "Armor/modinfo.ini",
        "Armor/natives/STM/player/body.tex",
        "Armor/readme.txt",
        "Armor/preview.png",
        "Armor/license.txt",
    ]);
    assert_eq!(
        destinations(temp.path()),
        ["natives/STM/player/body.tex"]
    );
}

#[test]
fn natives_folder_keeps_its_place_when_the_archive_already_rooted_there() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["natives/STM/player/body.tex"]);
    assert_eq!(destinations(temp.path()), ["natives/STM/player/body.tex"]);
}

#[test]
fn mixed_case_natives_folder_is_deployed_as_natives() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Mod/Natives/STM/Body.tex"]);
    assert_eq!(destinations(temp.path()), ["natives/STM/Body.tex"]);
}

#[test]
fn two_natives_trees_install_when_their_files_differ() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &[
        "A/natives/STM/a.tex",
        "B/natives/STM/b.tex",
        "A/modinfo.ini",
        "B/modinfo.ini",
    ]);
    assert_eq!(
        destinations(temp.path()),
        ["natives/STM/a.tex", "natives/STM/b.tex"]
    );
}

#[test]
fn the_same_native_path_from_two_mods_needs_a_manual_pick() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["A/natives/STM/a.tex", "B/natives/STM/a.tex"]);
    assert!(manual(temp.path()));
}

#[test]
fn loose_lua_lands_in_reframework_autorun() {
    let one = tempfile::tempdir().unwrap();
    write(one.path(), &["mark.lua", "notes.txt"]);
    assert_eq!(destinations(one.path()), ["reframework/autorun/mark.lua"]);

    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), &["scripts/a.lua", "scripts/sub/b.lua"]);
    assert_eq!(
        destinations(folder.path()),
        ["reframework/autorun/a.lua", "reframework/autorun/sub/b.lua"]
    );

    let autorun = tempfile::tempdir().unwrap();
    write(autorun.path(), &["autorun/mark.lua"]);
    assert_eq!(destinations(autorun.path()), ["reframework/autorun/mark.lua"]);

    let already = tempfile::tempdir().unwrap();
    write(already.path(), &["reframework/autorun/mark.lua"]);
    assert_eq!(destinations(already.path()), ["reframework/autorun/mark.lua"]);
}

#[test]
fn reframework_zip_puts_the_loader_at_the_game_root() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &[
        "REFramework/dinput8.dll",
        "REFramework/reframework/plugins/sample.dll",
        "REFramework/readme.txt",
    ]);
    assert_eq!(
        destinations(temp.path()),
        ["dinput8.dll", "reframework/plugins/sample.dll"]
    );
}

#[test]
fn explicit_reframework_folders_keep_runtime_resources() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &[
        "Wrapped/REFramework/autorun/Hud.lua",
        "Wrapped/REFramework/data/Hud/reticle.png",
        "Wrapped/REFramework/data/Hud/strings.txt",
        "Wrapped/readme.txt",
    ]);
    assert_eq!(
        destinations(temp.path()),
        [
            "reframework/autorun/Hud.lua",
            "reframework/data/Hud/reticle.png",
            "reframework/data/Hud/strings.txt",
        ]
    );
}

#[test]
fn loose_paks_go_to_pak_mods_and_patch_paks_stay_at_the_root() {
    let loose = tempfile::tempdir().unwrap();
    write(loose.path(), &["Cool Armor/Cool Armor.pak", "Cool Armor/readme.md"]);
    assert_eq!(destinations(loose.path()), ["pak_mods/Cool Armor.pak"]);

    let patch = tempfile::tempdir().unwrap();
    write(patch.path(), &["re_chunk_000.pak.sub_000.pak.patch_016.pak"]);
    assert_eq!(
        destinations(patch.path()),
        ["re_chunk_000.pak.sub_000.pak.patch_016.pak"]
    );

    let official = tempfile::tempdir().unwrap();
    write(official.path(), &["re_chunk_000.pak"]);
    assert_eq!(destinations(official.path()), ["pak_mods/re_chunk_000.pak"]);
}

#[test]
fn a_fluffy_mod_can_carry_natives_and_a_pak() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &[
        "modinfo.ini",
        "natives/STM/player/body.tex",
        "bonus.pak",
        "screenshot.png",
    ]);
    assert_eq!(
        destinations(temp.path()),
        ["natives/STM/player/body.tex", "pak_mods/bonus.pak"]
    );
}

#[test]
fn graphics_dlls_replace_the_game_root_copies() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["nvngx_dlss.dll", "readme.txt"]);
    assert_eq!(destinations(temp.path()), ["nvngx_dlss.dll"]);
}

#[test]
fn fluffy_metadata_executables_and_unknown_files_need_a_folder_pick() {
    let ini = tempfile::tempdir().unwrap();
    write(ini.path(), &["modinfo.ini", "preview.png"]);
    assert!(manual(ini.path()));

    let preset = tempfile::tempdir().unwrap();
    write(preset.path(), &["Favorites.prt"]);
    assert!(manual(preset.path()));

    let fluffy = tempfile::tempdir().unwrap();
    write(fluffy.path(), &["modmanager.exe"]);
    assert!(manual(fluffy.path()));

    let dll = tempfile::tempdir().unwrap();
    write(dll.path(), &["mystery.dll"]);
    assert!(manual(dll.path()));

    let json = tempfile::tempdir().unwrap();
    write(json.path(), &["bonus.pak", "config.json"]);
    assert!(manual(json.path()));
}

#[test]
fn picking_the_natives_folder_prefixes_that_folder() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Armor/natives/STM/player/body.tex", "Armor/modinfo.ini"]);
    let plan = plan_from_root(temp.path(), Path::new("Armor/natives"), &game());
    assert_eq!(plan.target, DeployTarget::GameRoot);
    let dst: Vec<_> = plan.files.iter().map(|file| file.dst.as_str()).collect();
    assert_eq!(dst, ["natives/STM/player/body.tex"]);
}

#[test]
fn a_fomod_still_opens_instead_of_the_wilds_installer() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["fomod/ModuleConfig.xml", "natives/STM/a.tex"]);
    fs::write(
        temp.path().join("fomod/ModuleConfig.xml"),
        include_bytes!("fixtures/ModuleConfig.xml"),
    )
    .unwrap();
    assert!(matches!(analyze(temp.path(), &game()).unwrap(), Analysis::Fomod { .. }));
}

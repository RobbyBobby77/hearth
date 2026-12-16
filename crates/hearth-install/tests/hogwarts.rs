use hearth_core::{DeployTarget, GameId};
use hearth_install::{Analysis, analyze};
use std::fs;
use std::path::Path;

fn game() -> hearth_core::GameDef {
    hearth_games::find_game(&GameId::new("hogwartslegacy")).unwrap()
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
        panic!("expected a Hogwarts Legacy plan");
    };
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert!(plan.files.iter().all(|file| file.src.is_absolute()));
    plan.files.into_iter().map(|file| file.dst).collect()
}

fn manual(root: &Path) -> bool {
    matches!(analyze(root, &game()).unwrap(), Analysis::NeedsManual { .. })
}

#[test]
fn wrapped_pak_uses_the_folder_name() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Lanterns/outfit_P.pak", "Lanterns/readme.txt"]);
    assert_eq!(
        destinations(temp.path()),
        ["Phoenix/Content/Paks/~mods/lanterns/outfit_P.pak"]
    );
}

#[test]
fn a_bare_pak_uses_the_placeholder() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["outfit_P.pak"]);
    assert_eq!(
        destinations(temp.path()),
        ["Phoenix/Content/Paks/~mods/__hearth_mod__/outfit_P.pak"]
    );
}

#[test]
fn pak_ucas_and_utoc_stay_together() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Lanterns/a.pak", "Lanterns/a.ucas", "Lanterns/a.utoc", "Lanterns/config.ini"]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Phoenix/Content/Paks/~mods/lanterns/a.pak",
            "Phoenix/Content/Paks/~mods/lanterns/a.ucas",
            "Phoenix/Content/Paks/~mods/lanterns/a.utoc",
            "Phoenix/Content/Paks/~mods/lanterns/config.ini",
        ]
    );
}

#[test]
fn an_archive_that_already_has_mods_is_not_nested_again() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Phoenix/Content/Paks/~mods/lanterns/Data/file.pak"]);
    assert_eq!(
        destinations(temp.path()),
        ["Phoenix/Content/Paks/~mods/lanterns/Data/file.pak"]
    );
}

#[test]
fn a_phoenix_pak_outside_mods_does_not_use_phoenix_as_the_id() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Phoenix/Content/Paks/pakchunk.pak"]);
    assert_eq!(
        destinations(temp.path()),
        ["Phoenix/Content/Paks/~mods/__hearth_mod__/pakchunk.pak"]
    );
}

#[test]
fn two_pak_folders_stay_separate() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Lanterns/a.pak", "Robes/b.pak"]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Phoenix/Content/Paks/~mods/lanterns/a.pak",
            "Phoenix/Content/Paks/~mods/robes/b.pak",
        ]
    );
}

#[test]
fn a_logic_marker_sends_paks_to_logicmods_and_lua_to_win64() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Cool/ue4sslogicmod.info", "Cool/spell.pak", "Cool/Scripts/main.lua"]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Phoenix/Binaries/Win64/Mods/Cool/Scripts/main.lua",
            "Phoenix/Content/Paks/LogicMods/spell.pak",
        ]
    );
}

#[test]
fn classic_lua_stays_under_win64_mods() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["MyMod/Scripts/main.lua", "MyMod/enabled.txt", "readme.txt"]);
    assert_eq!(
        destinations(temp.path()),
        ["Phoenix/Binaries/Win64/Mods/MyMod/Scripts/main.lua"]
    );
}

#[test]
fn a_ue4ss_path_is_preserved() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &[
        "ue4ss/Mods/MyMod/Scripts/main.lua",
        "ue4ss/UE4SS.dll",
        "dwmapi.dll",
    ]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Phoenix/Binaries/Win64/dwmapi.dll",
            "Phoenix/Binaries/Win64/ue4ss/Mods/MyMod/Scripts/main.lua",
            "Phoenix/Binaries/Win64/ue4ss/UE4SS.dll",
        ]
    );
}

#[test]
fn dwmapi_lands_in_win64() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["dwmapi.dll", "UE4SS.dll"]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Phoenix/Binaries/Win64/UE4SS.dll",
            "Phoenix/Binaries/Win64/dwmapi.dll",
        ]
    );
}

#[test]
fn lua_in_the_archive_sends_asset_paks_to_logicmods() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Armor/armor.pak", "Armor/Scripts/main.lua"]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Phoenix/Binaries/Win64/Mods/Armor/Scripts/main.lua",
            "Phoenix/Content/Paks/LogicMods/armor.pak",
        ]
    );
}

#[test]
fn movies_keep_their_path_and_a_loose_bk2_is_manual() {
    let movies = tempfile::tempdir().unwrap();
    write(movies.path(), &["Phoenix/Content/Movies/Intro.bk2"]);
    assert_eq!(destinations(movies.path()), ["Phoenix/Content/Movies/Intro.bk2"]);
    let loose = tempfile::tempdir().unwrap();
    write(loose.path(), &["intro.bk2"]);
    assert!(manual(loose.path()));
}

#[test]
fn shipping_binaries_and_unknown_executables_are_manual() {
    for files in [
        &["HogwartsLegacy.exe"][..],
        &["EOSSDK-Win64-Shipping.dll"],
        &["steam_api64.dll"],
        &["helper.exe", "Armor/a.pak"],
        &["foo.dll", "Armor/a.pak"],
    ] {
        let temp = tempfile::tempdir().unwrap();
        write(temp.path(), files);
        assert!(manual(temp.path()), "{files:?}");
    }
}

#[test]
fn duplicate_destinations_are_manual() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["dwmapi.dll", "bin/dwmapi.dll"]);
    assert!(manual(temp.path()));
}

#[test]
fn a_readme_is_skipped() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Lanterns/file.pak", "Lanterns/readme.txt", "Lanterns/preview.png"]);
    assert_eq!(
        destinations(temp.path()),
        ["Phoenix/Content/Paks/~mods/lanterns/file.pak"]
    );
}

#[test]
fn fomod_still_opens() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["fomod/ModuleConfig.xml", "Lanterns/file.pak"]);
    fs::write(
        temp.path().join("fomod/ModuleConfig.xml"),
        include_bytes!("fixtures/ModuleConfig.xml"),
    ).unwrap();
    assert!(matches!(analyze(temp.path(), &game()).unwrap(), Analysis::Fomod { .. }));
}

#[test]
fn only_a_framework_archive_deploys_mods_txt() {
    let loose = tempfile::tempdir().unwrap();
    write(loose.path(), &["Lanterns/file.pak", "Mods/mods.txt"]);
    assert_eq!(
        destinations(loose.path()),
        ["Phoenix/Content/Paks/~mods/lanterns/file.pak"]
    );
    let framework = tempfile::tempdir().unwrap();
    write(framework.path(), &["dwmapi.dll", "UE4SS.dll", "Mods/mods.txt"]);
    assert_eq!(
        destinations(framework.path()),
        [
            "Phoenix/Binaries/Win64/Mods/Mods.txt",
            "Phoenix/Binaries/Win64/UE4SS.dll",
            "Phoenix/Binaries/Win64/dwmapi.dll",
        ]
    );
}

#[test]
fn ue4ss_and_a_pak_split() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["dwmapi.dll", "UE4SS.dll", "Armor/armor.pak"]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Phoenix/Binaries/Win64/UE4SS.dll",
            "Phoenix/Binaries/Win64/dwmapi.dll",
            "Phoenix/Content/Paks/~mods/armor/armor.pak",
        ]
    );
}

#[test]
fn a_cyberpunk_archive_has_no_folder_to_pick() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["archive/pc/mod/neon.archive", "r6/scripts/neon.reds"]);
    let Analysis::NeedsManual { tree } = analyze(temp.path(), &game()).unwrap() else {
        panic!("expected the folder picker");
    };
    assert!(!hearth_install::has_installable_folder(temp.path(), &tree, &game()));

    // A Skyrim picker always has a folder to offer: its contents go into Data.
    let skyrim = hearth_games::find_game(&GameId::new("skyrimse")).unwrap();
    let Analysis::NeedsManual { tree } = analyze(temp.path(), &skyrim).unwrap() else {
        panic!("expected the folder picker");
    };
    assert!(hearth_install::has_installable_folder(temp.path(), &tree, &skyrim));
}

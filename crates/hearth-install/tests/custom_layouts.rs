//! Games set up on this PC: every layout, tried on the ways people really
//! pack mods for it.

use hearth_core::{DeployTarget, GameDef, StoreIds, noop_sink};
use hearth_games::{ModLayout, SetupRequest, custom_game, probe_game};
use hearth_install::{Analysis, InstallError, analyze, extract_for_game};
use std::fs;
use std::io::Write;
use std::sync::atomic::AtomicBool;

fn game(files: &[&str], layout: ModLayout, mods_folder: Option<&str>, folders: &[&str]) -> GameDef {
    let temp = tempfile::tempdir().unwrap();
    for file in files {
        let path = temp.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, []).unwrap();
    }
    let request = SetupRequest {
        name: "Example Quest".into(),
        program: "Quest.exe".into(),
        layout,
        mods_folder: mods_folder.map(Into::into),
        folders: folders.iter().map(|folder| (*folder).into()).collect(),
        nexus_domain: None,
    };
    let def = custom_game(&request, temp.path(), &probe_game(temp.path()), StoreIds::default(), &hearth_games::builtin_games(), None).unwrap();
    // The rules have to survive being saved.
    serde_json::from_str(&serde_json::to_string(&def).unwrap()).unwrap()
}

fn unity(layout: ModLayout) -> GameDef {
    game(&["Quest.exe", "Quest_Data/globalgamemanagers"], layout, None, &[])
}

fn try_on(game: &GameDef, entries: &[&str]) -> Result<Analysis, InstallError> {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("fixture.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for entry in entries {
        zip.start_file(*entry, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"mod fixture").unwrap();
    }
    zip.finish().unwrap();
    let extracted = temp.path().join("extracted");
    extract_for_game(&archive, &extracted, noop_sink(), &AtomicBool::new(false), game).unwrap();
    analyze(&extracted, game)
}

/// Where the files end up in the game folder, or `None` when the player has
/// to choose.
fn places(game: &GameDef, entries: &[&str]) -> Option<Vec<String>> {
    match try_on(game, entries).unwrap() {
        Analysis::Simple { plan } => {
            assert_eq!(plan.target, DeployTarget::GameRoot);
            let mut places: Vec<_> = plan.files.into_iter().map(|file| file.dst).collect();
            places.sort();
            Some(places)
        }
        Analysis::NeedsManual { .. } => None,
        other => panic!("{other:?}"),
    }
}

fn check(game: &GameDef, cases: &[(&[&str], Option<&[&str]>)]) {
    for (entries, expected) in cases {
        let expected = expected.map(|places| places.iter().map(|place| (*place).to_owned()).collect::<Vec<_>>());
        assert_eq!(places(game, entries), expected, "{entries:?}");
    }
}

#[test]
fn bepinex_mods_land_in_the_right_place_however_they_are_packed() {
    check(
        &unity(ModLayout::BepInEx),
        &[
            (&["Lanterns.dll", "README.txt"], Some(&["BepInEx/plugins/Lanterns.dll"])),
            (&["Lanterns/Lanterns.dll", "Lanterns/readme.md"], Some(&["BepInEx/plugins/Lanterns/Lanterns.dll", "BepInEx/plugins/Lanterns/readme.md"])),
            (&["BepInEx/plugins/Lanterns.dll", "BepInEx/config/lanterns.cfg"], Some(&["BepInEx/config/lanterns.cfg", "BepInEx/plugins/Lanterns.dll"])),
            (&["Lanterns 1.2/BepInEx/plugins/Lanterns.dll", "Lanterns 1.2/README.txt"], Some(&["BepInEx/plugins/Lanterns.dll"])),
            (&["plugins/Lanterns.dll", "patchers/Early.dll"], Some(&["BepInEx/patchers/Early.dll", "BepInEx/plugins/Lanterns.dll"])),
            // Packed for Thunderstore.
            (&["manifest.json", "icon.png", "README.md", "CHANGELOG.md", "Lanterns.dll"], Some(&["BepInEx/plugins/Lanterns.dll"])),
            // BepInEx itself, with and without a folder around it.
            (&["winhttp.dll", "doorstop_config.ini", "BepInEx/core/BepInEx.dll"], Some(&["BepInEx/core/BepInEx.dll", "doorstop_config.ini", "winhttp.dll"])),
            (
                &["manifest.json", "icon.png", "README.md", "BepInExPack/winhttp.dll", "BepInExPack/BepInEx/core/BepInEx.dll"],
                Some(&["BepInEx/core/BepInEx.dll", "winhttp.dll"]),
            ),
            // The only folder is one the rules look for, so it's no wrapper.
            (&["BepInEx/core/Extra.dll", "BepInEx/plugins/One.dll"], Some(&["BepInEx/core/Extra.dll", "BepInEx/plugins/One.dll"])),
        ],
    );
}

#[test]
fn melonloader_mods_land_in_the_right_place_however_they_are_packed() {
    check(
        &unity(ModLayout::MelonLoader),
        &[
            (&["Lanterns.dll"], Some(&["Mods/Lanterns.dll"])),
            // MelonLoader wants the library straight in Mods.
            (&["Lanterns/Lanterns.dll"], Some(&["Mods/Lanterns.dll"])),
            (&["Mods/Lanterns.dll", "UserLibs/Helper.dll", "UserData/lanterns.cfg"], Some(&["Mods/Lanterns.dll", "UserData/lanterns.cfg", "UserLibs/Helper.dll"])),
            (&["Lanterns 1.2/Mods/Lanterns.dll"], Some(&["Mods/Lanterns.dll"])),
            (&["version.dll", "MelonLoader/net6/MelonLoader.dll"], Some(&["MelonLoader/net6/MelonLoader.dll", "version.dll"])),
            // Two builds of one mod: the player picks.
            (&["Mono/Lanterns.dll", "IL2CPP/Lanterns.dll"], None),
        ],
    );
}

#[test]
fn unreal_mods_land_in_the_right_place_however_they_are_packed() {
    let game = game(&["Quest.exe", "QuestGame/Content/Paks/base.pak"], ModLayout::UnrealPak, Some("QuestGame/Content/Paks/~mods"), &[]);
    check(
        &game,
        &[
            (&["Lanterns_P.pak", "README.txt"], Some(&["QuestGame/Content/Paks/~mods/Lanterns_P.pak"])),
            (
                &["Lanterns/Lanterns_P.pak", "Lanterns/Lanterns_P.ucas", "Lanterns/Lanterns_P.utoc"],
                Some(&[
                    "QuestGame/Content/Paks/~mods/Lanterns_P.pak",
                    "QuestGame/Content/Paks/~mods/Lanterns_P.ucas",
                    "QuestGame/Content/Paks/~mods/Lanterns_P.utoc",
                ]),
            ),
            (&["~mods/Lanterns_P.pak"], Some(&["QuestGame/Content/Paks/~mods/Lanterns_P.pak"])),
            (&["Content/Paks/~mods/Lanterns_P.pak"], Some(&["QuestGame/Content/Paks/~mods/Lanterns_P.pak"])),
            (&["QuestGame/Content/Paks/~mods/Lanterns_P.pak"], Some(&["QuestGame/Content/Paks/~mods/Lanterns_P.pak"])),
            (&["LogicMods/Lanterns.pak"], Some(&["QuestGame/Content/Paks/LogicMods/Lanterns.pak"])),
            (&["Binaries/Win64/dwmapi.dll"], Some(&["QuestGame/Binaries/Win64/dwmapi.dll"])),
            // Two versions with the same name, and files with no known place.
            (&["Bright/Lanterns_P.pak", "Dim/Lanterns_P.pak"], None),
            (&["Mods/Lanterns/Scripts/main.lua"], None),
        ],
    );
}

#[test]
fn mods_for_one_folder_land_in_it_however_they_are_packed() {
    let plain = game(&["Quest.exe", "Mods/readme.txt"], ModLayout::ModsFolder, Some("mods"), &[]);
    check(
        &plain,
        &[
            (&["Lanterns/mod.json", "Lanterns/lamp.png"], Some(&["Mods/Lanterns/lamp.png", "Mods/Lanterns/mod.json"])),
            (&["Mods/Lanterns/mod.json", "README.txt"], Some(&["Mods/Lanterns/mod.json"])),
            (&["Lanterns 1.2/Mods/Lanterns/mod.json", "Lanterns 1.2/readme.txt"], Some(&["Mods/Lanterns/mod.json"])),
            (&["lanterns.pak"], Some(&["Mods/lanterns.pak"])),
            // Only mod loaders' games have Thunderstore packages.
            (&["manifest.json", "icon.png", "lamp.bin"], Some(&["Mods/icon.png", "Mods/lamp.bin", "Mods/manifest.json"])),
        ],
    );
    let nested = game(&["Quest.exe", "Data/base.bin"], ModLayout::ModsFolder, Some("Data/Mods"), &[]);
    check(
        &nested,
        &[
            (&["Lanterns/mod.json"], Some(&["Data/Mods/Lanterns/mod.json"])),
            (&["Mods/Lanterns/mod.json"], Some(&["Data/Mods/Lanterns/mod.json"])),
            (&["Data/Mods/Lanterns/mod.json"], Some(&["Data/Mods/Lanterns/mod.json"])),
        ],
    );
}

#[test]
fn mods_packed_like_the_game_go_where_the_game_has_those_folders() {
    let game = game(&["Quest.exe", "natives/base.bin", "Data/base.bin"], ModLayout::GameFolders, None, &["natives", "Data"]);
    check(
        &game,
        &[
            (&["natives/maps/one.bin", "readme.txt"], Some(&["natives/maps/one.bin"])),
            (&["Lanterns/natives/maps/one.bin", "Lanterns/data/two.bin"], Some(&["data/two.bin", "natives/maps/one.bin"])),
            (&["natives/one.bin", "dinput8.dll"], None),
            (&["Something/else.bin"], None),
        ],
    );
}

#[test]
fn a_mod_with_its_own_installer_still_gets_to_ask() {
    let entries = ["fomod/ModuleConfig.xml"];
    // The fixture isn't a real installer, so reading it fails. That it's
    // read at all is the point.
    assert!(matches!(try_on(&unity(ModLayout::BepInEx), &entries), Err(InstallError::InvalidFomod { .. })));
}

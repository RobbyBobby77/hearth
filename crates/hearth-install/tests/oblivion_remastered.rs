use hearth_core::{DeployTarget, GameId, noop_sink, oblivion_remastered as obr};
use hearth_install::{Analysis, analyze, apply_plan, fomod, plan_from_root};
use std::{fs, path::Path};

fn write(root: &Path, rel: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, rel).unwrap();
}

#[test]
fn routes_common_gamebryo_unreal_and_framework_layouts() {
    let game = hearth_games::find_game(&GameId::new("oblivionremastered")).unwrap();
    let data = obr::DATA;
    let paks = obr::PAKS;
    let bin = obr::WIN64;
    let cases = [
        ("Better.esp", format!("{data}/Better.esp")),
        (
            "Bundle/Read First/Data/Example.esm",
            format!("{data}/Example.esm"),
        ),
        (
            "Content/Dev/ObvData/Data/Better.bsa",
            format!("{data}/Better.bsa"),
        ),
        ("Content/Dev/ObvData/Old.esp", format!("{data}/Old.esp")),
        (
            "Bundle/textures/armor/iron.dds",
            format!("{data}/textures/armor/iron.dds"),
        ),
        (
            "Data/Textures/Mods/File.dds",
            format!("{data}/Textures/Mods/File.dds"),
        ),
        (
            "Game/Content/Paks/Graphics_P.pak",
            format!("{paks}/~mods/Graphics_P.pak"),
        ),
        (
            "~mods/Graphics_P.utoc",
            format!("{paks}/~mods/Graphics_P.utoc"),
        ),
        ("Graphics_P.ucas", format!("{paks}/~mods/Graphics_P.ucas")),
        (
            "Paks/LogicMods/Blueprint.pak",
            format!("{paks}/LogicMods/Blueprint.pak"),
        ),
        (
            "Game/MagicLoader/Patch.json",
            format!("{data}/MagicLoader/Patch.json"),
        ),
        (
            "Data/MagicLoader/Patch.json",
            format!("{data}/MagicLoader/Patch.json"),
        ),
        (
            "Game/MagicLoader/MagicLoader.exe",
            "MagicLoader/MagicLoader.exe".into(),
        ),
        (
            "Data/SyncMap/Temple.json",
            format!("{data}/SyncMap/Temple.json"),
        ),
        (
            "Wrapper/OBSE/Plugins/More.dll",
            format!("{bin}/OBSE/Plugins/More.dll"),
        ),
        (
            "Data/OBSE/Plugins/versionlib.bin",
            format!("{bin}/OBSE/Plugins/versionlib.bin"),
        ),
        ("obse64_loader.exe", format!("{bin}/obse64_loader.exe")),
        (
            "OBSE64/obse64_loader.exe",
            format!("{bin}/obse64_loader.exe"),
        ),
        (
            "OBSE/Plugins/obse64_addon.dll",
            format!("{bin}/OBSE/Plugins/obse64_addon.dll"),
        ),
        (
            "OblivionRemastered/Binaries/Win64/obse64_1_2.dll",
            format!("{bin}/obse64_1_2.dll"),
        ),
        (
            "ue4ss/Mods/Fast/Scripts/main.lua",
            format!("{bin}/ue4ss/Mods/Fast/Scripts/main.lua"),
        ),
        (
            "Binaries/WinGDK/ue4ss/Mods/Native/dlls/main.dll",
            format!("{bin}/ue4ss/Mods/Native/dlls/main.dll"),
        ),
        (
            "Mods/Shared/util.lua",
            format!("{bin}/ue4ss/Mods/Shared/util.lua"),
        ),
        (
            "Pack/Fast/Scripts/main.lua",
            format!("{bin}/ue4ss/Mods/Fast/Scripts/main.lua"),
        ),
        (
            "FastMenu.lua",
            format!("{bin}/ue4ss/Mods/FastMenu/Scripts/main.lua"),
        ),
        ("Binaries/WinGDK/dwmapi.dll", format!("{bin}/dwmapi.dll")),
        ("Win64/ue4ss/UE4SS.dll", format!("{bin}/ue4ss/UE4SS.dll")),
    ];
    for (source, destination) in cases {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), source);
        let Analysis::Simple { plan } = analyze(dir.path(), &game).unwrap() else {
            panic!("could not route {source}");
        };
        assert_eq!(plan.target, DeployTarget::GameRoot);
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].dst, destination, "source {source}");
    }
}

#[test]
fn splits_a_mixed_archive_preserving_ue4ss_config_and_creating_an_activation_marker() {
    let game = hearth_games::find_game(&GameId::new("oblivionremastered")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("extracted");
    for rel in [
        "Overhaul/Neighborhood.esp",
        "Overhaul/Data/Oblivion - Stuff.bsa",
        "Overhaul/Data/Plugins.txt",
        "Assets/Neighborhood.pak",
        "Assets/Neighborhood.utoc",
        "Assets/Neighborhood.ucas",
        "Mod/Menu/Scripts/main.lua",
        "Mod/Menu/settings.json",
        "Mod/OblivionRemastered/Binaries/Win64/OBSE/Plugins/Optional.dll",
        "Readme.md",
    ] {
        write(&root, rel);
    }
    let Analysis::Simple { plan } = analyze(&root, &game).unwrap() else {
        panic!("expected mixed archive to install automatically");
    };
    assert_eq!(plan.files.len(), 8);
    let staging = dir.path().join("staging");
    apply_plan(&plan, &staging, noop_sink()).unwrap();
    assert!(staging.join(obr::DATA).join("Neighborhood.esp").is_file());
    assert!(!staging.join(obr::DATA).join("Plugins.txt").exists());
    assert!(
        staging
            .join(obr::PAKS)
            .join("~mods/Neighborhood.utoc")
            .is_file()
    );
    let bins = staging.join(obr::WIN64);
    assert!(bins.join("ue4ss/Mods/Menu/settings.json").is_file());
    assert!(bins.join("ue4ss/Mods/Menu/enabled.txt").is_file());
    assert!(bins.join("OBSE/Plugins/Optional.dll").is_file());
}

#[test]
fn manual_picker_keeps_the_selected_layout_and_excludes_other_variants() {
    let game = hearth_games::find_game(&GameId::new("oblivionremastered")).unwrap();
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "Choice A/OBSE/Plugins/Example.dll");
    write(root.path(), "Choice B/OBSE/Plugins/Example.dll");
    assert!(matches!(
        analyze(root.path(), &game).unwrap(),
        Analysis::NeedsManual { .. }
    ));
    let plan = plan_from_root(root.path(), Path::new("Choice B/OBSE/Plugins"), &game);
    assert_eq!(plan.files.len(), 1);
    assert!(
        plan.files[0]
            .src
            .ends_with("Choice B/OBSE/Plugins/Example.dll")
    );
    assert_eq!(
        plan.files[0].dst,
        format!("{}/OBSE/Plugins/Example.dll", obr::WIN64)
    );
}

#[test]
fn fomod_routes_resolved_destinations_to_both_engines() {
    let game = hearth_games::find_game(&GameId::new("oblivionremastered")).unwrap();
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "Plugin.esp");
    write(root.path(), "Asset.pak");
    fs::create_dir(root.path().join("fomod")).unwrap();
    fs::write(
        root.path().join("fomod/ModuleConfig.xml"),
        r#"<config><moduleName>Hybrid</moduleName>
        <requiredInstallFiles>
          <file source="Plugin.esp" destination="Plugin.esp"/>
          <file source="Asset.pak" destination="Paks/Asset.pak"/>
        </requiredInstallFiles></config>"#,
    )
    .unwrap();
    let Analysis::Fomod { config, base } = analyze(root.path(), &game).unwrap() else {
        panic!("expected FOMOD");
    };
    let env = fomod::FomodEnv::default();
    let selected = fomod::default_selections(&config, &env);
    let plan = fomod::resolve_for_game(&config, &base, &selected, &env, &game).unwrap();
    let destinations: Vec<_> = plan.files.into_iter().map(|file| file.dst).collect();
    assert_eq!(
        destinations,
        [
            format!("{}/Plugin.esp", obr::DATA),
            format!("{}/~mods/Asset.pak", obr::PAKS),
        ]
    );
}

#[test]
fn recognizes_loose_magic_loader_config_without_reclassifying_other_json() {
    let game = hearth_games::find_game(&GameId::new("oblivionremastered")).unwrap();
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("Trails.json");
    fs::write(
        &config,
        b"\xef\xbb\xbf{\"NewStrings\":{\"LOC_FN_Test\":\"Trail\"}}",
    )
    .unwrap();
    let Analysis::Simple { plan } = analyze(root.path(), &game).unwrap() else {
        panic!("expected MagicLoader config");
    };
    assert_eq!(
        plan.files[0].dst,
        format!("{}/MagicLoader/Trails.json", obr::DATA)
    );
    fs::write(config, "{}").unwrap();
    assert!(matches!(
        analyze(root.path(), &game).unwrap(),
        Analysis::NeedsManual { .. }
    ));
}

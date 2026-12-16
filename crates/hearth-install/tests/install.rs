use hearth_core::{DeployTarget, GameDef, GameFamily, GameId, ProgressSink, noop_sink};
use hearth_install::{
    Analysis, InstallError, InstallPlan, PlannedFile, analyze, apply_plan, plan_from_root,
};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

fn game(family: GameFamily) -> GameDef {
    GameDef {
        id: GameId::new("skyrimse"),
        name: "Skyrim Special Edition".into(),
        nexus_domain: "skyrimspecialedition".into(),
        family,
        support: hearth_core::GameSupport::Full,
        store_ids: Default::default(),
        executable: "SkyrimSE.exe".into(),
        required_files: vec![],
        mod_dir: "Data".into(),
        install_rules: Default::default(),
        script_extender: Some("skse64_loader.exe".into()),
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

fn write(root: &Path, files: &[&str]) {
    for rel in files {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, rel).unwrap();
    }
}

fn plan(root: &Path, family: GameFamily) -> InstallPlan {
    let Analysis::Simple { plan } = analyze(root, &game(family)).unwrap() else {
        panic!("expected simple plan");
    };
    plan
}

fn destinations(plan: &InstallPlan) -> Vec<&str> {
    assert!(plan.files.iter().all(|file| file.src.is_absolute()));
    plan.files.iter().map(|file| file.dst.as_str()).collect()
}

#[test]
fn installer_reports_oversized_fomod_xml() {
    let temp = tempfile::tempdir().unwrap();
    let fomod = temp.path().join("fomod");
    fs::create_dir(&fomod).unwrap();
    for (name, limit) in [("ModuleConfig.xml", 8 << 20), ("info.xml", 256 << 10)] {
        fs::write(fomod.join("ModuleConfig.xml"), "<config><moduleName>Test</moduleName></config>").unwrap();
        fs::File::create(fomod.join(name)).unwrap().set_len(limit + 1).unwrap();
        let result = hearth_install::fomod::parse(temp.path());
        assert!(matches!(
            result,
            Err(InstallError::MetadataTooLarge { name: reported, limit: max })
                if reported == name && max == limit
        ), "{result:?}");
    }
}

#[test]
fn installer_reports_oversized_kingdom_come_manifest() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Data/mod.pak"]);
    let limit = 256 << 10;
    fs::File::create(temp.path().join("mod.manifest")).unwrap().set_len(limit + 1).unwrap();
    assert!(matches!(
        analyze(temp.path(), &game(GameFamily::KingdomCome)),
        Err(InstallError::MetadataTooLarge { name: "mod.manifest", limit: max }) if max == limit
    ));
}

#[test]
fn imported_basic_games_deploy_relative_to_their_mod_folders() {
    for (id, folder, entries, expected) in [
        (
            "kerbalspaceprogram",
            "GameData",
            ["gamedata/Example/Parts/part.cfg", "readme.txt"],
            ["Example/Parts/part.cfg", "readme.txt"],
        ),
        (
            "stateofdecay",
            "game",
            ["libs/example.xml", "readme.txt"],
            ["libs/example.xml", "readme.txt"],
        ),
        (
            "breakingwheel",
            "ModdingTools",
            ["Example/level.json", "readme.txt"],
            ["Example/level.json", "readme.txt"],
        ),
    ] {
        let game = hearth_games::find_game(&GameId::new(id)).unwrap();
        assert_eq!(game.mod_dir, folder);
        let temp = tempfile::tempdir().unwrap();
        write(temp.path(), &entries);
        let Analysis::Simple { plan } = analyze(temp.path(), &game).unwrap() else {
            panic!("expected a simple install for {id}");
        };
        assert_eq!(plan.target, DeployTarget::ModDir);
        assert_eq!(destinations(&plan), expected);
    }
}

#[test]
fn stardew_keeps_each_packs_files_with_its_manifest() {
    let game = hearth_games::find_game(&GameId::new("stardewvalley")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        &[
            "Version/Mods/[CP] Example/manifest.json",
            "Version/Mods/[CP] Example/content.json",
            "Version/[FTM] Example/manifest.json",
            "Version/[FTM] Example/assets/data.json",
        ],
    );
    for (file, id) in [
        ("Version/Mods/[CP] Example/manifest.json", "Author.Content"),
        ("Version/[FTM] Example/manifest.json", "Author.Spawn"),
    ] {
        fs::write(temp.path().join(file), format!(r#"{{"UniqueID": "{id}"}}"#)).unwrap();
    }
    let Analysis::Simple { plan } = analyze(temp.path(), &game).unwrap() else {
        panic!("expected both SMAPI packages");
    };
    assert_eq!(plan.target, DeployTarget::ModDir);
    assert_eq!(
        destinations(&plan),
        [
            "[CP] Example/content.json",
            "[CP] Example/manifest.json",
            "[FTM] Example/assets/data.json",
            "[FTM] Example/manifest.json",
        ]
    );

    let flat = tempfile::tempdir().unwrap();
    write(flat.path(), &["Example.dll"]);
    fs::write(
        flat.path().join("manifest.json"),
        r#"{"UniqueID": "Author.Flat"}"#,
    )
    .unwrap();
    let Analysis::Simple { plan } = analyze(flat.path(), &game).unwrap() else {
        panic!("expected a folder to be created for a flat archive");
    };
    assert_eq!(
        destinations(&plan),
        ["Author.Flat/Example.dll", "Author.Flat/manifest.json"]
    );
}

#[test]
fn witcher_places_the_mod_and_dlc_tree_together() {
    let game = hearth_games::find_game(&GameId::new("witcher3")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        &[
            "Version/Mods/modExample/content/scripts/game/Example.ws",
            "Version/dlc/dlcExample/content/bundle/Example.bundle",
            "Version/bin/config/r4game/user_config_matrix/pc/modExample.xml",
        ],
    );
    let Analysis::Simple { plan } = analyze(temp.path(), &game).unwrap() else {
        panic!("expected paired Mods and DLC files");
    };
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert_eq!(
        destinations(&plan),
        [
            "bin/config/r4game/user_config_matrix/pc/modExample.xml",
            "dlc/dlcExample/content/bundle/Example.bundle",
            "mods/modExample/content/scripts/game/Example.ws",
        ]
    );

    let flat = tempfile::tempdir().unwrap();
    write(
        flat.path(),
        &[
            "modExample/content/metadata.store",
            "dlcExample/content/metadata.store",
        ],
    );
    let Analysis::Simple { plan } = analyze(flat.path(), &game).unwrap() else {
        panic!("expected direct mod and DLC folders");
    };
    assert_eq!(
        destinations(&plan),
        [
            "dlc/dlcExample/content/metadata.store",
            "mods/modExample/content/metadata.store"
        ]
    );
}

#[test]
fn sims_places_scripts_and_packages_within_the_default_depth_limits() {
    let game = hearth_games::find_game(&GameId::new("thesims4")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        &[
            "Wrapper/Mods/Author/Version/ScriptMod/Script.ts4script",
            "Wrapper/Mods/Author/Version/ScriptMod/Tuning.package",
            "Mods/One/Two/Three/Four/Five/Six/Seven/Hair.package",
            "Readme.txt",
        ],
    );
    let Analysis::Simple { plan } = analyze(temp.path(), &game).unwrap() else {
        panic!("expected Sims mods to be placed automatically");
    };
    assert_eq!(plan.target, DeployTarget::ModDir);
    assert_eq!(
        destinations(&plan),
        [
            "ScriptMod/Script.ts4script",
            "ScriptMod/Tuning.package",
            "Three/Four/Five/Six/Seven/Hair.package",
        ]
    );
}

#[test]
fn sims_keeps_a_standalone_ts4script_intact() {
    use std::io::Write;
    use std::sync::atomic::AtomicBool;
    let game = hearth_games::find_game(&GameId::new("thesims4")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("Example.ts4script");
    let output = temp.path().join("Extracted");
    let mut zip = zip::ZipWriter::new(fs::File::create(&input).unwrap());
    zip.start_file("fixture.pyc", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"script fixture").unwrap();
    zip.finish().unwrap();
    hearth_install::extract_for_game(&input, &output, noop_sink(), &AtomicBool::new(false), &game)
        .unwrap();
    assert_eq!(
        fs::read(output.join("Example.ts4script")).unwrap(),
        fs::read(&input).unwrap()
    );
    assert!(!output.join("fixture.pyc").exists());
}

#[test]
fn baldurs_gate_3_flattens_paks_and_installs_the_extender_in_bin() {
    let game = hearth_games::find_game(&GameId::new("baldursgate3")).unwrap();
    for (layout, target, expected) in [
        (
            "Wrapper/Mods/Camera.pak",
            DeployTarget::ModDir,
            "Camera.pak",
        ),
        (
            "Script Extender/bin/DWrite.dll",
            DeployTarget::GameRoot,
            "bin/DWrite.dll",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), &[layout, "Readme.txt"]);
        let Analysis::Simple { plan } = analyze(tmp.path(), &game).unwrap() else {
            panic!("expected {layout} to install automatically");
        };
        assert_eq!(plan.target, target);
        assert_eq!(destinations(&plan), [expected]);
    }
}

#[test]
fn fallout_3_places_data_and_fose_files() {
    let game = hearth_games::find_game(&GameId::new("fallout3")).unwrap();
    let layouts: &[(&[&str], DeployTarget, &[&str])] = &[
        (
            &["Wrapper/Data/Megaton.esp", "Wrapper/Data/Megaton.bsa"],
            DeployTarget::ModDir,
            &["Megaton.bsa", "Megaton.esp"],
        ),
        (
            &[
                "fose/Plugins/CommandExtender.dll",
                "fose/Plugins/options.ini",
            ],
            DeployTarget::ModDir,
            &[
                "fose/Plugins/CommandExtender.dll",
                "fose/Plugins/options.ini",
            ],
        ),
        (
            &["FOSE release/fose_loader.exe", "FOSE release/fose_1_7.dll"],
            DeployTarget::GameRoot,
            &["fose_1_7.dll", "fose_loader.exe"],
        ),
    ];
    for (files, target, expected) in layouts {
        let temp = tempfile::tempdir().unwrap();
        write(temp.path(), files);
        let Analysis::Simple { plan } = analyze(temp.path(), &game).unwrap() else {
            panic!("Fallout 3 should install {files:?} automatically");
        };
        assert_eq!(plan.target, *target);
        assert_eq!(destinations(&plan), *expected);
    }
}

#[test]
fn oblivion_places_bsa_loose_assets_and_xobse_files() {
    let game = hearth_games::find_game(&GameId::new("oblivion")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        &[
            "xOBSE/obse_steam_loader.dll",
            "xOBSE/Data/OBSE/Plugins/SkyBSA.dll",
            "xOBSE/Data/Textures/landscape/grass.dds",
            "xOBSE/Data/Fixes.bsa",
            "xOBSE/Data/Fixes.esp",
        ],
    );
    let Analysis::Simple { plan } = analyze(temp.path(), &game).unwrap() else {
        panic!("expected the mixed xOBSE and Data layout to install automatically");
    };
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert_eq!(
        destinations(&plan),
        [
            "Data/Fixes.bsa",
            "Data/Fixes.esp",
            "Data/OBSE/Plugins/SkyBSA.dll",
            "Data/Textures/landscape/grass.dds",
            "obse_steam_loader.dll",
        ]
    );
}

#[test]
fn starfield_places_geometry_archives_and_sfse_files() {
    let game = hearth_games::find_game(&GameId::new("starfield")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        &[
            "Starfield/sfse_loader.exe",
            "Starfield/sfse_1_16_244.dll",
            "Starfield/Data/SFSE/Plugins/versionlib-1-16-244-0.bin",
            "Starfield/Geometries/Mesh.mesh",
            "Starfield/Ships - Main.ba2",
            "Starfield/Ships.esm",
        ],
    );
    let Analysis::Simple { plan } = analyze(temp.path(), &game).unwrap() else {
        panic!("expected the Starfield mod files to install automatically");
    };
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert_eq!(
        destinations(&plan),
        [
            "Data/Geometries/Mesh.mesh",
            "Data/SFSE/Plugins/versionlib-1-16-244-0.bin",
            "Data/Ships - Main.ba2",
            "Data/Ships.esm",
            "sfse_1_16_244.dll",
            "sfse_loader.exe",
        ]
    );
}

#[test]
fn classic_skyrim_and_enderal_place_script_and_plugin_archives() {
    for (id, files, expected) in [
        (
            "skyrim",
            ["SkyUI/Data/SkyUI.esp", "SkyUI/Data/SkyUI.bsa"],
            ["SkyUI.bsa", "SkyUI.esp"],
        ),
        (
            "enderalse",
            ["Wrapper/Scripts/Patch.pex", "Wrapper/EnderalFix.esp"],
            ["EnderalFix.esp", "Scripts/Patch.pex"],
        ),
    ] {
        let game = hearth_games::find_game(&GameId::new(id)).unwrap();
        let temp = tempfile::tempdir().unwrap();
        write(temp.path(), &files);
        let Analysis::Simple { plan } = analyze(temp.path(), &game).unwrap() else {
            panic!("expected {id} mod files to install automatically");
        };
        assert_eq!(plan.target, DeployTarget::ModDir);
        assert_eq!(destinations(&plan), expected);
    }
}

fn cyberpunk() -> GameDef {
    GameDef {
        id: GameId::new("cyberpunk2077"),
        name: "Cyberpunk 2077".into(),
        nexus_domain: "cyberpunk2077".into(),
        executable: "bin/x64/Cyberpunk2077.exe".into(),
        mod_dir: String::new(),
        install_rules: Default::default(),
        script_extender: None,
        ..game(GameFamily::RedEngine)
    }
}

fn assert_cyberpunk_layout(files: &[&str], expected: &[&str]) {
    for prefix in ["", "Wrapper/Nested/"] {
        let temp = tempfile::tempdir().unwrap();
        let inputs: Vec<_> = files.iter().map(|file| format!("{prefix}{file}")).collect();
        let inputs: Vec<_> = inputs.iter().map(String::as_str).collect();
        write(temp.path(), &inputs);
        write(temp.path(), &["Readme.txt", "Preview.PNG"]);
        let result = analyze(temp.path(), &cyberpunk()).unwrap();
        let Analysis::Simple { plan } = result else {
            panic!("expected a simple plan for {inputs:?}, got {result:?}");
        };
        assert_eq!(plan.target, DeployTarget::ModDir);
        assert_eq!(destinations(&plan), expected, "{inputs:?}");
    }
}

#[test]
fn cyberpunk_preserves_rooted_layouts_and_associated_files() {
    let files = [
        "Archive/PC/MOD/car.archive",
        "bin/x64/plugins/cyber_engine_tweaks/mods/menu/init.lua",
        "bin/x64/version.dll",
        "bin/x64/winmm.dll",
        "engine/config/base/scripts.ini",
        "engine/tools/scc.exe",
        "engine/tools/scc_lib.dll",
        "mods/NewVehicle/archives/car.archive",
        "mods/NewVehicle/info.json",
        "r6/config/cybercmd/scc.toml",
        "r6/scripts/Main.reds",
        "r6/tweaks/car.yaml",
        "red4ext/LICENSE.txt",
        "red4ext/RED4ext.dll",
        "red4ext/plugins/ArchiveXL/ArchiveXL.dll",
    ];
    for file in files.iter().filter(|file| !file.starts_with("mods/")) {
        assert_cyberpunk_layout(&[file], &[file]);
    }
    assert_cyberpunk_layout(&files[7..9], &files[7..9]);
    assert_cyberpunk_layout(&files, &files);
}

/// Layouts from real collection mods that used to fall back to a manual
/// install: Input Loader key bindings, Codeware storages, Audioware sounds.
#[test]
fn cyberpunk_accepts_every_r6_subfolder() {
    let files = [
        "archive/pc/mod/TrueFlashlight.archive",
        "r6/audioware/pb1/pb1.yml",
        "r6/audioware/pb1/pship.wav",
        "r6/input/CompactAbilities/CompactAbilities.xml",
        "r6/input/TrueFlashlight.xml",
        "r6/scripts/TrueFlashlight/TF_Core.reds",
        "r6/storages/RedscriptConfigFramework/TrueFlashlight.card.json",
        "r6/storages/TrueFlashlight/true_flashlight.json",
        "red4ext/plugins/RedFunctions/RedFunctions.dll",
    ];
    assert_cyberpunk_layout(&files, &files);
}

#[test]
fn cyberpunk_places_loose_and_named_mods() {
    assert_cyberpunk_layout(
        &["car.archive", "car.archive.xl"],
        &[
            "archive/pc/mod/car.archive",
            "archive/pc/mod/car.archive.xl",
        ],
    );
    assert_cyberpunk_layout(
        &[
            "MyMenu/init.lua",
            "MyMenu/logo.png",
            "MyMenu/lib/custom.lua",
        ],
        &[
            "bin/x64/plugins/cyber_engine_tweaks/mods/MyMenu/init.lua",
            "bin/x64/plugins/cyber_engine_tweaks/mods/MyMenu/lib/custom.lua",
            "bin/x64/plugins/cyber_engine_tweaks/mods/MyMenu/logo.png",
        ],
    );
    assert_cyberpunk_layout(&["freecam.asi"], &["bin/x64/plugins/freecam.asi"]);
    assert_cyberpunk_layout(&["MyScript/main.reds"], &["r6/scripts/MyScript/main.reds"]);
    assert_cyberpunk_layout(
        &["MyPlugin/main.dll"],
        &["red4ext/plugins/MyPlugin/main.dll"],
    );
    assert_cyberpunk_layout(
        &["MyTweaks/stats.tweak"],
        &["r6/tweaks/MyTweaks/stats.tweak"],
    );
    assert_cyberpunk_layout(
        &["İnterface/init.lua", "İnterface/icon.png", "car.archive"],
        &[
            "archive/pc/mod/car.archive",
            "bin/x64/plugins/cyber_engine_tweaks/mods/İnterface/icon.png",
            "bin/x64/plugins/cyber_engine_tweaks/mods/İnterface/init.lua",
        ],
    );
}

#[test]
fn cyberpunk_places_mixed_archives_per_file() {
    assert_cyberpunk_layout(
        &[
            "car.archive",
            "car.xl",
            "gadget.ASI",
            "logic.reds",
            "plugin.dll",
            "stats.YML",
            "stats.yaml",
            "stats.tweak",
            "Menu/init.lua",
            "Menu/config.json",
            "r6/scripts/Extra/main.reds",
        ],
        &[
            "archive/pc/mod/car.archive",
            "archive/pc/mod/car.xl",
            "bin/x64/plugins/cyber_engine_tweaks/mods/Menu/config.json",
            "bin/x64/plugins/cyber_engine_tweaks/mods/Menu/init.lua",
            "bin/x64/plugins/gadget.ASI",
            "r6/scripts/Extra/main.reds",
            "r6/scripts/logic/logic.reds",
            "r6/tweaks/stats/stats.YML",
            "r6/tweaks/stats/stats.tweak",
            "r6/tweaks/stats/stats.yaml",
            "red4ext/plugins/plugin/plugin.dll",
        ],
    );
}

#[test]
fn cyberpunk_leaves_unknown_or_colliding_layouts_for_manual_review() {
    for files in [
        ["Wrapped/car.archive", "Wrapped/unknown.json"],
        ["Main/car.archive", "Alternate/car.archive"],
        [
            "mods/Unidentified/car.archive",
            "mods/Unidentified/data.script",
        ],
        ["bin/winmm.dll", "car.archive"],
        ["....reds", "car.archive"],
        // A file loose in r6/ itself isn't a known layout.
        ["r6/stray.json", "car.archive"],
    ] {
        let temp = tempfile::tempdir().unwrap();
        write(temp.path(), &files);
        let result = analyze(temp.path(), &cyberpunk()).unwrap();
        let Analysis::NeedsManual { tree } = result else {
            panic!("expected manual review for {files:?}, got {result:?}");
        };
        assert_eq!(tree.len(), files.len());
        assert!(
            files
                .iter()
                .all(|file| tree.iter().any(|path| path == file))
        );
    }
}

#[test]
fn cyberpunk_manual_and_fomod_plans_keep_game_root_destinations() {
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        &["Package/r6/scripts/main.reds", "Package/README.txt"],
    );
    let plan = plan_from_root(temp.path(), Path::new("Package"), &cyberpunk());
    assert_eq!(plan.target, DeployTarget::ModDir);
    assert_eq!(destinations(&plan), ["r6/scripts/main.reds"]);

    let config = temp.path().join("Package/fomod/ModuleConfig.xml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        config,
        r#"<config><moduleName>Cyberpunk mod</moduleName><requiredInstallFiles><file source="r6/scripts/main.reds" destination="r6/scripts/main.reds"/></requiredInstallFiles></config>"#,
    )
    .unwrap();
    let Analysis::Fomod { config, base } = analyze(temp.path(), &cyberpunk()).unwrap() else {
        panic!("expected the FOMOD wizard to take precedence");
    };
    let plan =
        hearth_install::fomod::resolve(&config, &base, &Default::default(), &Default::default())
            .unwrap();
    assert_eq!(plan.target, DeployTarget::ModDir);
    assert_eq!(destinations(&plan), ["r6/scripts/main.reds"]);
}

#[test]
fn wrapped_data_root_strips_data_and_junk() {
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        &[
            "Package/Wrapper/dAtA/Meshes/model.nif",
            "Package/Wrapper/dAtA/Music/track.wav",
            "Package/Wrapper/dAtA/Thumbs.db",
            "Package/Wrapper/dAtA/.DS_Store",
            "Package/Wrapper/README.txt",
            "Package/Wrapper/FOMOD/info.xml",
            "__MACOSX/foo",
            "Instructions.txt",
        ],
    );
    let plan = plan(temp.path(), GameFamily::Bethesda);
    assert_eq!(plan.target, DeployTarget::ModDir);
    assert_eq!(
        destinations(&plan),
        ["Meshes/model.nif", "Music/track.wav", "README.txt"]
    );
}

#[test]
fn loose_esp_and_skse_plugin_use_mod_dir() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Fix.ESP", "SKSE/Plugins/example.dll"]);
    let plan = plan(temp.path(), GameFamily::Bethesda);
    assert_eq!(plan.target, DeployTarget::ModDir);
    assert_eq!(destinations(&plan), ["Fix.ESP", "SKSE/Plugins/example.dll"]);
}

#[test]
fn script_extender_and_enb_mixed_packages_use_game_root() {
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        &[
            "wrapper/skse64_loader.exe",
            "wrapper/skse64_1_6_1170.dll",
            "wrapper/d3d11.dll",
            "wrapper/enbseries/effect.fx",
            "wrapper/dxgi.dll",
            "wrapper/data/Scripts/skse.pex",
            "wrapper/Fix.esp",
            "wrapper/SKSE/Plugins/example.dll",
        ],
    );
    let plan = plan(temp.path(), GameFamily::Bethesda);
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert_eq!(
        destinations(&plan),
        [
            "Data/Fix.esp",
            "Data/SKSE/Plugins/example.dll",
            "Data/Scripts/skse.pex",
            "d3d11.dll",
            "dxgi.dll",
            "enbseries/effect.fx",
            "skse64_1_6_1170.dll",
            "skse64_loader.exe",
        ]
    );
}

#[test]
fn generic_preserves_wrappers_and_dlls_in_mod_dir() {
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        &["Wrapper/bin/runtime.dll", "Wrapper/Thumbs.db"],
    );
    let plan = plan(temp.path(), GameFamily::Generic);
    assert_eq!(plan.target, DeployTarget::ModDir);
    assert_eq!(destinations(&plan), ["Wrapper/bin/runtime.dll"]);
}

#[test]
fn simple_and_manual_plans_prefer_explicit_data_when_destinations_collide() {
    for (loader, target, expected) in [
        (false, DeployTarget::ModDir, "Textures/Shared.dds"),
        (true, DeployTarget::GameRoot, "Data/Textures/Shared.dds"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let extracted = temp.path().join("extracted");
        write(
            &extracted,
            &["Data/Textures/Shared.dds", "textures/shared.dds"],
        );
        if loader {
            write(&extracted, &["skse64_loader.exe"]);
        }
        let game = game(GameFamily::Bethesda);
        let Analysis::Simple { plan } = analyze(&extracted, &game).unwrap() else {
            panic!("expected a simple plan");
        };
        assert_eq!(plan, plan_from_root(&extracted, Path::new("."), &game));
        assert_eq!(plan.target, target);
        assert_eq!(plan.files.len(), if loader { 2 } else { 1 });
        let stage = temp.path().join("staging");
        apply_plan(&plan, &stage, noop_sink()).unwrap();
        assert_eq!(
            fs::read(stage.join(expected)).unwrap(),
            b"Data/Textures/Shared.dds"
        );
    }
}

#[test]
fn a_single_nested_archive_asks_for_the_inner_archive() {
    for (path, name) in [
        ("the-mod.ZIP", "the-mod.ZIP"),
        ("Wrapper/the-mod.7z", "the-mod.7z"),
        ("Data/the-mod.rar", "the-mod.rar"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        // A readme beside the inner archive doesn't change anything.
        write(temp.path(), &[path, "Readme.txt"]);
        for family in [GameFamily::Bethesda, GameFamily::Generic] {
            let error = analyze(temp.path(), &game(family)).unwrap_err();
            assert!(
                matches!(&error, InstallError::NestedArchive { name: inner } if inner == name),
                "{path}: {error:?}"
            );
            assert_eq!(
                error.to_string(),
                format!("This archive only holds another archive, {name}. Extract {name} from it, then install {name}.")
            );
        }
    }
    // Two archives, or an archive with mod files, still install normally.
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Data/Mod.esp", "Data/Extras.zip"]);
    assert!(matches!(analyze(temp.path(), &game(GameFamily::Bethesda)), Ok(Analysis::Simple { .. })));
}

#[test]
fn an_archive_without_files_or_with_only_documents_is_refused() {
    for family in [GameFamily::Bethesda, GameFamily::Generic, GameFamily::HogwartsLegacy] {
        let empty = tempfile::tempdir().unwrap();
        fs::create_dir_all(empty.path().join("Data/textures")).unwrap();
        assert!(
            matches!(analyze(empty.path(), &game(family)), Err(InstallError::EmptyArchive)),
            "{family:?}"
        );

        let readme = tempfile::tempdir().unwrap();
        write(readme.path(), &["Mod/Read Me.txt", "Mod/Changes.md", "__MACOSX/._x"]);
        let error = analyze(readme.path(), &game(family)).unwrap_err();
        assert!(
            matches!(&error, InstallError::OnlyDocuments { example } if example == "Changes.md"),
            "{family:?}: {error:?}"
        );
    }
}

#[test]
fn manual_plan_accepts_an_in_tree_root_and_rejects_escape() {
    let temp = tempfile::tempdir().unwrap();
    let extracted = temp.path().join("extracted");
    write(
        &extracted,
        &[
            "Arbitrary/profile/content.bin",
            "docs/guide.pdf",
            "Thumbs.db",
        ],
    );
    write(temp.path(), &["outside/Outside.esp"]);
    let game = game(GameFamily::Bethesda);
    assert_eq!(
        analyze(&extracted, &game).unwrap(),
        Analysis::NeedsManual {
            tree: vec![
                "Arbitrary/profile/content.bin".into(),
                "docs/guide.pdf".into()
            ],
        }
    );
    assert_eq!(
        destinations(&plan_from_root(&extracted, Path::new("arbitrary"), &game)),
        ["profile/content.bin"]
    );
    assert!(
        plan_from_root(&extracted, Path::new("../outside"), &game)
            .files
            .is_empty()
    );
    assert!(
        plan_from_root(&extracted, &temp.path().join("outside"), &game)
            .files
            .is_empty()
    );
}

#[test]
fn apply_plan_publishes_files_and_reports_completion() {
    let temp = tempfile::tempdir().unwrap();
    let extracted = temp.path().join("extracted");
    write(&extracted, &["Data/Scripts/mod.pex", "Data/Mod.esp"]);
    let staging = temp.path().join("mods/mod");
    let events = Arc::new(Mutex::new(Vec::new()));
    let captured = events.clone();
    let progress: ProgressSink = Arc::new(move |event| captured.lock().unwrap().push(event));
    apply_plan(&plan(&extracted, GameFamily::Bethesda), &staging, progress).unwrap();
    assert_eq!(
        fs::read_to_string(staging.join("Scripts/mod.pex")).unwrap(),
        "Data/Scripts/mod.pex"
    );
    assert_eq!(events.lock().unwrap().last().unwrap().total, Some(2));
    assert_eq!(fs::read_dir(staging.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn apply_plan_rolls_back_and_preserves_populated_destination() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("source.txt");
    fs::write(&src, b"contents").unwrap();
    let stage = temp.path().join("stage");
    let mut plan = InstallPlan {
        target: DeployTarget::ModDir,
        files: vec![
            PlannedFile {
                src: src.clone(),
                dst: "data.txt".into(),
            },
            PlannedFile {
                src,
                dst: "dir/../../escape.txt".into(),
            },
        ],
    };
    assert!(matches!(
        apply_plan(&plan, &stage, noop_sink()),
        Err(InstallError::UnsafePath(_))
    ));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    plan.files.pop();
    write(&stage, &["existing.txt"]);
    assert!(matches!(
        apply_plan(&plan, &stage, noop_sink()),
        Err(InstallError::DestinationExists(_))
    ));
    assert_eq!(fs::read_dir(&stage).unwrap().count(), 1);
    assert!(stage.join("existing.txt").exists());
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
}

#[test]
fn apply_plan_publishes_into_an_empty_reserved_destination() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("source.txt");
    fs::write(&src, b"contents").unwrap();
    let stage = temp.path().join("stage");
    fs::create_dir(&stage).unwrap();
    let plan = InstallPlan {
        target: DeployTarget::ModDir,
        files: vec![PlannedFile {
            src,
            dst: "data.txt".into(),
        }],
    };
    apply_plan(&plan, &stage, noop_sink()).unwrap();
    assert_eq!(fs::read(stage.join("data.txt")).unwrap(), b"contents");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
}

fn kcd() -> GameDef {
    hearth_games::find_game(&GameId::new("kingdomcomedeliverance2")).unwrap()
}

fn kcd_manifest(id: &str, name: &str) -> String {
    format!(
        "<kcd_mod><info><name>{name}</name><modid>{id}</modid><version>1.0</version></info></kcd_mod>"
    )
}

fn kcd_plan(root: &Path) -> InstallPlan {
    let Analysis::Simple { plan } = analyze(root, &kcd()).unwrap() else {
        panic!("expected a Kingdom Come plan");
    };
    plan
}

fn kcd_manual(root: &Path) -> bool {
    matches!(analyze(root, &kcd()).unwrap(), Analysis::NeedsManual { .. })
}

#[test]
fn kingdom_come_keeps_a_localization_bundle_and_root_config_in_their_mounts() {
    let temp = tempfile::tempdir().unwrap();
    let bundle = temp.path().join("Download/Mods/Localization Addon");
    fs::create_dir_all(bundle.join("Localization")).unwrap();
    fs::write(bundle.join("mod.manifest"), kcd_manifest("_language__2", "Localization")).unwrap();
    fs::write(bundle.join("Localization/English_xml.pak"), b"pak").unwrap();
    fs::write(temp.path().join("Download/user.cfg"), b"config").unwrap();
    assert_eq!(
        destinations(&kcd_plan(temp.path())),
        ["Mods/language_2/Localization/English_xml.pak", "Mods/language_2/mod.manifest", "user.cfg"]
    );
}

#[test]
fn kingdom_come_ignores_an_order_file_shipped_with_a_mod() {
    let temp = tempfile::tempdir().unwrap();
    let mods = temp.path().join("Wrapper/Mods");
    fs::create_dir_all(mods.join("Example/Data")).unwrap();
    fs::write(mods.join("Example/mod.manifest"), kcd_manifest("example", "Example")).unwrap();
    fs::write(mods.join("Example/Data/example.pak"), b"pak").unwrap();
    fs::write(mods.join("mod_order.txt"), b"example").unwrap();
    assert_eq!(
        destinations(&kcd_plan(temp.path())),
        ["Mods/example/Data/example.pak", "Mods/example/mod.manifest"]
    );
}

#[test]
fn kingdom_come_routes_selected_fomod_files_once() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    fs::create_dir_all(base.join("fomod")).unwrap();
    fs::write(base.join("fomod/ModuleConfig.xml"), r#"<config><moduleName>Example</moduleName><requiredInstallFiles>
      <folder source="variant" destination="Mods/example"/>
      <file source="configuration.txt" destination="user.cfg"/>
    </requiredInstallFiles></config>"#).unwrap();
    fs::create_dir_all(base.join("variant/Data")).unwrap();
    fs::write(base.join("variant/mod.manifest"), kcd_manifest("example", "Example")).unwrap();
    fs::write(base.join("variant/Data/example.pak"), b"pak").unwrap();
    fs::write(base.join("configuration.txt"), b"config").unwrap();
    let config = hearth_install::fomod::parse(base).unwrap();
    let plan = hearth_install::fomod::resolve_for_game(&config, base, &Default::default(), &Default::default(), &kcd()).unwrap();
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert_eq!(destinations(&plan), ["Mods/example/Data/example.pak", "Mods/example/mod.manifest", "user.cfg"]);
}

#[test]
fn kingdom_come_fomod_destinations_are_relative_to_mods_like_vortex() {
    // Vortex's KCD2 mod path is <game>/Mods, so most FOMODs name the mod folder
    // directly. A manifest-less option still gets an id and a generated manifest.
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    fs::create_dir_all(base.join("fomod")).unwrap();
    fs::write(base.join("fomod/ModuleConfig.xml"), r#"<config><moduleName>Example</moduleName><requiredInstallFiles>
      <folder source="lite" destination="better_hud"/>
    </requiredInstallFiles></config>"#).unwrap();
    fs::create_dir_all(base.join("lite/Data")).unwrap();
    fs::write(base.join("lite/Data/better_hud.pak"), b"pak").unwrap();
    // A manifest for an option that was not picked must not be touched.
    fs::create_dir_all(base.join("better_hud")).unwrap();
    fs::write(base.join("better_hud/mod.manifest"), b"untouched").unwrap();
    let config = hearth_install::fomod::parse(base).unwrap();
    let plan = hearth_install::fomod::resolve_for_game(&config, base, &Default::default(), &Default::default(), &kcd()).unwrap();
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert_eq!(destinations(&plan), ["Mods/better_hud/Data/better_hud.pak", "Mods/better_hud/mod.manifest"]);
    assert_eq!(fs::read(base.join("better_hud/mod.manifest")).unwrap(), b"untouched");
}

#[test]
fn kingdom_come_fomod_with_loose_binaries_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    fs::create_dir_all(base.join("fomod")).unwrap();
    fs::write(base.join("fomod/ModuleConfig.xml"), r#"<config><moduleName>Example</moduleName><requiredInstallFiles>
      <file source="hook.dll" destination="hook.dll"/>
    </requiredInstallFiles></config>"#).unwrap();
    fs::write(base.join("hook.dll"), b"dll").unwrap();
    let config = hearth_install::fomod::parse(base).unwrap();
    let err = hearth_install::fomod::resolve_for_game(&config, base, &Default::default(), &Default::default(), &kcd()).unwrap_err();
    assert!(matches!(err, hearth_install::InstallError::UnsupportedFomodLayout), "{err:?}");
}

#[test]
fn kingdom_come_installs_a_manifest_mod_by_its_modid() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Wrapper/Cool Mod/Data/tourist.pak", "Wrapper/readme.txt"]);
    fs::write(
        temp.path().join("Wrapper/Cool Mod/mod.manifest"),
        kcd_manifest("tourist_mod", "Tourist"),
    )
    .unwrap();
    let plan = kcd_plan(temp.path());
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert_eq!(
        destinations(&plan),
        [
            "Mods/tourist_mod/Data/tourist.pak",
            "Mods/tourist_mod/mod.manifest",
        ]
    );
}

#[test]
fn kingdom_come_does_not_nest_an_archive_that_already_has_mods() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Mods/tourist_mod/Data/tourist.pak"]);
    fs::write(
        temp.path().join("Mods/tourist_mod/mod.manifest"),
        kcd_manifest("tourist_mod", "Tourist"),
    )
    .unwrap();
    assert_eq!(
        destinations(&kcd_plan(temp.path())),
        [
            "Mods/tourist_mod/Data/tourist.pak",
            "Mods/tourist_mod/mod.manifest",
        ]
    );
}

#[test]
fn kingdom_come_installs_two_mods_from_one_archive() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Alpha/Data/a.pak", "Beta/Data/b.pak"]);
    fs::write(temp.path().join("Alpha/mod.manifest"), kcd_manifest("alpha_mod", "Alpha")).unwrap();
    fs::write(temp.path().join("Beta/mod.manifest"), kcd_manifest("beta_mod", "Beta")).unwrap();
    assert_eq!(
        destinations(&kcd_plan(temp.path())),
        [
            "Mods/alpha_mod/Data/a.pak",
            "Mods/alpha_mod/mod.manifest",
            "Mods/beta_mod/Data/b.pak",
            "Mods/beta_mod/mod.manifest",
        ]
    );
}

#[test]
fn kingdom_come_wraps_a_loose_data_folder_and_keeps_a_broken_manifest() {
    let loose = tempfile::tempdir().unwrap();
    write(loose.path(), &["Data/loose.pak"]);
    let plan = kcd_plan(loose.path());
    assert_eq!(
        destinations(&plan),
        ["Mods/loose/Data/loose.pak", "Mods/loose/mod.manifest"]
    );
    let body = fs::read_to_string(loose.path().join("mod.manifest")).unwrap();
    assert!(body.contains("<modid>loose</modid>"));
    let staging = tempfile::tempdir().unwrap();
    apply_plan(&plan, staging.path(), noop_sink()).unwrap();
    assert_eq!(
        fs::read_to_string(staging.path().join("Mods/loose/Data/loose.pak")).unwrap(),
        "Data/loose.pak"
    );

    let broken = tempfile::tempdir().unwrap();
    write(broken.path(), &["Cool Mod/Data/a.pak"]);
    fs::write(broken.path().join("Cool Mod/mod.manifest"), "not a manifest").unwrap();
    let plan = kcd_plan(broken.path());
    assert_eq!(
        destinations(&plan),
        [
            "Mods/cool_mod/Data/a.pak",
            "Mods/cool_mod/mod.manifest",
        ]
    );
    assert_eq!(
        fs::read_to_string(broken.path().join("Cool Mod/mod.manifest")).unwrap(),
        "not a manifest"
    );
}

#[test]
fn kingdom_come_treats_mod_cfg_as_a_mod_and_lifts_user_cfg() {
    let cfg = tempfile::tempdir().unwrap();
    write(cfg.path(), &["Pack/mod.cfg", "Pack/Data/x.pak"]);
    let plan = kcd_plan(cfg.path());
    assert_eq!(
        destinations(&plan),
        [
            "Mods/pack/Data/x.pak",
            "Mods/pack/mod.cfg",
            "Mods/pack/mod.manifest",
        ]
    );

    let mixed = tempfile::tempdir().unwrap();
    write(mixed.path(), &["Tour/Data/a.pak", "Tour/user.cfg", "cover.png"]);
    fs::write(mixed.path().join("Tour/mod.manifest"), kcd_manifest("tour", "Tour")).unwrap();
    fs::write(mixed.path().join("Tour/user.cfg"), "sys_maxfps = 60\n").unwrap();
    let plan = kcd_plan(mixed.path());
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert_eq!(
        destinations(&plan),
        [
            "Mods/tour/Data/a.pak",
            "Mods/tour/mod.manifest",
            "user.cfg",
        ]
    );
    assert!(!plan.files.iter().any(|file| file.dst.contains("Mods/tour/user.cfg")));

    let only = tempfile::tempdir().unwrap();
    write(only.path(), &["user.cfg"]);
    assert_eq!(destinations(&kcd_plan(only.path())), ["user.cfg"]);
}

#[test]
fn kingdom_come_asks_for_a_folder_when_the_archive_is_ambiguous() {
    let dll = tempfile::tempdir().unwrap();
    write(dll.path(), &["MyMod/mod.manifest", "MyMod/Data/a.pak", "bin/native.dll"]);
    fs::write(dll.path().join("MyMod/mod.manifest"), kcd_manifest("my_mod", "My")).unwrap();
    assert!(kcd_manual(dll.path()));

    let twins = tempfile::tempdir().unwrap();
    write(twins.path(), &["Foo Bar/Data/a.pak", "foo_bar/Data/b.pak"]);
    assert!(kcd_manual(twins.path()));

    let cfgs = tempfile::tempdir().unwrap();
    write(cfgs.path(), &["user.cfg", "Extra/user.cfg"]);
    assert!(kcd_manual(cfgs.path()));

    let bare = tempfile::tempdir().unwrap();
    write(bare.path(), &["orphan.pak"]);
    assert!(kcd_manual(bare.path()));
}

fn utf16_le(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

#[test]
fn kingdom_come_reads_a_utf16_manifest_modid() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Wrapper/Data/a.pak"]);
    fs::write(temp.path().join("Wrapper/mod.manifest"), utf16_le(&kcd_manifest("real_mod", "Real Mod"))).unwrap();
    assert_eq!(
        destinations(&kcd_plan(temp.path())),
        ["Mods/real_mod/Data/a.pak", "Mods/real_mod/mod.manifest"]
    );
    let decoded = hearth_core::kcd::read_manifest(&temp.path().join("Wrapper/mod.manifest"));
    assert_eq!(decoded.as_ref().map(|info| info.id.as_str()), Some("real_mod"));
}

#[test]
fn kingdom_come_rewrites_modids_the_game_rejects() {
    for (raw, id) in [("../My Mod", "my_mod"), ("Town Square", "town_square"), ("město", "m_sto")] {
        let temp = tempfile::tempdir().unwrap();
        write(temp.path(), &["Wrapper/Data/a.pak"]);
        fs::write(temp.path().join("Wrapper/mod.manifest"), kcd_manifest(raw, "Display")).unwrap();
        let plan = kcd_plan(temp.path());
        let staging = tempfile::tempdir().unwrap();
        apply_plan(&plan, staging.path(), noop_sink()).unwrap();
        let manifest = staging.path().join(format!("Mods/{id}/mod.manifest"));
        let body = fs::read_to_string(&manifest).unwrap_or_else(|_| format!("missing {manifest:?}"));
        assert!(body.contains(&format!("<modid>{id}</modid>")), "{raw} staged as {body}");
        assert!(!body.contains(raw), "{raw} was left for the loader to ignore");
        let top: Vec<_> = fs::read_dir(staging.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(top, ["Mods"], "{raw} wrote outside Mods: {top:?}");
    }

    let named = tempfile::tempdir().unwrap();
    write(named.path(), &["Wrapper/Data/a.pak"]);
    fs::write(named.path().join("Wrapper/mod.manifest"), "<info><name>Town Square</name></info>").unwrap();
    let plan = kcd_plan(named.path());
    let staging = tempfile::tempdir().unwrap();
    apply_plan(&plan, staging.path(), noop_sink()).unwrap();
    let body = fs::read_to_string(staging.path().join("Mods/town_square/mod.manifest")).unwrap();
    assert!(body.contains("<modid>town_square</modid>"), "{body}");
}

#[test]
fn kingdom_come_still_opens_a_fomod() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["fomod/ModuleConfig.xml", "Data/a.pak"]);
    fs::write(
        temp.path().join("fomod/ModuleConfig.xml"),
        include_bytes!("fixtures/ModuleConfig.xml"),
    )
    .unwrap();
    assert!(matches!(analyze(temp.path(), &kcd()).unwrap(), Analysis::Fomod { .. }));
}

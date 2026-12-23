use hearth_core::{DeployTarget, GameId};
use hearth_install::{Analysis, InstallError, analyze, fomod, plan_from_root};
use std::{fs, path::Path};
const WORLD: &str = "monsterhunterworld";
const WEST: &str = "reddeadredemption2";
const BANNER: &str = "mountandblade2bannerlord";
const LETHAL: &str = "lethalcompany";
const RE4: &str = "residentevil42023";
const UNREAL: &str = "clairobscurexpedition33";

fn write(root: &Path, rel: &str, data: &str) {
    let file = root.join(rel);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, data).unwrap();
}

fn plan(id: &str, files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    for (path, content) in files {
        write(dir.path(), path, content);
    }
    let game = hearth_games::find_game(&GameId::new(id)).unwrap();
    let manual = plan_from_root(dir.path(), Path::new(""), &game);
    match analyze(dir.path(), &game).unwrap() {
        Analysis::Simple { plan } => {
            assert_eq!(plan, manual);
            assert_eq!(plan.target, DeployTarget::GameRoot);
            plan.files.into_iter().map(|f| f.dst).collect()
        }
        Analysis::NeedsManual { .. } => {
            assert!(manual.files.is_empty());
            vec![]
        }
        _ => panic!("unexpected wizard"),
    }
}

fn sorted(id: &str, files: &[(&str, &str)]) -> Vec<String> {
    let mut paths = plan(id, files);
    paths.sort_unstable();
    paths
}
#[test]
fn world_preserves_native_tree_and_refuses_partial_loader() {
    assert_eq!(
        plan(
            WORLD,
            &[("a/b/nativePC/pl/body.tex", ""), ("README.txt", "")]
        ),
        ["nativePC/pl/body.tex"]
    );
    for path in [
        "loader.dll",
        "dinput8.dll",
        "loader-config.json",
        "game.ini",
        "nativePC/Run.exe",
        "nativePC/nativePC/dup",
    ] {
        assert!(plan(WORLD, &[(path, "")]).is_empty(), "{path}");
    }
    assert!(plan(WORLD, &[("a/nativePC/a.tex", ""), ("b/nativePC/b.tex", "")]).is_empty());
    let files = [
        ("Loader/loader.dll", ""),
        ("Loader/loader-config.json", ""),
        ("Loader/dinput8.dll", ""),
        ("Loader/nativePC/plugins/a.dll", ""),
    ];
    assert_eq!(plan(WORLD, &files).len(), 4);
}
#[test]
fn only_named_reshade_presets_are_routed() {
    let text = "Techniques=Colour\nTechniqueSorting=Colour";
    assert_eq!(plan(WORLD, &[("Warm.ini", text)]), ["Warm.ini"]);
    assert!(plan(WORLD, &[("ReShade.ini", text)]).is_empty());
    assert!(plan(WORLD, &[("Warm.ini", "Techniques=X")]).is_empty());
}
#[test]
fn western_mods_and_loader_companions_stay_separate() {
    assert_eq!(
        plan(
            WEST,
            &[
                ("Pack/Horse/install.xml", ""),
                ("Pack/Horse/stream/a.ytd", "")
            ]
        ),
        ["lml/Horse/install.xml", "lml/Horse/stream/a.ytd"]
    );
    assert_eq!(
        plan(WEST, &[("bin/Map.asi", ""), ("bin/Map.ini", "")]),
        ["Map.asi", "Map.ini"]
    );
    assert_eq!(
        plan(WEST, &[("ScriptHookRDR2.dll", ""), ("dinput8.dll", "")]).len(),
        2
    );
    assert_eq!(
        plan(
            WEST,
            &[
                ("ModLoader/vfs.asi", ""),
                ("ModLoader/ModManager.Core.dll", "")
            ]
        )
        .len(),
        2
    );
    for path in [
        "lml/mods.xml",
        "unrelated.ini",
        "PlayRDR2.exe",
        "version.dll",
        "dinput8.dll",
        "NLog.dll",
    ] {
        assert!(plan(WEST, &[(path, "")]).is_empty(), "{path}");
    }
}
#[test]
fn module_boundaries_and_official_modules_are_protected() {
    let xml = r#"<Module><Id value="Example"/></Module>"#;
    assert_eq!(
        plan(BANNER, &[("SubModule.xml", xml)]),
        ["Modules/Example/SubModule.xml"]
    );
    assert_eq!(
        plan(BANNER, &[("Pack/Folder/SubModule.xml", xml)]),
        ["Modules/Folder/SubModule.xml"]
    );
    assert_eq!(
        plan(
            BANNER,
            &[
                ("Modules/Folder/SubModule.xml", xml),
                ("Modules/Folder/bin/file.dll", "")
            ]
        )
        .len(),
        2
    );
    for path in [
        "Modules/Native/SubModule.xml",
        "Sandbox/SubModule.xml",
        "Modules/StoryMode/SubModule.xml",
    ] {
        assert!(plan(BANNER, &[(path, xml)]).is_empty());
    }
    assert!(
        plan(
            BANNER,
            &[("SubModule.xml", r#"<Module><Id value="Native"/></Module>"#)]
        )
        .is_empty()
    );
    assert!(
        plan(
            BANNER,
            &[
                ("Modules/Folder/SubModule.xml", xml),
                ("Modules/Other/bin/file.dll", "")
            ]
        )
        .is_empty()
    );
}
#[test]
fn community_plugins_use_the_same_manual_and_automatic_rules() {
    assert_eq!(
        plan("lethalcompany", &[("plugins/Test.dll", "")]),
        ["BepInEx/plugins/Test.dll"]
    );
    assert!(plan("lethalcompany", &[("a/X.dll", ""), ("b/x.dll", "")]).is_empty());
    assert!(plan("lethalcompany", &[("game.exe", "")]).is_empty());
    assert!(plan("lethalcompany", &[("BepInEx/core/BepInEx.dll", "")]).is_empty());
}
#[test]
fn community_catalog_routes_each_supported_plugin_shape() {
    use hearth_core::install_rules::Framework;
    let mut counts = [0; 7];
    for game in hearth_games::builtin_games()
        .into_iter()
        .filter(|g| g.support == hearth_core::GameSupport::Community)
    {
        let id = game.id.as_str();
        let rules = &game.install_rules.rules;
        if let hearth_core::install_rules::RuleMatch::UnrealPak { io_store } = rules[0].matcher {
            let dir = &game.required_files[0];
            let project = dir.strip_suffix("/Content/Paks").unwrap();
            let folder = match id {
                "borderlands4"
                | "warhammer40000boltgun"
                | "dragonquest1and2hd2dremake"
                | "ofashandsteel" => dir.clone(),
                _ => format!("{dir}/~mods"),
            };
            assert_eq!(
                plan(id, &[("Pack/Tool.pak", "")]),
                [format!("{folder}/Tool.pak")],
                "{id}"
            );
            counts[4] += 1;
            let trio = plan(
                id,
                &[("Tool.pak", ""), ("Tool.ucas", ""), ("Tool.utoc", "")],
            );
            if io_store {
                assert_eq!(trio.len(), 3, "{id}");
                assert!(
                    trio.iter()
                        .all(|path| path.starts_with(&format!("{folder}/Tool.")))
                );
                counts[5] += 1;
            } else {
                assert!(trio.is_empty(), "{id}");
            }
            let scripts = plan(id, &[("Mods/Tool/Scripts/main.lua", "")]);
            if matches!(id, "tekken8" | "fantasylifeithegirlwhostealstime") {
                assert!(scripts.is_empty(), "{id}");
            } else {
                assert_eq!(
                    scripts,
                    [format!(
                        "{project}/Binaries/Win64/ue4ss/Mods/Tool/Scripts/main.lua"
                    )],
                    "{id}"
                );
                counts[6] += 1;
            }
            continue;
        }
        match rules.as_slice() {
            [single] => {
                let (index, src, expected) = match single.framework {
                    Some(Framework::BepInEx) => (0, "Tool.dll", "BepInEx/plugins/Tool.dll"),
                    Some(Framework::MelonLoader) => (1, "Tool.dll", "Mods/Tool.dll"),
                    Some(Framework::REFramework) => (2, "Tool.lua", "reframework/autorun/Tool.lua"),
                    other => panic!("missing archive fixture for {other:?}"),
                };
                assert_eq!(plan(id, &[(src, "")]), [expected], "{id}");
                counts[index] += 1;
            }
            [_, _] => {
                for path in ["Mods/Tool.dll", "BepInEx/plugins/Tool/Tool.dll"] {
                    assert_eq!(plan(id, &[(path, "")]), [path], "{id}");
                }
                assert!(plan(id, &[("Tool.dll", "")]).is_empty(), "{id}");
                counts[3] += 1;
            }
            _ => panic!("missing archive fixture for {id}"),
        }
    }
    assert_eq!(counts, [34, 8, 14, 7, 87, 64, 85]);
}

#[test]
fn unity_alternatives_require_one_explicit_loader() {
    assert_eq!(
        plan("schedule1", &[("mods/Tool.DLL", "")]),
        ["Mods/Tool.DLL"]
    );
    for path in [
        "Mods.txt/Test.dll",
        "Mods/Test.lua",
        "BepInEx/core/Foo.dll",
        "BepInEx/pluginsX/Foo.dll",
    ] {
        assert!(plan("schedule1", &[(path, "")]).is_empty());
    }
    assert!(
        plan(
            "schedule1",
            &[("Mods/Test.dll", ""), ("BepInEx/plugins/Test.dll", "")]
        )
        .is_empty()
    );
}

#[test]
fn alternatives_stay_separate_and_manual_selection_is_scoped() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "Blue/nativePC/pl/body.tex", "blue");
    write(dir.path(), "Red/nativePC/pl/body.tex", "red");
    let game = hearth_games::find_game(&GameId::new(WORLD)).unwrap();
    assert!(matches!(
        analyze(dir.path(), &game).unwrap(),
        Analysis::NeedsManual { .. }
    ));
    let selected = plan_from_root(dir.path(), Path::new("Blue"), &game);
    assert_eq!(selected.files.len(), 1);
    assert_eq!(selected.files[0].dst, "nativePC/pl/body.tex");
    assert_eq!(fs::read_to_string(&selected.files[0].src).unwrap(), "blue");
}

#[test]
fn protected_files_are_refused_even_in_mixed_packages() {
    assert!(plan(WEST, &[("lml/install.xml", ""), ("lml/mods.xml", "")]).is_empty());
    assert!(
        plan(
            WORLD,
            &[("graphics_option.ini", "Techniques=X\nTechniqueSorting=X")]
        )
        .is_empty()
    );
    let xml = r#"<Module><Id value="Example"/></Module>"#;
    assert!(
        plan(
            BANNER,
            &[("One/SubModule.xml", xml), ("Two/SubModule.xml", xml)]
        )
        .is_empty()
    );
}

#[test]
fn files_that_only_describe_a_package_are_left_out() {
    let xml = r#"<Module><Id value="Example"/></Module>"#;
    for extra in [
        "cover.jpeg",
        "Pack/modinfo.ini",
        "Pack/preview.png",
        "Pack/Read me first.html",
        "Pack/Mod page.url",
        "Pack/LICENSE",
        "Pack/Screenshots/1.JPG",
        "Pack/Docs/en/Guide.pdf",
    ] {
        assert_eq!(
            plan(WORLD, &[("Pack/nativePC/pl/body.tex", ""), (extra, "")]),
            ["nativePC/pl/body.tex"],
            "{extra}"
        );
        assert_eq!(
            plan(WEST, &[("Pack/Horse/install.xml", ""), (extra, "")]),
            ["lml/Horse/install.xml"],
            "{extra}"
        );
        assert_eq!(
            plan(BANNER, &[("Pack/Folder/SubModule.xml", xml), (extra, "")]),
            ["Modules/Folder/SubModule.xml"],
            "{extra}"
        );
    }
    // These sit beside the modules and belong to none of them.
    for extra in ["Modules/readme.html", "Modules/cover.png", "Modules/Screens/1.png"] {
        assert_eq!(
            plan(BANNER, &[("Modules/Folder/SubModule.xml", xml), (extra, "")]),
            ["Modules/Folder/SubModule.xml"],
            "{extra}"
        );
    }
}

#[test]
fn a_mods_own_pictures_stay_with_it() {
    let xml = r#"<Module><Id value="Example"/></Module>"#;
    for (id, files) in [
        (WORLD, vec!["nativePC/ui/icon.png"]),
        (WEST, vec!["lml/Horse/install.xml", "lml/Horse/preview.png"]),
        // An ASI script can load pictures from beside it or from its own folder.
        (WEST, vec!["Map.asi", "Map.png", "Map/pin.png"]),
        (BANNER, vec!["Modules/Folder/GUI/icon.png", "Modules/Folder/SubModule.xml"]),
    ] {
        let named: Vec<_> = files
            .iter()
            .map(|path| (*path, if path.ends_with("SubModule.xml") { xml } else { "" }))
            .collect();
        assert_eq!(sorted(id, &named), files, "{id}");
    }
    assert_eq!(
        sorted(BANNER, &[("SubModule.xml", xml), ("cover.png", ""), ("GUI/icon.png", "")]),
        [
            "Modules/Example/GUI/icon.png",
            "Modules/Example/SubModule.xml",
            "Modules/Example/cover.png"
        ]
    );
}

#[test]
fn loaders_and_presets_ignore_pictures_but_not_textures() {
    assert_eq!(
        sorted(WEST, &[("ScriptHookRDR2.dll", ""), ("dinput8.dll", ""), ("logo.png", "")]),
        ["ScriptHookRDR2.dll", "dinput8.dll"]
    );
    let loader = [
        ("loader.dll", ""),
        ("loader-config.json", ""),
        ("dinput8.dll", ""),
        ("logo.png", ""),
    ];
    assert_eq!(plan(WORLD, &loader).len(), 3);
    let text = "Techniques=Film\nTechniqueSorting=Film\nPreprocessorDefinitions=TEX=\"Paper.png\"";
    for picture in ["before.jpg", "Absolute Warmth.png"] {
        assert_eq!(plan(WORLD, &[("Warm.ini", text), (picture, "")]), ["Warm.ini"], "{picture}");
    }
    // Textures go in ReShade's own folder, which Hearth can't know.
    for texture in ["paper.PNG", "Warm LUT.png", "MultiLut_2.png", "Textures/before.jpg"] {
        assert!(plan(WORLD, &[("Warm.ini", text), (texture, "")]).is_empty(), "{texture}");
    }
}

#[test]
fn unknown_files_beside_a_mod_still_need_a_choice() {
    let xml = r#"<Module><Id value="Example"/></Module>"#;
    for extra in ["Pack/settings.cfg", "Pack/Tools/setup.exe", "Pack/New/body.dds", "Pack/Map.ini"] {
        for (id, path) in [
            (WORLD, "Pack/nativePC/pl/body.tex"),
            (WEST, "Pack/Horse/install.xml"),
            (BANNER, "Pack/Folder/SubModule.xml"),
        ] {
            assert!(plan(id, &[(path, xml), (extra, "")]).is_empty(), "{id} {extra}");
        }
    }
}

#[test]
fn community_packages_can_describe_themselves() {
    // Thunderstore adds these to every package.
    for top in ["", "Author-Tool-1.0.0/"] {
        let names = ["manifest.json", "icon.png", "README.md", "CHANGELOG.md", "Tool.dll"]
            .map(|name| format!("{top}{name}"));
        let files: Vec<_> = names.iter().map(|name| (name.as_str(), "")).collect();
        assert_eq!(plan(LETHAL, &files), ["BepInEx/plugins/Tool.dll"], "{top}");
    }
    for extra in ["preview.png", "Pack/preview.png", "Pack/Install.html", "Pack/Notes.txt"] {
        assert_eq!(
            plan(LETHAL, &[("Pack/BepInEx/plugins/Tool.dll", ""), (extra, "")]),
            ["BepInEx/plugins/Tool.dll"],
            "{extra}"
        );
    }
    assert_eq!(plan("schedule1", &[("Mods/Tool.dll", ""), ("cover.jpg", "")]), ["Mods/Tool.dll"]);
    // Most Resident Evil mods are packed for Fluffy Mod Manager.
    assert_eq!(
        plan(
            RE4,
            &[
                ("Pack/modinfo.ini", ""),
                ("Pack/screenshot.png", ""),
                ("Pack/reframework/autorun/Tool.lua", "")
            ]
        ),
        ["reframework/autorun/Tool.lua"]
    );
    assert_eq!(
        plan(
            UNREAL,
            &[
                ("Pack/Tool.pak", ""),
                ("Pack/Tool.png", ""),
                ("Pack/How to install.txt", ""),
                ("Pack/Screens/1.jpg", "")
            ]
        ),
        ["Sandfall/Content/Paks/~mods/Tool.pak"]
    );
}

#[test]
fn community_files_a_mod_might_read_still_need_a_choice() {
    for extra in [
        "icon.png",
        "words.txt",
        "manifest.json",
        "Assets/icon.png",
        "BepInEx/icon.png",
        "BepInEx/config/Tool.cfg",
    ] {
        assert!(plan(LETHAL, &[("Tool.dll", ""), (extra, "")]).is_empty(), "{extra}");
    }
    assert!(plan(LETHAL, &[("BepInEx/plugins/Tool.dll", ""), ("BepInEx/plugins/Tool/icon.png", "")]).is_empty());
    for extra in ["Engine.ini", "Tool.bk2", "Mods/mods.txt"] {
        assert!(plan(UNREAL, &[("Tool.pak", ""), (extra, "")]).is_empty(), "{extra}");
    }
    let scripts = "Sandfall/Binaries/Win64/ue4ss/Mods/Tool";
    assert_eq!(
        sorted(
            UNREAL,
            &[
                ("Mods/Tool/Scripts/main.lua", ""),
                ("Mods/Tool/enabled.txt", ""),
                ("Mods/Tool/icon.png", ""),
                ("cover.png", "")
            ]
        ),
        ["Scripts/main.lua", "enabled.txt", "icon.png"].map(|path| format!("{scripts}/{path}"))
    );
}

#[test]
fn fomod_cannot_bypass_root_restrictions() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "fomod/ModuleConfig.xml",
        r#"<config><moduleName>Example</moduleName><requiredInstallFiles><file source="a.dat" destination="RDR2.exe"/></requiredInstallFiles></config>"#,
    );
    write(dir.path(), "a.dat", "test");
    for id in [WORLD, WEST, BANNER, "lethalcompany"] {
        let game = hearth_games::find_game(&GameId::new(id)).unwrap();
        let Analysis::Fomod { config, base } = analyze(dir.path(), &game).unwrap() else {
            panic!()
        };
        assert!(matches!(
            fomod::resolve_for_game(
                &config,
                &base,
                &Default::default(),
                &Default::default(),
                &game
            ),
            Err(InstallError::UnsupportedFomodLayout)
        ));
    }
}

#[test]
fn preserve_loader_trees_without_mixing_alternatives() {
    for (id, paths) in [
        (LETHAL, ["BepInEx/config/Tool.cfg", "BepInEx/plugins/Tool/Library.dll", "BepInEx/plugins/Tool/Main.dll"]),
        ("schedule1", ["Mods/Tool.dll", "UserData/Tool.json", "UserLibs/Library.dll"]),
        (RE4, ["natives/stm/player.mesh.123", "reframework/data/tool.json", "reframework/plugins/Tool.dll"]),
    ] {
        let wrapped = paths.map(|path| format!("Pack/{path}"));
        assert_eq!(sorted(id, &wrapped.each_ref().map(|path| (path.as_str(), ""))), paths);
    }
    for path in ["BepInEx/core/other.dll", "Mods/Other.dll", "BepInEx/config/bad.dll", "BepInEx/config/BepInEx.cfg"] {
        assert!(plan(LETHAL, &[("BepInEx/plugins/Tool.dll", ""), (path, "")]).is_empty());
    }
    for invalid in ["natives/stm/game.pak", "natives/stm/setup.lnk", "natives/x64/Tool.dll"] {
        assert!(plan(RE4, &[(invalid, "")]).is_empty());
    }
    assert_eq!(plan(UNREAL, &[("Pack/LogicMods/Tool.pak", "")]), ["Sandfall/Content/Paks/LogicMods/Tool.pak"]);
}

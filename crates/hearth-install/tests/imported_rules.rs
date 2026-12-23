use hearth_core::install_rules::{
    InstallLocation, InstallRule, RuleMatch, RuleTarget, StripFolders,
};
use hearth_core::{DeployTarget, GameDef, GameId, noop_sink};
use hearth_install::{Analysis, InstallError, analyze, extract_for_game};
use std::fs;
use std::io::Write;
use std::sync::atomic::AtomicBool;
use tempfile::TempDir;

fn game(id: &str) -> GameDef {
    hearth_games::find_game(&GameId::new(id)).unwrap()
}

fn rule(priority: u32, matcher: RuleMatch, path: &str, strip: StripFolders) -> InstallRule {
    InstallRule {
        priority,
        matcher,
        target: RuleTarget::Fixed(InstallLocation {
            base: DeployTarget::GameRoot,
            path: path.into(),
        }),
        strip,
        framework: None,
    }
}

fn extract_fixture(game: &GameDef, entries: &[&str]) -> (TempDir, Analysis) {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("fixture.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for entry in entries {
        zip.start_file(*entry, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"mod fixture").unwrap();
    }
    zip.finish().unwrap();
    let extracted = temp.path().join("extracted");
    extract_for_game(
        &archive,
        &extracted,
        noop_sink(),
        &AtomicBool::new(false),
        game,
    )
    .unwrap();
    let analysis = analyze(&extracted, game).unwrap();
    (temp, analysis)
}

#[test]
fn imported_archive_survey() {
    for (id, entries, wanted) in [
        (
            "teamfortress2",
            &["wrap/Map.VPK", "README.md"][..],
            &["tf/custom/Map.VPK"][..],
        ),
        (
            "elex",
            &["wrap/example.pak"][..],
            &["data/packed/example.pak"][..],
        ),
        (
            "potionpermit",
            &["Plugin.dll"][..],
            &["BepInEx/plugins/Plugin.dll"][..],
        ),
        (
            "godsworn",
            &["plugins/cool/Extra.dll"][..],
            &["BepInEx/plugins/cool/Extra.dll"][..],
        ),
        (
            "lumaisland",
            &["winhttp.dll", "BepInEx/core/BepInEx.dll"][..],
            &["BepInEx/core/BepInEx.dll", "winhttp.dll"][..],
        ),
        (
            "witcher2",
            &["NewQuest/cook.hash", "NewQuest/pack0.dzip"][..],
            &[
                "UserContent/NewQuest/cook.hash",
                "UserContent/NewQuest/pack0.dzip",
            ][..],
        ),
    ] {
        let (_temp, analysis) = extract_fixture(&game(id), entries);
        let Analysis::Simple { plan } = analysis else {
            panic!("{id}: {analysis:?}")
        };
        assert_eq!(plan.target, DeployTarget::GameRoot, "{id}");
        assert_eq!(
            plan.files
                .iter()
                .map(|file| file.dst.as_str())
                .collect::<Vec<_>>(),
            wanted,
            "{id}"
        );
    }
}

#[test]
fn combined_unreal_archive_keeps_the_script_tree_beside_the_shipping_binary() {
    let game = game("clairobscurexpedition33");
    let (_temp, analysis) = extract_fixture(
        &game,
        &["Pack/Appearance.pak", "Mods/Tool/Scripts/main.lua"],
    );
    let Analysis::Simple { plan } = analysis else {
        panic!("{analysis:?}")
    };
    let mut paths: Vec<_> = plan.files.iter().map(|f| f.dst.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(paths, [
        "Sandfall/Binaries/Win64/ue4ss/Mods/Tool/Scripts/main.lua",
        "Sandfall/Content/Paks/~mods/Appearance.pak",
    ]);
    for entries in [
        ["Mods/Tool/ambiguous.pak", "Example.pak"],
        ["Example.pak", "Example.ucas"],
        ["Mods/Tool/Scripts/main.lua", "Mods/mods.txt"],
    ] {
        let (_temp, analysis) = extract_fixture(&game, &entries);
        assert!(matches!(analysis, Analysis::NeedsManual { .. }));
    }
}

#[test]
fn unreal_containers_must_be_complete_in_one_folder() {
    let game = game("clairobscurexpedition33");
    let (_temp, analysis) = extract_fixture(&game, &["A/Tool.PAK", "A/Tool.ucas", "A/Tool.UTOC"]);
    let Analysis::Simple { plan } = analysis else { panic!("{analysis:?}") };
    assert_eq!(plan.files.len(), 3);
    for entries in [
        &["Tool.ucas", "Tool.utoc"][..],
        &["Tool.pak", "Tool.ucas", "Other.utoc"],
        &["A/Tool.pak", "B/Tool.ucas", "B/Tool.utoc"],
        &["Tool.pak", "Tool.utoc"],
        &["LogicMods/Options/Tool.pak"],
        &["A/Tool.pak", "B/tool.PAK"],
    ] {
        let (_temp, analysis) = extract_fixture(&game, entries);
        assert!(matches!(analysis, Analysis::NeedsManual { .. }), "{entries:?}");
    }
}

#[test]
fn all_generated_rules_use_safe_paths() {
    let extracted = tempfile::tempdir().unwrap();
    for game in hearth_games::builtin_games() {
        if !game.install_rules.rules.is_empty() {
            // The rules are checked before the contents, so an empty folder
            // reaches the empty-archive message only when every rule is safe.
            assert!(matches!(
                analyze(extracted.path(), &game),
                Err(hearth_install::InstallError::EmptyArchive)
            ));
        }
    }
}

#[test]
fn precedence_ambiguity_and_stripping() {
    let mut game = game("elex");
    let marker = rule(
        10,
        RuleMatch::MarkerFile("mod.json".into()),
        "mods",
        StripFolders::MarkerParent,
    );
    let rooted = rule(
        20,
        RuleMatch::Extension("dll".into()),
        "",
        StripFolders::UpTo("plugins".into()),
    );
    game.install_rules.rules = vec![rooted, marker];
    let entries = ["wrapper/mod.json", "wrapper/plugins/cool.dll"];
    let (temp, analysis) = extract_fixture(&game, &entries);
    let Analysis::Simple { plan } = analysis else {
        panic!("{analysis:?}")
    };
    assert_eq!(plan.files[1].dst, "mods/plugins/cool.dll");

    game.install_rules.rules[0].priority = 10;
    let extracted = temp.path().join("extracted");
    assert!(matches!(
        analyze(&extracted, &game).unwrap(),
        Analysis::NeedsManual { .. }
    ));
    game.install_rules.rules.truncate(1);
    let (_temp, analysis) = extract_fixture(&game, &["one/wrapper/plugins/cool.dll"]);
    let Analysis::Simple { plan } = analysis else {
        panic!("{analysis:?}")
    };
    assert_eq!(plan.files[0].dst, "plugins/cool.dll");
}

#[test]
fn unknown_payload_and_collisions_need_manual_placement() {
    let game = game("elex");
    for entries in [
        &["file.bin"][..],
        &["one/file.pak", "two/FILE.PAK"][..],
        &["file.pak", "asset.txt"][..],
    ] {
        let (_temp, analysis) = extract_fixture(&game, entries);
        assert!(matches!(analysis, Analysis::NeedsManual { .. }));
    }
}

#[test]
fn rejects_unsafe_rule_paths() {
    let mut game = game("elex");
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("example.pak"), []).unwrap();
    for path in [
        "../outside",
        "C:/outside",
        "C:outside",
        "/outside",
        "folder/../outside",
        "NUL",
    ] {
        game.install_rules.rules = vec![rule(
            5,
            RuleMatch::Extension("pak".into()),
            path,
            StripFolders::None,
        )];
        assert!(
            matches!(analyze(dir.path(), &game), Err(InstallError::UnsafePath(_))),
            "{path}"
        );
    }
    game.install_rules.rules[0] = rule(
        5,
        RuleMatch::Extension("pak".into()),
        "mods",
        StripFolders::Through("../outside".into()),
    );
    assert!(matches!(
        analyze(dir.path(), &game),
        Err(InstallError::UnsafePath(_))
    ));
}

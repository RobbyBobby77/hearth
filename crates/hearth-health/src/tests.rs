use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use hearth_core::{GameId, StoreIds};

use super::*;

pub(super) fn game(id: &str) -> GameDef {
    let (name, nexus_domain, executable, extender) = match id {
        "skyrimse" => (
            "Skyrim Special Edition",
            "skyrimspecialedition",
            "SkyrimSE.exe",
            "skse64_loader.exe",
        ),
        "fallout4" => ("Fallout 4", "fallout4", "Fallout4.exe", "f4se_loader.exe"),
        "fallout3" => ("Fallout 3", "fallout3", "Fallout3.exe", "fose_loader.exe"),
        "oblivion" => ("Oblivion", "oblivion", "Oblivion.exe", "obse_loader.exe"),
        "starfield" => ("Starfield", "starfield", "Starfield.exe", "sfse_loader.exe"),
        "skyrim" => ("Skyrim", "skyrim", "TESV.exe", "skse_loader.exe"),
        "stardewvalley" => (
            "Stardew Valley",
            "stardewvalley",
            "Stardew Valley.exe",
            "StardewModdingAPI.exe",
        ),
        "falloutnv" => (
            "Fallout: New Vegas",
            "newvegas",
            "FalloutNV.exe",
            "nvse_loader.exe",
        ),
        _ => unreachable!("unknown test game"),
    };
    GameDef {
        id: GameId::new(id),
        name: name.into(),
        nexus_domain: nexus_domain.into(),
        family: if id == "stardewvalley" {
            GameFamily::Generic
        } else {
            GameFamily::Bethesda
        },
        support: hearth_core::GameSupport::Full,
        store_ids: StoreIds::default(),
        executable: executable.into(),
        required_files: vec![],
        mod_dir: if id == "stardewvalley" {
            "Mods".into()
        } else {
            "Data".into()
        },
        install_rules: Default::default(),
        script_extender: Some(extender.into()),
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

#[test]
fn fallout_3_fose_plugins_link_to_fose_until_the_loader_is_present() {
    let fixture = Fixture::new("fallout3");
    write(&fixture.staging, "FOSE/Plugins/CommandExtender.dll", []);
    let issues = check_mod(&fixture.check_mod());
    let issue = issues
        .iter()
        .find(|issue| issue.code == "script-extender-missing")
        .unwrap();
    assert!(
        matches!(&issue.fix, Some(Fix::OpenNexusMod { domain, mod_id: 8606, .. }) if domain == "fallout3")
    );
    write(&fixture.game_root, "fose_loader.exe", []);
    assert!(
        !check_mod(&fixture.check_mod())
            .iter()
            .any(|issue| issue.code == "script-extender-missing")
    );
}

#[test]
fn stardew_checks_content_pack_parents_and_required_dependencies() {
    let fixture = Fixture::new("stardewvalley");
    write(
        &fixture.staging,
        "[CP] Example/manifest.json",
        r#"{
        // This pack has an optional feature and a required content API.
        "UniqueID": "Author.Example",
        "Name": "Example Pack",
        "ContentPackFor": {"UniqueID": "Pathoschild.ContentPatcher"},
        "Dependencies": [
            {"UniqueID": "Example.Optional", "IsRequired": false},
            {"UniqueID": "Example.Required"},
        ],
    }"#,
    );
    write(
        &fixture.game_root,
        "Mods/Required/manifest.json",
        r#"{"UniqueID": "example.required"}"#,
    );
    let issues = check_mod(&fixture.check_mod());
    for id in [2400, 1915] {
        assert!(issues.iter().any(|i| matches!(&i.fix, Some(Fix::OpenNexusMod { domain, mod_id, .. }) if domain == "stardewvalley" && *mod_id == id)));
    }
    assert_eq!(issues.len(), 2);
    write(&fixture.game_root, "StardewModdingAPI.exe", "smapi");
    write(
        &fixture.game_root,
        "Mods/ContentPatcher/manifest.json",
        r#"{"UniqueID": "Pathoschild.ContentPatcher"}"#,
    );
    assert!(check_mod(&fixture.check_mod()).is_empty());
    let input = ModCheck {
        store: GameStore::Xbox,
        ..fixture.check_mod()
    };
    assert_eq!(codes(&check_mod(&input)), ["smapi-xbox-setup"]);
    write(&fixture.game_root, "Stardew Valley.exe", "smapi");
    assert!(check_mod(&input).is_empty());
}

#[test]
fn sims_health_respects_resource_cfg_and_game_options() {
    let mut fixture = Fixture::new("skyrimse");
    fixture.game.id = GameId::new("thesims4");
    fixture.game.family = GameFamily::Sims4;
    let user_data = fixture
        ._temp
        .path()
        .join("Documents/Electronic Arts/The Sims 4");
    let mods = user_data.join("Mods");
    write(&fixture.staging, "Author/Outfit.package", []);
    write(&fixture.staging, "Author/Tools.ts4script", []);
    write(
        &user_data,
        "Options.ini",
        "[options]\nmodsdisabled = 1\nscriptmodsenabled = 0",
    );
    write(&mods, "Resource.cfg", "Priority 500\nPackedFile *.package");
    let input = ModCheck {
        external_mods: Some(&mods),
        ..fixture.check_mod()
    };
    let issues = check_mod(&input);
    for code in [
        "sims-mods-disabled",
        "sims-scripts-disabled",
        "sims-package-outside-resource-cfg",
    ] {
        assert!(issues.iter().any(|issue| issue.code == code));
    }
    write(
        &user_data,
        "Options.ini",
        "[options]\nmodsdisabled = 0\nscriptmodsenabled = 1",
    );
    write(
        &mods,
        "Resource.cfg",
        "Priority 500\nPackedFile */*.package",
    );
    assert!(check_mod(&input).is_empty());
}

#[test]
fn oblivion_steam_loader_satisfies_the_extender_check() {
    let fixture = Fixture::new("oblivion");
    write(&fixture.staging, "OBSE/Plugins/SkyBSA.dll", []);
    assert!(
        check_mod(&fixture.check_mod())
            .iter()
            .any(|i| matches!(&i.fix, Some(Fix::OpenNexusMod { mod_id: 37952, .. })))
    );
    write(&fixture.game_root, "obse_steam_loader.dll", []);
    assert!(
        !check_mod(&fixture.check_mod())
            .iter()
            .any(|i| i.code == "script-extender-missing")
    );
}

#[test]
fn starfield_sfse_links_depend_on_the_store() {
    let fixture = Fixture::new("starfield");
    write(&fixture.staging, "SFSE/Plugins/NeedsSFSE.dll", []);
    let issues = check_mod(&fixture.check_mod());
    for id in [106, 3256] {
        assert!(issues.iter().any(|i| matches!(&i.fix, Some(Fix::OpenNexusMod { domain, mod_id, .. }) if domain == "starfield" && *mod_id == id)));
    }
    let input = ModCheck {
        store: GameStore::Xbox,
        ..fixture.check_mod()
    };
    assert_eq!(codes(&check_mod(&input)), ["sfse-unsupported-store"]);
}

#[test]
fn classic_skyui_links_to_original_skse() {
    let fixture = Fixture::new("skyrim");
    write(&fixture.staging, "SkyUI.esp", []);
    assert!(check_mod(&fixture.check_mod()).iter().any(|i| matches!(&i.fix, Some(Fix::OpenNexusMod { domain, mod_id: 100216, .. }) if domain == "skyrim")));
}

struct Fixture {
    _temp: tempfile::TempDir,
    game: GameDef,
    game_root: PathBuf,
    staging: PathBuf,
}

#[test]
fn imported_bepinex_plugins_warn_until_a_core_file_is_present() {
    use hearth_core::install_rules::{Framework, InstallLocation, InstallRule, RuleMatch, RuleTarget, StripFolders};

    let mut fixture = Fixture::new("stardewvalley");
    fixture.game.id = GameId::new("test-bepinex");
    fixture.game.support = hearth_core::GameSupport::Basic;
    fixture.game.mod_dir = "BepInEx/plugins".into();
    fixture.game.install_rules.rules = vec![InstallRule {
        priority: 10,
        matcher: RuleMatch::Extension("dll".into()),
        target: RuleTarget::Fixed(InstallLocation { base: DeployTarget::ModDir, path: ".".into() }),
        strip: StripFolders::None,
        framework: Some(Framework::BepInEx),
    }];
    let mut check = fixture.check_mod();
    check.target = DeployTarget::GameRoot;
    write(&fixture.staging, "BepInEx/plugins/Example.dll", []);
    assert!(check_mod(&check).iter().any(|issue| issue.title == "This mod needs BepInEx"
        && matches!(&issue.fix, Some(Fix::OpenUrl { url }) if url.starts_with("https://docs.bepinex.dev/"))));
    write(&fixture.game_root, "winhttp.dll", []);
    assert_eq!(check_mod(&check).len(), 1);
    write(&fixture.game_root, "BepInEx/core/BepInEx.Core.dll", []);
    assert!(check_mod(&check).is_empty());
}

#[test]
fn community_frameworks_cover_native_plugins_and_blueprints() {
    for (id, path, code) in [
        ("residentevil42023", "natives/stm/player.mesh.123", "missing-reframework"),
        ("residentevil42023", "reframework/plugins/Tool.dll", "missing-reframework"),
        ("clairobscurexpedition33", "Sandfall/Content/Paks/LogicMods/Tool.pak", "missing-blueprint-loader"),
    ] {
        use hearth_core::install_rules::{Framework, InstallLocation, InstallRule, RuleMatch, RuleTarget, StripFolders};
        let mut fixture = Fixture::new("stardewvalley");
        fixture.game.id = GameId::new(id);
        fixture.game.support = GameSupport::Community;
        fixture.game.required_files = vec!["Sandfall/Content/Paks".into()];
        let (framework, folder) = if id == "residentevil42023" {
            (Framework::REFramework, "reframework/autorun")
        } else {
            (Framework::UE4SS, "Sandfall/Binaries/Win64/ue4ss/Mods")
        };
        fixture.game.install_rules.rules = vec![InstallRule {
            priority: 10,
            matcher: RuleMatch::TopFolder("Mods".into()),
            target: RuleTarget::Fixed(InstallLocation { base: DeployTarget::GameRoot, path: folder.into() }),
            strip: StripFolders::None,
            framework: Some(framework),
        }];
        let mut input = fixture.check_mod();
        input.target = DeployTarget::GameRoot;
        write(&fixture.staging, path, []);
        assert!(codes(&check_mod(&input)).contains(&code));
    }
}

#[test]
fn nested_ue4ss_checks_only_the_configured_binary_directory() {
    use hearth_core::install_rules::{Framework, InstallLocation, InstallRule, RuleMatch, RuleTarget, StripFolders};
    let mut fixture = Fixture::new("stardewvalley");
    fixture.game.id = GameId::new("test-ue4ss");
    fixture.game.support = GameSupport::Community;
    fixture.game.install_rules.rules = vec![InstallRule {
        priority: 10,
        matcher: RuleMatch::TopFolder("Mods".into()),
        target: RuleTarget::Fixed(InstallLocation {
            base: DeployTarget::GameRoot,
            path: "Sample/Binaries/Win64/ue4ss/Mods".into(),
        }),
        strip: StripFolders::Through("Mods".into()),
        framework: Some(Framework::UE4SS),
    }];
    let mut input = fixture.check_mod();
    input.target = DeployTarget::GameRoot;
    write(&fixture.staging, "Sample/Content/Paks/~mods/Example.pak", []);
    assert!(check_mod(&input).is_empty());
    write(&fixture.staging, "Sample/Binaries/Win64/ue4ss/Mods/Example/Scripts/main.lua", []);
    write(&fixture.game_root, "ue4ss/UE4SS.dll", []);
    assert_eq!(codes(&check_mod(&input)), ["missing-ue4ss"]);
    write(&fixture.game_root, "Sample/Binaries/Win64/ue4ss/UE4SS.dll", []);
    assert!(check_mod(&input).is_empty());
}

impl Fixture {
    fn new(id: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let game_root = temp.path().join("game");
        let staging = temp.path().join("staging");
        fs::create_dir(&game_root).unwrap();
        fs::create_dir(&staging).unwrap();
        Self {
            _temp: temp,
            game: game(id),
            game_root,
            staging,
        }
    }

    fn check_mod(&self) -> ModCheck<'_> {
        ModCheck {
            game: &self.game,
            store: GameStore::Manual,
            my_games: None,
            external_mods: None,
            game_root: &self.game_root,
            mod_id: 42,
            mod_name: "SkyUI",
            staging_dir: &self.staging,
            target: DeployTarget::ModDir,
            archive_md5: None,
            expected_md5: None,
            available_plugins: &[],
            other_enabled_staging: &[],
        }
    }

    fn check_setup(&self, plugins: &[PluginState]) -> Vec<Issue> {
        check_setup(&SetupCheck {
            game: &self.game,
            game_root: &self.game_root,
            mod_dir: Path::new(&self.game.mod_dir),
            plugins,
        })
    }
}

fn write(root: &Path, name: &str, contents: impl AsRef<[u8]>) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

#[test]
fn world_only_requires_stracker_for_plugins_and_counts_enabled_staging() {
    let mut f = Fixture::new("stardewvalley");
    f.game.id = GameId::new("monsterhunterworld");
    f.game.nexus_domain = "monsterhunterworld".into();
    write(&f.staging, "nativePC/pl/body.tex", []);
    let mut input = f.check_mod();
    input.target = DeployTarget::GameRoot;
    assert!(!codes(&check_mod(&input)).contains(&"missing-stracker"));
    write(&f.staging, "nativePC/plugins/example.dll", []);
    assert!(codes(&check_mod(&input)).contains(&"missing-stracker"));
    let loader = tempfile::tempdir().unwrap();
    let enabled = [loader.path()];
    input.other_enabled_staging = &enabled;
    for name in ["loader.dll", "loader-config.json"] {
        write(loader.path(), name, []);
    }
    assert!(codes(&check_mod(&input)).contains(&"missing-stracker"));
    write(loader.path(), "dinput8.dll", []);
    assert!(!codes(&check_mod(&input)).contains(&"missing-stracker"));
}

#[test]
fn red_dead_checks_lml_asi_and_script_hook_separately() {
    let mut f = Fixture::new("stardewvalley");
    f.game.id = GameId::new("reddeadredemption2");
    write(&f.staging, "lml/Horse/install.xml", []);
    write(&f.staging, "Horse.asi", []);
    let mut input = f.check_mod();
    input.target = DeployTarget::GameRoot;
    let before = check_mod(&input);
    for code in ["missing-lml", "missing-asi-loader", "check-script-hook", "rdr2-story-mode"] {
        assert!(codes(&before).contains(&code));
    }
    for file in ["vfs.asi", "version.dll", "ScriptHookRDR2.dll"] {
        write(&f.game_root, file, []);
    }
    assert_eq!(codes(&check_mod(&input)), ["rdr2-story-mode"]);
}

fn cyberpunk_fixture() -> Fixture {
    let mut fixture = Fixture::new("skyrimse");
    fixture.game.id = GameId::new("cyberpunk2077");
    fixture.game.name = "Cyberpunk 2077".into();
    fixture.game.nexus_domain = "cyberpunk2077".into();
    fixture.game.family = GameFamily::RedEngine;
    fixture.game.executable = "bin/x64/Cyberpunk2077.exe".into();
    fixture.game.mod_dir.clear();
    fixture.game.script_extender = None;
    fixture
}

#[test]
fn cyberpunk_frameworks_are_found_whatever_their_folder_casing() {
    let fixture = cyberpunk_fixture();
    write(&fixture.staging, "bin/x64/plugins/cyber_engine_tweaks/mods/Menu/init.lua", []);
    write(&fixture.staging, "red4ext/plugins/NewMenu/NewMenu.dll", []);
    write(&fixture.staging, "r6/scripts/NewMenu/menu.reds", []);
    for path in [
        "Bin/X64/Plugins/Cyber_Engine_Tweaks.asi",
        "Bin/X64/WinMM.dll",
        "Red4Ext/red4ext.dll",
        "Engine/Config/Base/Scripts.ini",
        "Engine/TOOLS/SCC.exe",
    ] {
        write(&fixture.game_root, path, []);
    }
    let issues = check_mod(&fixture.check_mod());
    assert!(
        !issues.iter().any(|issue| issue.code.starts_with("missing-")),
        "{:?}",
        codes(&issues)
    );
}

#[test]
fn cyberpunk_framework_checks_link_to_nexus_and_accept_enabled_or_deployed_files() {
    for (payload, code, mod_id, name, markers) in [
        (
            "bin/x64/plugins/cyber_engine_tweaks/mods/Menu/INIT.LUA",
            "missing-cyber-engine-tweaks",
            107,
            "Cyber Engine Tweaks",
            &["bin/x64/plugins/cyber_engine_tweaks.asi"][..],
        ),
        (
            "r6/scripts/NewMenu/menu.reds",
            "missing-redscript",
            1511,
            "redscript",
            &["engine/config/base/scripts.ini", "engine/tools/scc.exe"],
        ),
        (
            "red4ext/plugins/NewMenu/NewMenu.dll",
            "missing-red4ext",
            2380,
            "RED4ext",
            &["bin/x64/winmm.dll", "red4ext/RED4ext.dll"],
        ),
        (
            "archive/pc/mod/vehicle.archive.XL",
            "missing-archivexl",
            4198,
            "ArchiveXL",
            &["red4ext/plugins/ArchiveXL/ArchiveXL.dll"],
        ),
        (
            "r6/tweaks/Vehicle/vehicle.YML",
            "missing-tweakxl",
            4197,
            "TweakXL",
            &["red4ext/plugins/TweakXL/TweakXL.dll"],
        ),
        (
            "r6/input/Menu/Menu.XML",
            "missing-input-loader",
            4575,
            "Input Loader",
            &["red4ext/plugins/input_loader/input_loader.dll"],
        ),
        (
            "r6/audioware/menu/menu.wav",
            "missing-audioware",
            12001,
            "Audioware",
            &["red4ext/plugins/audioware/audioware.dll"],
        ),
    ] {
        let fixture = cyberpunk_fixture();
        let mut input = fixture.check_mod();
        input.mod_name = "Example mod";
        write(&fixture.staging, payload, []);
        let issues = check_mod(&input);
        let [issue] = issues.as_slice() else {
            panic!("expected a single missing framework for {payload}, got {issues:?}");
        };
        assert_eq!(issue.code, code);
        assert_eq!(issue.severity, Severity::Warning);
        assert_eq!(issue.mod_id, Some(input.mod_id));
        assert_eq!(issue.title, format!("Example mod needs {name}"));
        assert_eq!(
            issue.fix,
            Some(Fix::OpenNexusMod {
                domain: "cyberpunk2077".into(),
                mod_id,
                name: name.into(),
            })
        );

        let enabled = fixture._temp.path().join("framework");
        let others = [enabled.as_path()];
        if markers.len() == 2 {
            write(&enabled, markers[0], []);
            input.other_enabled_staging = &others;
            assert_eq!(check_mod(&input)[0].code, code, "incomplete {name}");
        }
        for marker in markers {
            write(&enabled, marker, []);
        }
        assert_eq!(
            check_mod(&fixture.check_mod())[0].code,
            code,
            "disabled {name}"
        );
        input.other_enabled_staging = &others;
        assert!(check_mod(&input).is_empty(), "enabled {name}");

        for marker in markers {
            write(&fixture.game_root, marker, []);
        }
        assert!(
            check_mod(&fixture.check_mod()).is_empty(),
            "deployed {name}"
        );
    }
}

#[test]
fn cyberpunk_framework_bundles_do_not_warn_about_their_own_files() {
    let fixture = cyberpunk_fixture();
    for payload in [
        "archive/pc/mod/example.archive",
        "bin/x64/plugins/cyber_engine_tweaks.asi",
        "bin/x64/plugins/cyber_engine_tweaks/config.json",
        "bin/x64/winmm.dll",
        "red4ext/RED4ext.dll",
        "red4ext/plugins/ArchiveXL/ArchiveXL.dll",
        "red4ext/plugins/ArchiveXL/Bundle/example.xl",
        "red4ext/plugins/ArchiveXL/Scripts/example.reds",
        "red4ext/plugins/TweakXL/TweakXL.dll",
        "red4ext/plugins/TweakXL/Scripts/example.reds",
        "r6/tweaks/example.tweak",
        "engine/config/example.yaml",
    ] {
        write(&fixture.staging, payload, []);
    }
    assert!(check_mod(&fixture.check_mod()).is_empty());
}

#[test]
fn cyberpunk_redmod_note_requires_a_descriptor_in_a_mod_folder() {
    let fixture = cyberpunk_fixture();
    write(&fixture.staging, "mods/info.json", []);
    write(&fixture.staging, "mods/Example/nested/info.json", []);
    assert!(check_mod(&fixture.check_mod()).is_empty());

    write(&fixture.staging, "mods/Example/INFO.JSON", []);
    let issues = check_mod(&fixture.check_mod());
    let [issue] = issues.as_slice() else {
        panic!("expected one REDmod note, got {issues:?}");
    };
    assert_eq!(issue.code, "redmod-deploy-required");
    assert_eq!(issue.severity, Severity::Info);
    assert!(issue.detail.contains("REDmod DLC"));
    assert!(issue.detail.contains("Enable Mods"));
    assert!(issue.fix.is_none());
}

#[test]
fn cyberpunk_detects_lua_entry_points_and_cet_paths_independently() {
    for payload in [
        "Menu/init.lua",
        "bin/x64/plugins/cyber_engine_tweaks/mods/Menu/settings.json",
    ] {
        let fixture = cyberpunk_fixture();
        write(&fixture.staging, payload, []);
        assert_eq!(
            check_mod(&fixture.check_mod())[0].code,
            "missing-cyber-engine-tweaks"
        );
    }
}

fn tes4(hedr: f32, form: Option<u16>, masters: &[&str]) -> Vec<u8> {
    let mut payload = Vec::new();
    let mut subrecord = |kind: &[u8; 4], bytes: &[u8]| {
        payload.extend(kind);
        payload.extend((bytes.len() as u16).to_le_bytes());
        payload.extend(bytes);
    };
    let mut header_fields = [0; 12];
    header_fields[..4].copy_from_slice(&hedr.to_le_bytes());
    subrecord(b"HEDR", &header_fields);
    for master in masters {
        subrecord(b"MAST", &[master.as_bytes(), b"\0"].concat());
        subrecord(b"DATA", &[0; 8]);
    }
    let mut record = b"TES4".to_vec();
    record.extend((payload.len() as u32).to_le_bytes());
    record.extend([0; 12]);
    if let Some(form) = form {
        record.extend(form.to_le_bytes());
        record.extend([0; 2]);
    }
    record.extend(payload);
    record
}

fn plugin(name: &str, active: bool, light: bool, masters: &[&str]) -> PluginState {
    PluginState {
        name: name.into(),
        active,
        is_master: name.ends_with(".esm"),
        is_light: light,
        is_medium: false,
        masters: masters.iter().map(|name| (*name).into()).collect(),
        missing_masters: Vec::new(),
    }
}

fn codes(issues: &[Issue]) -> Vec<&str> {
    issues.iter().map(|issue| issue.code.as_str()).collect()
}

fn nexus_fix_id(issue: &Issue) -> Option<(&str, u64)> {
    match &issue.fix {
        Some(Fix::OpenNexusMod { domain, mod_id, .. }) => Some((domain, *mod_id)),
        _ => None,
    }
}

#[test]
fn empty_mod_includes_empty_nested_folders() {
    let fixture = Fixture::new("skyrimse");
    fs::create_dir_all(fixture.staging.join("meshes/actors")).unwrap();
    let issues = check_mod(&fixture.check_mod());
    assert_eq!(codes(&issues), ["empty-mod"]);
    assert_eq!(issues[0].severity, Severity::Error);
    assert_eq!(issues[0].mod_id, Some(42));
    write(&fixture.staging, "meshes/actors/mesh.nif", []);
    assert!(check_mod(&fixture.check_mod()).is_empty());
}

#[test]
fn download_hash_needs_both_values_and_ignores_case() {
    let fixture = Fixture::new("skyrimse");
    write(&fixture.staging, "mesh.nif", []);
    let mut input = fixture.check_mod();
    input.archive_md5 = Some("ABCD");
    assert!(check_mod(&input).is_empty());
    input.expected_md5 = Some("abcd");
    assert!(check_mod(&input).is_empty());
    input.expected_md5 = Some("dcba");
    let issues = check_mod(&input);
    assert_eq!(codes(&issues), ["download-corrupted"]);
    assert_eq!(issues[0].severity, Severity::Error);
    assert_eq!(issues[0].title, "The download looks corrupted");
}

#[test]
fn extra_data_folder_is_only_a_problem_for_data_target() {
    let fixture = Fixture::new("skyrimse");
    write(&fixture.staging, "dAtA/Meshes/asset.nif", []);
    let mut input = fixture.check_mod();
    let issues = check_mod(&input);
    assert_eq!(codes(&issues), ["nested-data-folder"]);
    assert_eq!(issues[0].severity, Severity::Warning);
    input.target = DeployTarget::GameRoot;
    assert!(check_mod(&input).is_empty());
}

#[test]
fn detects_a_wrapper_with_plugins_or_assets() {
    for name in ["Release/file.ESP", "Release/TexturES/asset.dds"] {
        let fixture = Fixture::new("skyrimse");
        write(&fixture.staging, name, []);
        write(&fixture.staging, "readme.txt", []);
        let issues = check_mod(&fixture.check_mod());
        assert_eq!(codes(&issues), ["nested-mod-files"]);
        assert_eq!(issues[0].severity, Severity::Warning);
        assert!(issues[0].detail.contains("Release"));
        write(&fixture.staging, "meshes/model.nif", []);
        assert!(
            check_mod(&fixture.check_mod()).is_empty(),
            "optional files alongside a root payload"
        );
    }
}

#[test]
fn flags_original_skyrim_and_accepts_se_ae_or_an_unknown_version() {
    let fixture = Fixture::new("skyrimse");
    for (name, hedr, form) in [
        ("Old.esm", 0.94, 43),
        ("Early.esm", 0.94, 40),
        ("ConvertedHeader.esp", 1.7, 43),
        ("SE.esp", 1.7, 44),
        ("AE.esl", 1.71, 44),
        ("Unknown.esp", 3.0, 200),
    ] {
        write(&fixture.staging, name, tes4(hedr, Some(form), &[]));
    }
    let issues = check_mod(&fixture.check_mod());
    assert_eq!(codes(&issues), ["skyrim-le-plugin"; 3]);
    assert!(
        issues
            .iter()
            .all(|issue| issue.severity == Severity::Warning)
    );
    let names: Vec<_> = issues
        .iter()
        .filter_map(|issue| issue.plugin.as_deref())
        .collect();
    assert_eq!(names, ["ConvertedHeader.esp", "Early.esm", "Old.esm"]);
}

#[test]
fn identifies_other_games_without_rejecting_fallout4_versions() {
    let fixture = Fixture::new("fallout4");
    for (name, hedr, form) in [
        ("Oblivion.esp", 0.8, None),
        ("OblivionNew.esm", 1.0, None),
        ("FO3.esm", 0.94, Some(2)),
        ("FO3Mod.esm", 0.94, Some(15)),
        ("FNV.esm", 1.34, Some(15)),
        ("Skyrim.esm", 1.7, Some(44)),
        ("FO4.esp", 0.95, Some(131)),
        ("FO4New.esl", 1.0, Some(131)),
    ] {
        write(&fixture.staging, name, tes4(hedr, form, &[]));
    }
    let issues = check_mod(&fixture.check_mod());
    assert_eq!(codes(&issues), ["wrong-game-plugin"; 6]);
    assert!(issues.iter().all(|issue| issue.severity == Severity::Error));
    assert!(
        issues
            .iter()
            .any(|issue| issue.detail.contains("Fallout: New Vegas"))
    );
}

#[test]
fn new_vegas_rejects_light_plugins() {
    let fixture = Fixture::new("falloutnv");
    write(&fixture.staging, "Weapons.esl", tes4(1.34, Some(15), &[]));
    let issues = check_mod(&fixture.check_mod());
    assert_eq!(codes(&issues), ["unsupported-light-plugin"]);
    assert_eq!(issues[0].severity, Severity::Error);
    assert_eq!(issues[0].plugin.as_deref(), Some("Weapons.esl"));
}

#[test]
fn checks_plugin_masters_case_insensitively_and_ignores_plugin_body() {
    let fixture = Fixture::new("skyrimse");
    let mut data = tes4(
        1.7,
        Some(44),
        &[
            "Skyrim.esm",
            "Sibling.esm",
            "Dawnguard.esm",
            "DAWNGUARD.ESM",
        ],
    );
    data.extend(b"malformed record data outside the header");
    write(&fixture.staging, "Main.ESP", data);
    write(&fixture.staging, "SIBLING.ESM", tes4(1.7, Some(44), &[]));
    let available = ["SKYRIM.ESM".into()];
    let mut input = fixture.check_mod();
    input.available_plugins = &available;
    let issues = check_mod(&input);
    assert_eq!(codes(&issues), ["missing-master"]);
    assert_eq!(issues[0].severity, Severity::Warning);
    assert_eq!(issues[0].plugin.as_deref(), Some("Main.ESP"));
    assert!(issues[0].detail.contains("Dawnguard.esm"));
    assert!(!issues[0].detail.contains("DAWNGUARD"));
    assert!(!issues[0].detail.contains("Sibling"));
    assert!(!issues[0].detail.contains("Skyrim.esm"));
}

#[test]
fn corrupted_plugin_headers_are_only_informational() {
    let fixture = Fixture::new("skyrimse");
    write(&fixture.staging, "Truncated.esp", b"TES4");
    let mut oversized = tes4(1.7, Some(44), &[]);
    oversized[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    write(&fixture.staging, "Oversized.esm", oversized);
    let issues = check_mod(&fixture.check_mod());
    assert_eq!(codes(&issues), ["plugin-unreadable"; 2]);
    assert!(issues.iter().all(|issue| issue.severity == Severity::Info));
}

#[test]
fn detects_extender_dlls_and_offers_the_right_nexus_fixes() {
    for (id, folder, domain, extender_id, library_id) in [
        ("skyrimse", "sKsE", "skyrimspecialedition", 30379, 32444),
        ("fallout4", "f4sE", "fallout4", 42147, 47327),
    ] {
        let fixture = Fixture::new(id);
        write(&fixture.staging, &format!("{folder}/pLugiNS/Mod.DlL"), []);
        write(
            &fixture.staging,
            &format!("{folder}/pLugiNS/Second.DLL"),
            [],
        );
        let issues = check_mod(&fixture.check_mod());
        assert_eq!(
            codes(&issues),
            ["script-extender-missing", "address-library-missing"]
        );
        assert_eq!(issues[0].severity, Severity::Warning);
        assert_eq!(issues[1].severity, Severity::Info);
        assert_eq!(nexus_fix_id(&issues[0]), Some((domain, extender_id)));
        assert_eq!(nexus_fix_id(&issues[1]), Some((domain, library_id)));
        let loader = fixture
            .game
            .script_extender
            .as_ref()
            .unwrap()
            .to_ascii_uppercase();
        write(&fixture.game_root, &loader, []);
        assert_eq!(
            codes(&check_mod(&fixture.check_mod())),
            ["address-library-missing"]
        );
        write(
            &fixture.game_root,
            &format!("dATa/{folder}/pLuGins/VERSIONLIB-1-2-3-0.BIN"),
            [],
        );
        assert!(check_mod(&fixture.check_mod()).is_empty());
    }
}

#[test]
fn shipped_address_library_counts_and_nvse_has_no_library_hint() {
    let fixture = Fixture::new("fallout4");
    let mut input = fixture.check_mod();
    input.target = DeployTarget::GameRoot;
    write(&fixture.staging, "Data/F4SE/Plugins/Mod.dll", []);
    write(
        &fixture.staging,
        "Data/F4SE/Plugins/version-1-10-984-0.BIN",
        [],
    );
    assert_eq!(codes(&check_mod(&input)), ["script-extender-missing"]);
    let fixture = Fixture::new("falloutnv");
    write(&fixture.staging, "NvSe/Plugins/Mod.dll", []);
    let issues = check_mod(&fixture.check_mod());
    assert_eq!(codes(&issues), ["script-extender-missing"]);
    assert!(matches!(&issues[0].fix, Some(Fix::OpenUrl { .. })));
}

#[test]
fn no_extender_warning_for_non_dlls_or_unconfigured_loader() {
    let mut fixture = Fixture::new("skyrimse");
    write(&fixture.staging, "SKSE/Plugins/config.ini", []);
    fs::create_dir(fixture.staging.join("SKSE/Plugins/folder.dll")).unwrap();
    assert!(check_mod(&fixture.check_mod()).is_empty());
    fixture.game.script_extender = None;
    write(&fixture.staging, "SKSE/Plugins/test.dll", []);
    assert_eq!(
        codes(&check_mod(&fixture.check_mod())),
        ["address-library-missing"]
    );
}

#[test]
fn setup_separates_missing_inactive_and_late_masters() {
    let fixture = Fixture::new("skyrimse");
    let mut dependent = plugin(
        "Dependent.esp",
        true,
        false,
        &[
            "skyrim.esm",
            "Inactive.esm",
            "late.esm",
            "Missing.esm",
            "MISSING.ESM",
            "Other.esm",
        ],
    );
    dependent.missing_masters = vec!["INACTIVE.ESM".into(), "AlsoMissing.esm".into()];
    let mut plugins = [
        plugin("Skyrim.esm", true, false, &[]),
        dependent,
        plugin("Late.esm", true, false, &[]),
        plugin("inactive.ESM", false, false, &["IgnoreMe.esm"]),
    ];
    let issues = fixture.check_setup(&plugins);
    assert_eq!(
        codes(&issues),
        ["missing-master", "master-load-order", "inactive-master"]
    );
    assert_eq!(issues[0].severity, Severity::Error);
    assert!(
        issues[0]
            .detail
            .contains("AlsoMissing.esm, Missing.esm, Other.esm")
    );
    assert!(!issues[0].detail.contains("Inactive.esm"));
    assert_eq!(issues[1].fix, Some(Fix::SortPlugins));
    assert!(issues[1].detail.contains("Late.esm"));
    assert_eq!(
        issues[2].fix,
        Some(Fix::EnablePlugin {
            name: "inactive.ESM".into()
        })
    );
    assert!(
        issues
            .iter()
            .all(|issue| issue.plugin.as_deref() == Some("Dependent.esp"))
    );

    plugins[1].missing_masters.clear();
    plugins[1]
        .masters
        .retain(|master| master.as_str() == "skyrim.esm");
    assert!(fixture.check_setup(&plugins).is_empty());
}

#[test]
fn plugin_limits_count_active_base_game_files_and_exclude_inactive_files() {
    let fixture = Fixture::new("skyrimse");
    let mut plugins = vec![plugin("Skyrim.esm", true, false, &[])];
    plugins.extend((1..254).map(|index| plugin(&format!("Full{index}.esp"), true, false, &[])));
    plugins.extend((0..4096).map(|index| plugin(&format!("Light{index}.esl"), true, true, &[])));
    plugins.push(plugin("Extra.esp", false, false, &[]));
    plugins.push(plugin("Extra.esl", false, true, &[]));
    assert!(fixture.check_setup(&plugins).is_empty());
    for plugin in plugins.iter_mut().rev().take(2) {
        plugin.active = true;
    }
    let issues = fixture.check_setup(&plugins);
    assert_eq!(codes(&issues), ["full-plugin-limit", "light-plugin-limit"]);
    assert!(issues.iter().all(|issue| issue.severity == Severity::Error));
    assert!(issues[0].detail.contains("255"));
    assert!(issues[1].detail.contains("4097"));
}

#[test]
fn setup_ignores_unreadable_executable_versions() {
    let fixture = Fixture::new("skyrimse");
    write(&fixture.game_root, "skse64_1_6_1170.dll", []);
    assert!(fixture.check_setup(&[]).is_empty());
    write(&fixture.game_root, "SkyrimSE.exe", b"missing version info");
    assert!(fixture.check_setup(&[]).is_empty());
}

#[test]
fn generic_games_do_not_get_bethesda_plugin_checks() {
    let mut fixture = Fixture::new("skyrimse");
    fixture.game.family = GameFamily::Generic;
    write(&fixture.staging, "game-data.esp", b"not a Bethesda plugin");
    assert!(check_mod(&fixture.check_mod()).is_empty());
    let plugins = [plugin("Main.esp", true, false, &["Missing.esm"])];
    assert!(fixture.check_setup(&plugins).is_empty());
}

#[test]
fn representative_check_timings() {
    let fixture = Fixture::new("skyrimse");
    write(&fixture.staging, "SKSE/Plugins/Mod.dll", []);
    write(&fixture.staging, "textures/mod/example.dds", []);
    for index in 0..8 {
        write(
            &fixture.staging,
            &format!("{index}.esp"),
            tes4(1.71, Some(44), &["Skyrim.esm"]),
        );
    }
    let available = ["Skyrim.esm".into()];
    let mut input = fixture.check_mod();
    input.available_plugins = &available;
    let start = Instant::now();
    let issues = check_mod(&input);
    let mod_elapsed = start.elapsed();
    assert_eq!(
        codes(&issues),
        ["script-extender-missing", "address-library-missing"]
    );

    let mut plugins = vec![plugin("Skyrim.esm", true, false, &[])];
    plugins
        .extend((1..500).map(|index| plugin(&format!("{index}.esl"), true, true, &["Skyrim.esm"])));
    let start = Instant::now();
    let issues = fixture.check_setup(&plugins);
    let setup_elapsed = start.elapsed();
    assert!(issues.is_empty());
    eprintln!("8-plugin install: {mod_elapsed:?}, 500-plugin setup: {setup_elapsed:?}");
}

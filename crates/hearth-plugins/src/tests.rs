use super::*;
use hearth_core::{GameFamily, StoreIds, oblivion_remastered as obr};
use std::fs;

struct Fixture {
    temp: tempfile::TempDir,
    install: PathBuf,
    local: PathBuf,
    data: PathBuf,
    manager: PluginManager,
}

#[test]
fn fallout_3_orders_plugins_by_timestamp_and_ignores_esl() {
    let mut fixture = Fixture::new("fallout3");
    fixture.plugin("Fallout3.esm", 1, &[]);
    fixture.plugin("First.esp", 0x200, &[]);
    fixture.plugin("Second.esp", 0, &[]);
    fixture.plugin("Ignored.esl", 0x201, &[]);
    fixture.plugins_txt("Fallout3.esm\nFirst.esp\nSecond.esp\nIgnored.esl\n");
    fixture
        .manager
        .set_order(&["Second.esp".into(), "First.esp".into()])
        .unwrap();
    let entries = fixture.manager.load().unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["Fallout3.esm", "Second.esp", "First.esp"]
    );
    assert!(entries.iter().all(|entry| entry.active && !entry.is_light));
    let time = |name| {
        fs::metadata(fixture.install.join("Data").join(name))
            .unwrap()
            .modified()
            .unwrap()
    };
    assert!(time("Second.esp") < time("First.esp"));
    fixture.manager.set_active("First.esp", false).unwrap();
    assert!(!fixture.manager.load().unwrap()[2].active);
}

impl Fixture {
    fn new(id: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let install = temp.path().join("Game");
        let local = temp.path().join("LocalAppData").join(id);
        let remaster = id == "oblivionremastered";
        let mod_dir = if remaster { obr::DATA } else { "Data" };
        let data = install.join(mod_dir);
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&local).unwrap();
        let game = GameDef {
            id: hearth_core::GameId::new(id),
            name: id.into(),
            nexus_domain: id.into(),
            family: if remaster {
                GameFamily::OblivionRemastered
            } else {
                GameFamily::Bethesda
            },
            support: hearth_core::GameSupport::Full,
            store_ids: StoreIds::default(),
            executable: "game.exe".into(),
            required_files: vec![],
            mod_dir: mod_dir.into(),
            install_rules: Default::default(),
            script_extender: None,
            local_app_data_dir: (!remaster).then(|| id.into()),
            my_games_dir: None,
        };
        let manager = if remaster {
            PluginManager::new(&game, &install).unwrap()
        } else {
            PluginManager::with_local_app_data(&game, &install, &local).unwrap()
        };
        Self {
            temp,
            install,
            local,
            data,
            manager,
        }
    }

    fn plugin(&self, name: &str, flags: u32, masters: &[&str]) {
        fn subrecord(data: &mut Vec<u8>, tag: &[u8; 4], value: &[u8]) {
            data.extend(tag);
            data.extend((value.len() as u16).to_le_bytes());
            data.extend(value);
        }
        let mut data = Vec::new();
        let mut hedr = Vec::new();
        let classic_header =
            self.manager.settings.id().to_esplugin_id() == esplugin::GameId::Oblivion;
        hedr.extend(if classic_header { 1.0_f32 } else { 1.7_f32 }.to_le_bytes());
        hedr.extend(0_u32.to_le_bytes());
        hedr.extend(0x800_u32.to_le_bytes());
        subrecord(&mut data, b"HEDR", &hedr);
        for master in masters {
            let mut name = master.as_bytes().to_vec();
            name.push(0);
            subrecord(&mut data, b"MAST", &name);
            subrecord(&mut data, b"DATA", &[0; 8]);
        }
        let mut record = b"TES4".to_vec();
        record.extend((data.len() as u32).to_le_bytes());
        record.extend(flags.to_le_bytes());
        record.extend([0; 8]);
        if !classic_header {
            record.extend(44_u16.to_le_bytes());
            record.extend([0; 2]);
        }
        record.extend(data);
        fs::write(self.data.join(name), record).unwrap();
    }

    fn plugins_txt(&self, contents: &str) {
        fs::write(self.manager.settings.active_plugins_file(), contents).unwrap();
    }
}

#[test]
fn remaster_reads_and_writes_data_lists_without_hoisting_esm_files() {
    let mut f = Fixture::new("oblivionremastered");
    f.plugin("Oblivion.esm", 1, &[]);
    f.plugin("Late.esm", 1, &["Oblivion.esm"]);
    f.plugin("Early.esp", 0, &["Oblivion.esm"]);
    f.plugin("Optional.esp", 0, &["Late.esm"]);
    let plugins_txt = f.data.join("Plugins.txt");
    fs::write(&plugins_txt, "Early.esp\nLate.esm\nOptional.esp\n").unwrap();
    assert!(!f.manager.uses_timestamps());
    let entries = f.manager.load().unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["Oblivion.esm", "Early.esp", "Late.esm", "Optional.esp"]
    );
    assert!(entries[0].locked && entries[0].active);
    assert!(entries[2].is_master);
    assert!(matches!(
        f.manager.set_active("Oblivion.esm", false),
        Err(PluginError::RequiredPlugin(_))
    ));
    f.manager.set_active("Late.esm", false).unwrap();
    assert_eq!(f.manager.load().unwrap()[3].missing_masters, ["Late.esm"]);
    assert_eq!(
        fs::read_to_string(&plugins_txt).unwrap(),
        "Oblivion.esm\nEarly.esp\nOptional.esp\n"
    );
    assert_eq!(
        fs::read_to_string(f.data.join("loadorder.txt")).unwrap(),
        "Oblivion.esm\nEarly.esp\nLate.esm\nOptional.esp\n"
    );
    assert!(!f.local.join("Plugins.txt").exists());
}

#[test]
fn remaster_sorts_dependencies_with_loot() {
    let mut f = Fixture::new("oblivionremastered");
    f.plugin("Oblivion.esm", 1, &[]);
    f.plugin("Dependency.esp", 0, &["Oblivion.esm"]);
    f.plugin("Patch.esp", 0, &["Dependency.esp"]);
    fs::write(
        f.data.join("Plugins.txt"),
        "Oblivion.esm\nPatch.esp\nDependency.esp\n",
    )
    .unwrap();
    let sorted = f.manager.sort(None).unwrap();
    assert_eq!(
        sorted.order,
        ["Oblivion.esm", "Dependency.esp", "Patch.esp"]
    );
}

#[test]
fn oblivion_uses_timestamps_even_when_the_active_file_lists_another_order() {
    let mut fixture = Fixture::new("oblivion");
    fixture.plugin("Oblivion.esm", 1, &[]);
    fixture.plugin("First.esp", 0x200, &["Oblivion.esm"]);
    fixture.plugin("Second.esp", 0, &["Oblivion.esm"]);
    fixture.plugin("Ignored.esl", 0x201, &[]);
    fs::write(
        fixture.local.join("Plugins.txt"),
        "Oblivion.esm\nSecond.esp\nFirst.esp\nIgnored.esl\n",
    )
    .unwrap();
    fixture
        .manager
        .set_order(&["First.esp".into(), "Second.esp".into()])
        .unwrap();
    let entries = fixture.manager.load().unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["Oblivion.esm", "First.esp", "Second.esp"]
    );
    assert!(entries.iter().all(|entry| entry.active && !entry.is_light));
    let time = |name| {
        fs::metadata(fixture.install.join("Data").join(name))
            .unwrap()
            .modified()
            .unwrap()
    };
    assert!(time("First.esp") < time("Second.esp"));
}

#[test]
fn starfield_uses_asterisks_and_distinguishes_small_and_medium_masters() {
    let mut fixture = Fixture::new("starfield");
    fixture.plugin("Starfield.esm", 1, &[]);
    fixture.plugin("Small.esl", 0x101, &["Starfield.esm"]);
    fixture.plugin("Medium.esm", 0x401, &["Starfield.esm"]);
    fixture.plugin("Ship.esm", 0x801, &["Starfield.esm"]);
    fixture.plugins_txt("*Medium.esm\nSmall.esl\n");
    let entries = fixture.manager.load().unwrap();
    assert!(entries[0].locked && entries[0].active);
    assert!(entries[1].is_medium && entries[1].active && !entries[1].is_light);
    assert!(entries[2].is_light && !entries[2].active);
    assert!(
        entries
            .iter()
            .find(|p| p.name == "Ship.esm")
            .unwrap()
            .locked
    );
    fixture.manager.set_active("Small.esl", true).unwrap();
    let contents = fs::read_to_string(fixture.manager.settings.active_plugins_file()).unwrap();
    assert!(contents.lines().any(|line| line == "*Small.esl"));
    assert!(!contents.contains("Ship.esm"));
}

#[test]
fn classic_skyrim_keeps_the_order_and_activation_files_in_sync() {
    let mut fixture = Fixture::new("skyrim");
    fixture.plugin("Skyrim.esm", 1, &[]);
    fixture.plugin("Second.esp", 0, &["Skyrim.esm"]);
    fixture.plugin("First.esp", 0, &["Skyrim.esm"]);
    fixture.plugins_txt("First.esp\n");
    fs::write(
        fixture.local.join("loadorder.txt"),
        "Skyrim.esm\nSecond.esp\nFirst.esp\n",
    )
    .unwrap();
    fixture
        .manager
        .set_order(&["First.esp".into(), "Second.esp".into()])
        .unwrap();
    fixture.manager.set_active("Second.esp", true).unwrap();
    let load_order = fs::read_to_string(fixture.local.join("loadorder.txt")).unwrap();
    assert_eq!(
        load_order
            .lines()
            .filter(|line| !line.starts_with('#'))
            .collect::<Vec<_>>(),
        ["Skyrim.esm", "First.esp", "Second.esp"]
    );
    let active = fs::read_to_string(fixture.manager.settings.active_plugins_file()).unwrap();
    assert!(active.contains("First.esp") && active.contains("Second.esp"));
    assert!(!active.contains("*First.esp"));
}

#[test]
fn enderal_keeps_bundled_plugins_enabled_when_writing() {
    let mut fixture = Fixture::new("enderalse");
    fs::write(fixture.install.join("Enderal Launcher.exe"), []).unwrap();
    fixture.plugin("Skyrim.esm", 1, &[]);
    fixture.plugin("Enderal - Forgotten Stories.esm", 1, &["Skyrim.esm"]);
    fixture.plugin("SkyUI_SE.esp", 0, &["Enderal - Forgotten Stories.esm"]);
    fixture.plugin("Mod.esp", 0, &["Enderal - Forgotten Stories.esm"]);
    fixture.plugins_txt("Mod.esp\n");
    let entries = fixture.manager.load().unwrap();
    for name in ENDERAL_PRIMARY {
        assert!(
            entries
                .iter()
                .any(|p| p.name == *name && p.active && p.locked)
        );
    }
    assert!(fixture.manager.set_active("SkyUI_SE.esp", false).is_err());
    fixture.manager.set_active("Mod.esp", true).unwrap();
    let active = fs::read_to_string(fixture.manager.settings.active_plugins_file()).unwrap();
    assert!(
        active.contains("*Enderal - Forgotten Stories.esm") && active.contains("*SkyUI_SE.esp")
    );
}

#[test]
fn reads_asterisk_order_and_plugin_headers() {
    let mut fixture = Fixture::new("skyrimse");
    fixture.plugin("Skyrim.esm", 1, &[]);
    fixture.plugin("Patch.esl", 0x201, &["sKYRIM.esm", "Removed.esm"]);
    fixture.plugin("Optional.esp", 0, &[]);
    fixture.plugins_txt("*Patch.esl\nOptional.esp\n");
    let entries = fixture.manager.load().unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["Skyrim.esm", "Patch.esl", "Optional.esp"]
    );
    assert!(entries[0].active && entries[0].locked && entries[0].is_master);
    assert!(entries[1].active && entries[1].is_light && entries[1].is_master);
    assert_eq!(entries[1].masters, ["sKYRIM.esm", "Removed.esm"]);
    assert_eq!(entries[1].missing_masters, ["Removed.esm"]);
    assert!(!entries[2].active);
    assert!(fixture.manager.set_active("Skyrim.esm", false).is_err());
}

#[test]
fn writes_reordered_plugins_and_activation() {
    let mut fixture = Fixture::new("fallout4");
    fixture.plugin("Fallout4.esm", 1, &[]);
    fixture.plugin("Second.esp", 0, &[]);
    fixture.plugin("First.esp", 0, &[]);
    fixture.plugins_txt("*Second.esp\nFirst.esp\n");
    fixture.manager.set_active("first.esp", true).unwrap();
    fixture.manager.set_active("Second.esp", false).unwrap();
    fixture
        .manager
        .set_order(&["First.esp".into(), "Second.esp".into()])
        .unwrap();
    let written = fs::read_to_string(fixture.manager.settings.active_plugins_file()).unwrap();
    let lines: Vec<_> = written
        .lines()
        .filter(|line| !line.starts_with('#'))
        .collect();
    assert_eq!(lines, ["*First.esp", "Second.esp"]);
    let entries = fixture.manager.load().unwrap();
    assert!(entries[1].active);
    assert!(!entries[2].active);
}

#[test]
fn active_plugins_report_disabled_masters() {
    let mut fixture = Fixture::new("skyrimse");
    fixture.plugin("Skyrim.esm", 1, &[]);
    fixture.plugin("Installed.esm", 1, &[]);
    fixture.plugin("Active.esp", 0, &["Installed.esm"]);
    fixture.plugin("Inactive.esp", 0, &["Installed.esm"]);
    fixture.plugins_txt("Installed.esm\n*Active.esp\nInactive.esp\n");
    let entries = fixture.manager.load().unwrap();
    let active = entries
        .iter()
        .find(|entry| entry.name == "Active.esp")
        .unwrap();
    let inactive = entries
        .iter()
        .find(|entry| entry.name == "Inactive.esp")
        .unwrap();
    assert_eq!(active.missing_masters, ["Installed.esm"]);
    assert!(inactive.missing_masters.is_empty());
}

#[test]
fn creation_club_plugins_are_locked() {
    let mut fixture = Fixture::new("fallout4");
    fixture.plugin("Fallout4.esm", 1, &[]);
    fixture.plugin("ccTest.esl", 0x201, &[]);
    fs::write(fixture.install.join("Fallout4.ccc"), "ccTest.esl\n").unwrap();
    fixture.plugins_txt("");
    let entries = fixture.manager.load().unwrap();
    let cc = entries
        .iter()
        .find(|entry| entry.name == "ccTest.esl")
        .unwrap();
    assert!(cc.active && cc.locked && cc.is_light);
}

#[test]
fn loot_sorts_dependencies_and_masterlist_rules() {
    let mut fixture = Fixture::new("skyrimse");
    fixture.plugin("Skyrim.esm", 1, &[]);
    fixture.plugin("Child.esp", 0, &["Parent.esp"]);
    fixture.plugin("Parent.esp", 0, &[]);
    fixture.plugin("Last.esp", 0, &[]);
    fixture.plugins_txt("*Last.esp\n*Child.esp\nParent.esp\n");
    let masterlist = fixture.temp.path().join("masterlist.yaml");
    fs::write(
        &masterlist,
        "plugins:\n  - name: 'Last.esp'\n    after: ['Child.esp']\n",
    )
    .unwrap();
    let sorted = fixture.manager.sort(Some(&masterlist)).unwrap();
    assert_eq!(
        sorted.order,
        ["Skyrim.esm", "Parent.esp", "Child.esp", "Last.esp"]
    );
    let entries = fixture.manager.load().unwrap();
    assert_eq!(
        entries
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>(),
        sorted.order
    );
}

#[test]
fn ghosted_inactive_plugins_are_read_without_unghosting() {
    let mut fixture = Fixture::new("skyrimse");
    fixture.plugin("Skyrim.esm", 1, &[]);
    fixture.plugin("Ghost.esp", 0, &["Skyrim.esm"]);
    fs::rename(
        fixture.data.join("Ghost.esp"),
        fixture.data.join("Ghost.esp.ghost"),
    )
    .unwrap();
    fixture.plugins_txt("Ghost.esp\n");
    let entries = fixture.manager.load().unwrap();
    let ghost = entries
        .iter()
        .find(|entry| entry.name == "Ghost.esp")
        .unwrap();
    assert!(!ghost.active && !ghost.unreadable);
    assert_eq!(ghost.masters, ["Skyrim.esm"]);
    assert!(fixture.data.join("Ghost.esp.ghost").is_file());
    assert!(!fixture.data.join("Ghost.esp").exists());
}

#[test]
fn an_unreadable_plugin_header_is_flagged_instead_of_failing() {
    let fixture = Fixture::new("skyrimse");
    fs::write(fixture.data.join("Broken.esp"), b"not a plugin").unwrap();
    let names = HashSet::from([UniCase::new("Broken.esp")]);
    let entry = fixture.manager.entry(
        &fixture.manager.settings,
        "Broken.esp",
        &names,
        &names,
    );
    assert!(entry.unreadable && entry.active);
    assert!(entry.masters.is_empty() && entry.missing_masters.is_empty());
    assert!(!entry.is_master && !entry.is_light && !entry.is_medium);
}

#[test]
fn activation_errors_say_whether_the_limit_or_the_file_is_the_problem() {
    let limit = PluginError::LoadOrder(loadorder::Error::TooManyActivePlugins {
        light_count: 0,
        medium_count: 0,
        full_count: 255,
    });
    let locked = PluginError::LoadOrder(loadorder::Error::IoError(
        PathBuf::from("plugins.txt"),
        std::io::Error::from(std::io::ErrorKind::PermissionDenied),
    ));
    let other = PluginError::UnknownPlugin("Example.esp".into());
    assert!(limit.is_plugin_limit() && !limit.is_file_access());
    assert!(locked.is_file_access() && !locked.is_plugin_limit());
    assert!(!other.is_file_access() && !other.is_plugin_limit());
}

fn listed(fixture: &Fixture) -> Vec<String> {
    fs::read_to_string(fixture.manager.settings.active_plugins_file())
        .unwrap()
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

#[test]
fn removed_plugins_leave_plugins_txt() {
    let mut fixture = Fixture::new("skyrimse");
    fixture.plugin("Skyrim.esm", 1, &[]);
    fixture.plugin("Kept.esp", 0, &[]);
    fixture.plugins_txt("*Gone.esp\n*Kept.esp\n");
    fixture.manager.prune_removed(&["Gone.esp".into()]).unwrap();
    assert_eq!(listed(&fixture), ["*Kept.esp"]);
    // Nothing to prune and no list yet: no file is created.
    fs::remove_file(fixture.manager.settings.active_plugins_file()).unwrap();
    fixture.manager.prune_removed(&["Gone.esp".into()]).unwrap();
    assert!(!fixture.manager.settings.active_plugins_file().exists());
}

#[test]
fn apply_sets_order_and_activation_in_one_write() {
    let mut fixture = Fixture::new("skyrimse");
    fixture.plugin("Skyrim.esm", 1, &[]);
    fixture.plugin("Core.esm", 1, &["Skyrim.esm"]);
    fixture.plugin("First.esp", 0, &[]);
    fixture.plugin("Second.esp", 0, &[]);
    fixture.plugins_txt("*Core.esm\n*First.esp\nSecond.esp\n");
    let failures = fixture
        .manager
        .apply(
            &["Second.esp".into(), "First.esp".into()],
            &["First.esp".into(), "Skyrim.esm".into()],
            &["Second.esp".into()],
        )
        .unwrap();
    assert!(failures.is_empty());
    assert_eq!(listed(&fixture), ["*Core.esm", "*Second.esp", "First.esp"]);
    // The implicitly active master stays on.
    assert!(fixture.manager.load().unwrap()[0].active);
}

#[test]
fn apply_skips_an_order_the_game_would_refuse() {
    let mut fixture = Fixture::new("skyrimse");
    fixture.plugin("Skyrim.esm", 1, &[]);
    fixture.plugin("Core.esm", 1, &["Skyrim.esm"]);
    fixture.plugin("Patch.esp", 0, &[]);
    fixture.plugins_txt("*Core.esm\nPatch.esp\n");
    let failures = fixture
        .manager
        .apply(&["Patch.esp".into(), "Core.esm".into()], &[], &["Patch.esp".into()])
        .unwrap();
    assert!(failures.is_empty());
    assert_eq!(listed(&fixture), ["*Core.esm", "*Patch.esp"]);
}

#[test]
fn apply_reports_plugins_past_the_limit_and_keeps_the_rest() {
    let mut fixture = Fixture::new("skyrimse");
    fixture.plugin("Skyrim.esm", 1, &[]);
    let mut names = Vec::new();
    for index in 0..256 {
        let name = format!("Plugin{index:03}.esp");
        fixture.plugin(&name, 0, &[]);
        names.push(name);
    }
    fixture.plugins_txt(&names.join("\n"));
    let failures = fixture.manager.apply(&[], &[], &names).unwrap();
    // Skyrim.esm takes one of the 255 full slots.
    assert_eq!(failures.len(), 2);
    assert!(failures.iter().all(|(_, error)| error.is_plugin_limit()));
    let active = fixture.manager.load().unwrap().into_iter().filter(|p| p.active).count();
    assert_eq!(active, 255);
}

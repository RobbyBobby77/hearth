use hearth_core::{DeployTarget, GameDef, GameFamily, GameId, noop_sink};
use hearth_install::fomod::{self, FomodEnv, ModuleConfig, PluginType, Selections, TitlePosition};
use hearth_install::{Analysis, InstallError, analyze, apply_plan};
use std::fs;
use std::path::{Path, PathBuf};

const CONFIG: &[u8] = include_bytes!("fixtures/ModuleConfig.xml");
const INFO: &[u8] = include_bytes!("fixtures/info.xml");
const UTF16_CONFIG: &[u8] = include_bytes!("fixtures/ModuleConfig-utf16.xml");

fn write(root: &Path, rel: &str, data: &[u8]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn package() -> (tempfile::TempDir, PathBuf, FomodEnv) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("Package");
    write(&base, "FoMoD/MODULECONFIG.XML", CONFIG);
    write(&base, "FoMoD/InFo.XmL", INFO);
    for file in [
        "stock/Theme.esp",
        "stock/Meshes/Oak.nif",
        "Manual.txt",
        "Variants/Deluxe.esp",
        "Variants/Patched.esp",
        "Variants/Current.esp",
        "Low.esp",
        "Alpha.txt",
        "Beta.txt",
        "Always.txt",
        "Usable.txt",
    ] {
        write(&base, file, file.as_bytes());
    }
    let env = FomodEnv {
        active_plugins: ["base.esm".to_owned()].into(),
        installed_files: ["meshes/OLD.nif".to_owned()].into(),
        game_version: Some("1.11.0".into()),
        script_extender_version: None,
    };
    (temp, base, env)
}

fn bethesda() -> GameDef {
    GameDef {
        id: GameId::new("fallout4"),
        name: "Fallout 4".into(),
        nexus_domain: "fallout4".into(),
        family: GameFamily::Bethesda,
        support: hearth_core::GameSupport::Full,
        store_ids: Default::default(),
        executable: "Fallout4.exe".into(),
        required_files: vec![],
        mod_dir: "Data".into(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

#[test]
fn nested_case_insensitive_installer_and_serializable_model() {
    let (temp, expected_base, _) = package();
    write(temp.path(), "Separate.esp", b"another root");
    let Analysis::Fomod { config, base } = analyze(temp.path(), &bethesda()).unwrap() else {
        panic!("expected a FOMOD wizard");
    };
    assert_eq!(base, fs::canonicalize(expected_base).unwrap());
    assert_eq!(config.module_name, "Hearth & Home");
    assert_eq!(config.module_name_position, TitlePosition::RightOfImage);
    assert_eq!(config.module_name_colour, "85c9ff");
    let image = config.module_image.as_ref().unwrap();
    assert_eq!(image.path.as_deref(), Some("FoMoD/Cover.png"));
    assert_eq!(image.height, 144);
    assert!(image.show_image && !image.show_fade);
    assert_eq!(
        config.info.as_ref().unwrap().author.as_deref(),
        Some("Workshop")
    );
    assert_eq!(config.info.as_ref().unwrap().groups, ["Furniture"]);
    assert_eq!(
        config
            .steps
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["Z. Core", "A. Patches"]
    );
    let deluxe = &config.steps[0].groups[0].plugins[0];
    assert_eq!(deluxe.name, "Deluxe");
    assert_eq!(deluxe.description, "Detailed version ★");
    assert_eq!(deluxe.image.as_deref(), Some("FoMoD/Preview.png"));
    assert_eq!(config.steps[0].groups[1].plugins[0].name, "Optional");
    assert_eq!(config.steps[1].groups[0].plugins[0].name, "Legacy");
    assert_eq!(
        serde_json::from_str::<ModuleConfig>(&serde_json::to_string(&config).unwrap()).unwrap(),
        config
    );
}

#[test]
fn all_group_types_choose_defaults_and_validate_cardinality() {
    let (_temp, base, env) = package();
    let cfg = fomod::parse(&base).unwrap();
    let selected = fomod::default_selections(&cfg, &env);
    assert_eq!(selected.group(0, 0).unwrap(), &[0].into());
    assert!(selected.group(0, 1).unwrap().is_empty());
    assert_eq!(selected.group(0, 2).unwrap(), &[0, 1].into());
    assert_eq!(selected.group(1, 0).unwrap(), &[1].into());
    assert!(selected.group(1, 1).unwrap().is_empty());
    assert!(fomod::validate(&cfg, &selected, &env).is_empty());
    assert_eq!(
        serde_json::from_str::<Selections>(&serde_json::to_string(&selected).unwrap()).unwrap(),
        selected
    );

    let mut invalid = selected;
    // Deluxe sets the flag that keeps the second step visible.
    invalid.set(0, 0, [0, 1]);
    invalid.set(0, 1, [0, 1]);
    invalid.set(0, 2, [0]);
    invalid.set(1, 0, []);
    invalid.set(1, 1, [0]); // SelectAny has no minimum or maximum beyond valid indices.
    let errors = fomod::validate(&cfg, &invalid, &env);
    assert_eq!(errors.len(), 5, "{errors:?}");
    assert!(errors.iter().any(|e| e.contains("exactly one")));
    assert!(errors.iter().any(|e| e.contains("at most one")));
    assert!(errors.iter().any(|e| e.contains("\"Blocked\" is unusable")));
    assert!(errors.iter().any(|e| e.contains("at least one")));
    assert!(errors.iter().any(|e| e.contains("all options")));
    assert!(matches!(
        fomod::resolve(&cfg, &base, &invalid, &env),
        Err(InstallError::InvalidSelections(_))
    ));
}

#[test]
fn visible_flags_conditional_priorities_and_unselected_file_rules() {
    let (temp, base, env) = package();
    let cfg = fomod::parse(&base).unwrap();
    let mut selected = fomod::default_selections(&cfg, &env);
    assert_eq!(fomod::visible_steps(&cfg, &selected, &env), [0, 1]);
    assert_eq!(
        fomod::plugin_type(&cfg, &selected, &env, 1, 0, 1),
        Some(PluginType::Recommended)
    );
    assert_eq!(
        fomod::plugin_type(&cfg, &selected, &env, 1, 1, 0),
        Some(PluginType::CouldBeUsable)
    );
    let plan = fomod::resolve(&cfg, &base, &selected, &env).unwrap();
    assert_eq!(plan.target, DeployTarget::ModDir);
    let stage = temp.path().join("stage");
    apply_plan(&plan, &stage, noop_sink()).unwrap();
    assert_eq!(
        fs::read(stage.join("theme.ESP")).unwrap(),
        b"Variants/Patched.esp"
    );
    assert_eq!(
        fs::read(stage.join("Patches/Current.esp")).unwrap(),
        b"Variants/Current.esp"
    );
    for path in [
        "Meshes/Oak.nif",
        "Alpha.txt",
        "Beta.txt",
        "Manual.txt",
        "Always.txt",
        "Usable.txt",
    ] {
        assert!(stage.join(path).is_file(), "{path}");
    }
    assert!(!stage.join("never.txt").exists());

    selected.set(0, 0, [1]);
    assert_eq!(fomod::visible_steps(&cfg, &selected, &env), [0]);
    let plan = fomod::resolve(&cfg, &base, &selected, &env).unwrap();
    let theme = plan
        .files
        .iter()
        .find(|file| file.dst == "Theme.esp")
        .unwrap();
    assert_eq!(fs::read(&theme.src).unwrap(), b"stock/Theme.esp");
    assert!(
        !plan
            .files
            .iter()
            .any(|file| file.dst.starts_with("Patches/"))
    );
}

#[test]
fn a_hidden_step_never_blocks_validation() {
    let (_temp, base, env) = package();
    let cfg = fomod::parse(&base).unwrap();
    // Standard hides "A. Patches", whose SelectAtLeastOne group then has no answer.
    let mut selected = fomod::default_selections(&cfg, &env);
    selected.set(0, 0, [1]);
    selected.set(1, 0, []);
    selected.set(1, 1, []);
    assert_eq!(fomod::visible_steps(&cfg, &selected, &env), [0]);
    assert!(fomod::validate(&cfg, &selected, &env).is_empty());
    fomod::resolve(&cfg, &base, &selected, &env).unwrap();

    // The same empty answer on a visible step is still refused.
    selected.set(0, 0, [0]);
    let errors = fomod::validate(&cfg, &selected, &env);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("at least one"));
}

#[test]
fn dependency_alternatives_and_required_plugin_validation() {
    let (_temp, base, mut env) = package();
    let cfg = fomod::parse(&base).unwrap();
    assert!(fomod::module_dependencies_met(&cfg, &env));
    env.installed_files.insert("Blocked.esp".into());
    assert!(!fomod::module_dependencies_met(&cfg, &env));
    let mut selected = fomod::default_selections(&cfg, &env);
    assert!(matches!(
        fomod::resolve(&cfg, &base, &selected, &env),
        Err(InstallError::UnmetDependencies)
    ));
    env.active_plugins.insert("ALTERNATIVE.esm".into());
    assert!(fomod::module_dependencies_met(&cfg, &env));
    selected.set(0, 2, [1]);
    assert!(matches!(
        fomod::resolve(&cfg, &base, &selected, &env),
        Err(InstallError::InvalidSelections(message)) if message.contains("First") && message.contains("required")
    ));
    env.game_version = Some("1.9.12".into());
    assert!(!fomod::module_dependencies_met(&cfg, &env));
}

#[test]
fn extender_version_controls_plugin_usability() {
    let (_temp, base, mut env) = package();
    let config = std::str::from_utf8(CONFIG).unwrap().replace(
        "<gameDependency version=\"1.0\" />",
        "<f4seDependency version=\"0.6.23.0\" />",
    );
    write(&base, "FoMoD/MODULECONFIG.XML", config.as_bytes());
    let mut cfg = fomod::parse(&base).unwrap();
    let selected = fomod::default_selections(&cfg, &env);
    // Keep the step visible and isolate the extender-dependent type pattern.
    cfg.steps[1].groups[0].plugins[1]
        .type_descriptor
        .patterns
        .remove(0);
    for (version, expected) in [
        // Unknown passes: Hearth can't always read the loader's version.
        (None, PluginType::Optional),
        (Some("0.6.9"), PluginType::NotUsable),
        (Some(" 0.6.23 "), PluginType::Optional),
        (Some("0.7"), PluginType::Optional),
    ] {
        env.script_extender_version = version.map(str::to_owned);
        assert_eq!(
            fomod::plugin_type(&cfg, &selected, &env, 1, 0, 1),
            Some(expected),
            "{version:?}"
        );
    }
}

#[test]
fn game_version_conditions_pick_files_for_the_installed_version() {
    let (temp, base, mut env) = package();
    // A next-gen patch over an old-gen fallback, as Fallout 4 installers ship.
    let config = std::str::from_utf8(CONFIG)
        .unwrap()
        .replace("<gameDependency version=\"1.10\" />", "")
        .replace(
            "<flagDependency flag=\"Unset\" value=\"\" />",
            "<gameDependency version=\"1.10.980\" />",
        );
    write(&base, "FoMoD/MODULECONFIG.XML", config.as_bytes());
    let cfg = fomod::parse(&base).unwrap();
    let theme = |env: &FomodEnv| {
        let selected = fomod::default_selections(&cfg, env);
        let plan = fomod::resolve(&cfg, &base, &selected, env).unwrap();
        let file = plan.files.iter().find(|f| f.dst.eq_ignore_ascii_case("theme.esp")).unwrap();
        fs::read(&file.src).unwrap()
    };
    for (version, expected) in [
        (Some("1.10.984.0"), &b"Variants/Patched.esp"[..]),
        (Some("1.10.980"), b"Variants/Patched.esp"),
        (Some("1.10.163.0"), b"Variants/Deluxe.esp"),
        (Some("not a version"), b"Variants/Deluxe.esp"),
        (None, b"Variants/Deluxe.esp"),
    ] {
        env.game_version = version.map(str::to_owned);
        assert_eq!(theme(&env), expected, "{version:?}");
    }
    drop(temp);
}

#[test]
fn unknown_game_versions_fail_and_unknown_extender_versions_pass() {
    let (_temp, base, mut env) = package();
    let mut cfg = fomod::parse(&base).unwrap();
    cfg.module_dependencies = None;
    let current = &mut cfg.steps[1].groups[0].plugins[1].type_descriptor;
    current.patterns.remove(0);
    let selected = fomod::default_selections(&cfg, &env);
    env.game_version = None;
    env.script_extender_version = None;
    for (dependency, expected) in [
        (fomod::Dependency::Game { version: "1.0".into() }, PluginType::NotUsable),
        (fomod::Dependency::Game { version: "0".into() }, PluginType::Optional),
        (
            fomod::Dependency::ScriptExtender { extender: "f4se".into(), version: "0.6.23".into() },
            PluginType::Optional,
        ),
        (
            fomod::Dependency::ScriptExtender { extender: "f4se".into(), version: "0.0".into() },
            PluginType::Optional,
        ),
    ] {
        cfg.steps[1].groups[0].plugins[1].type_descriptor.patterns[0].dependencies.conditions =
            vec![dependency.clone()];
        assert_eq!(
            fomod::plugin_type(&cfg, &selected, &env, 1, 0, 1),
            Some(expected),
            "{dependency:?}"
        );
    }
}

#[test]
fn parses_utf8_bom_and_utf16_in_both_byte_orders() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let name = "fomod/ModuleConfig.xml";
    let mut utf8 = vec![0xef, 0xbb, 0xbf];
    utf8.extend_from_slice(CONFIG);
    write(root, name, &utf8);
    assert_eq!(fomod::parse(root).unwrap().module_name, "Hearth & Home");

    write(root, name, UTF16_CONFIG);
    assert_eq!(fomod::parse(root).unwrap().module_name, "Éditions 東京");
    let big_endian: Vec<_> = UTF16_CONFIG
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|pair| [pair[1], pair[0]])
        .collect();
    write(root, name, &big_endian);
    assert_eq!(fomod::parse(root).unwrap().module_name, "Éditions 東京");
}

#[test]
fn rejects_csharp_scripts() {
    let temp = tempfile::tempdir().unwrap();
    write(
        temp.path(),
        "Wrapper/FoMoD/SCRIPT.CS",
        b"// a C# install script",
    );
    assert!(matches!(
        analyze(temp.path(), &bethesda()),
        Err(InstallError::UnsupportedScript)
    ));
    assert!(matches!(
        fomod::parse(&temp.path().join("Wrapper")),
        Err(InstallError::UnsupportedScript)
    ));
}

#[test]
fn rejects_unsafe_source_and_destination_paths() {
    let (_temp, base, env) = package();
    let mut cfg = fomod::parse(&base).unwrap();
    let selected = fomod::default_selections(&cfg, &env);
    cfg.required_install_files[0].source = "../outside".into();
    assert!(matches!(
        fomod::resolve(&cfg, &base, &selected, &env),
        Err(InstallError::UnsafePath(_))
    ));
    cfg.required_install_files[0].source = "Stock".into();
    cfg.required_install_files[0].destination = Some("D:\\Escape".into());
    assert!(matches!(
        fomod::resolve(&cfg, &base, &selected, &env),
        Err(InstallError::UnsafePath(_))
    ));
}

const SELECT_ALL_CONFIG: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
  <moduleName>Select All</moduleName>
  <installSteps order="Explicit">
    <installStep name="Core">
      <optionalFileGroups order="Explicit">
        <group name="Everything" type="SelectAll">
          <plugins order="Explicit">
            <plugin name="Main">
              <description />
              <files><file source="Main.esp" /></files>
              <typeDescriptor><type name="Required" /></typeDescriptor>
            </plugin>
            <plugin name="Old Patch">
              <description />
              <files><file source="Old.esp" /></files>
              <typeDescriptor><type name="NotUsable" /></typeDescriptor>
            </plugin>
            <plugin name="Extras">
              <description />
              <files><file source="Extras.esp" /></files>
              <typeDescriptor><type name="Optional" /></typeDescriptor>
            </plugin>
          </plugins>
        </group>
      </optionalFileGroups>
    </installStep>
  </installSteps>
</config>"#;

fn planned(plan: &hearth_install::InstallPlan) -> Vec<&str> {
    let mut files: Vec<_> = plan.files.iter().map(|file| file.dst.as_str()).collect();
    files.sort_unstable();
    files
}

#[test]
fn select_all_group_requires_only_usable_options() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    write(base, "fomod/ModuleConfig.xml", SELECT_ALL_CONFIG.as_bytes());
    for file in ["Main.esp", "Old.esp", "Extras.esp"] {
        write(base, file, file.as_bytes());
    }
    let cfg = fomod::parse(base).unwrap();
    let env = FomodEnv::default();

    // The wizard shows the unusable option unticked because it won't be installed.
    let defaults = fomod::default_selections(&cfg, &env);
    assert_eq!(defaults.group(0, 0).unwrap(), &[0, 2].into());
    assert!(fomod::validate(&cfg, &defaults, &env).is_empty());
    let plan = fomod::resolve(&cfg, base, &defaults, &env).unwrap();
    assert_eq!(planned(&plan), ["Extras.esp", "Main.esp"]);

    // Vortex pre-selects every option in the group, so recorded choices may include it.
    let mut everything = Selections::default();
    everything.set(0, 0, [0, 1, 2]);
    assert!(fomod::validate(&cfg, &everything, &env).is_empty());
    let plan = fomod::resolve(&cfg, base, &everything, &env).unwrap();
    assert_eq!(planned(&plan), ["Extras.esp", "Main.esp"]);

    let mut missing = Selections::default();
    missing.set(0, 0, [0, 1]);
    assert!(fomod::validate(&cfg, &missing, &env)[0].contains("all options"));
    assert!(matches!(
        fomod::resolve(&cfg, base, &missing, &env),
        Err(InstallError::InvalidSelections(message)) if message.contains("all options")
    ));
}

#[test]
fn boolean_attributes_ignore_case() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let config = SELECT_ALL_CONFIG
        .replace(
            "<moduleName>",
            r#"<moduleImage path="Cover.png" showImage="False" showFade="TRUE" /><moduleName>"#,
        )
        .replace(
            r#"<file source="Extras.esp" />"#,
            r#"<file source="Extras.esp" alwaysInstall="True" installIfUsable="FALSE" />"#,
        );
    write(base, "fomod/ModuleConfig.xml", config.as_bytes());
    let cfg = fomod::parse(base).unwrap();
    let image = cfg.module_image.unwrap();
    assert!(!image.show_image && image.show_fade);
    let rule = &cfg.steps[0].groups[0].plugins[2].files[0];
    assert!(rule.always_install && !rule.install_if_usable);
}

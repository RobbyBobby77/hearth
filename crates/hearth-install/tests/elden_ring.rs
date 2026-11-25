use hearth_core::{DeployTarget, GameId};
use hearth_install::{Analysis, analyze};
use std::fs;
use std::path::Path;

fn game() -> hearth_core::GameDef {
    hearth_games::find_game(&GameId::new("eldenring")).unwrap()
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
        panic!("expected an Elden Ring plan");
    };
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert!(plan.files.iter().all(|file| file.src.is_absolute()));
    plan.files.into_iter().map(|file| file.dst).collect()
}

fn manual(root: &Path) -> bool {
    matches!(analyze(root, &game()).unwrap(), Analysis::NeedsManual { .. })
}

#[test]
fn regulation_bin_goes_to_the_mod_folder_not_the_game_root() {
    let wrapped = tempfile::tempdir().unwrap();
    write(wrapped.path(), &["Merchant/regulation.bin", "Merchant/readme.txt"]);
    assert_eq!(
        destinations(wrapped.path()),
        ["Game/modengine2/mod/merchant/regulation.bin"]
    );

    let bare = tempfile::tempdir().unwrap();
    write(bare.path(), &["regulation.bin"]);
    assert_eq!(
        destinations(bare.path()),
        ["Game/modengine2/mod/__hearth_mod__/regulation.bin"]
    );

    let nested = tempfile::tempdir().unwrap();
    write(nested.path(), &["Game/Merchant/Regulation.BIN"]);
    assert_eq!(
        destinations(nested.path()),
        ["Game/modengine2/mod/merchant/regulation.bin"]
    );
}

#[test]
fn parts_keep_their_path_and_the_folder_name_is_canonical() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Cleavers/Parts/wp_a_0000.partsbnd.dcx"]);
    assert_eq!(
        destinations(temp.path()),
        ["Game/modengine2/mod/cleavers/parts/wp_a_0000.partsbnd.dcx"]
    );
}

#[test]
fn two_regulation_mods_in_one_archive_keep_separate_folders() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["Merchant/regulation.bin", "Cleavers/regulation.bin"]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Game/modengine2/mod/cleavers/regulation.bin",
            "Game/modengine2/mod/merchant/regulation.bin",
        ]
    );
}

#[test]
fn seamless_coop_stays_in_the_game_folder() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &[
        "ersc_launcher.exe",
        "ersc_settings.ini",
        "SeamlessCoop/ersc.dll",
        "SeamlessCoop/notes.txt",
        "readme.txt",
    ]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Game/SeamlessCoop/ersc.dll",
            "Game/SeamlessCoop/notes.txt",
            "Game/ersc_launcher.exe",
            "Game/ersc_settings.ini",
        ]
    );

    let wrapped = tempfile::tempdir().unwrap();
    write(wrapped.path(), &[
        "Game/ersc_launcher.exe",
        "Game/SeamlessCoop/sub/elden_ring_seamless_coop.dll",
    ]);
    assert_eq!(
        destinations(wrapped.path()),
        [
            "Game/SeamlessCoop/elden_ring_seamless_coop.dll",
            "Game/ersc_launcher.exe",
        ]
    );
}

#[test]
fn seamless_and_an_asset_mod_split_file_by_file() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &[
        "ersc_launcher.exe",
        "SeamlessCoop/ersc.dll",
        "Merchant/regulation.bin",
    ]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Game/SeamlessCoop/ersc.dll",
            "Game/ersc_launcher.exe",
            "Game/modengine2/mod/merchant/regulation.bin",
        ]
    );
}

#[test]
fn mod_engine_package_strips_its_wrapper_and_skips_the_shipped_config() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &[
        "ModEngine-2.1.0.0-win64/modengine2_launcher.exe",
        "ModEngine-2.1.0.0-win64/modengine2.dll",
        "ModEngine-2.1.0.0-win64/launchmod_eldenring.bat",
        "ModEngine-2.1.0.0-win64/config_eldenring.toml",
        "ModEngine-2.1.0.0-win64/mod/readme.txt",
    ]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Game/modengine2/launchmod_eldenring.bat",
            "Game/modengine2/modengine2.dll",
            "Game/modengine2/modengine2_launcher.exe",
        ]
    );
}

#[test]
fn official_mod_engine_release_keeps_its_runtime_and_crash_handler() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &[
        "ModEngine-2.1.0.0-win64/modengine2_launcher.exe",
        "ModEngine-2.1.0.0-win64/modengine2/bin/modengine2.dll",
        "ModEngine-2.1.0.0-win64/modengine2/bin/lua.dll",
        "ModEngine-2.1.0.0-win64/modengine2/crashpad/crashpad_handler.exe",
        "ModEngine-2.1.0.0-win64/config_eldenring.toml",
    ]);
    assert_eq!(
        destinations(temp.path()),
        [
            "Game/modengine2/modengine2/bin/lua.dll",
            "Game/modengine2/modengine2/bin/modengine2.dll",
            "Game/modengine2/modengine2/crashpad/crashpad_handler.exe",
            "Game/modengine2/modengine2_launcher.exe",
        ]
    );
}

#[test]
fn elden_mod_loader_dlls_use_game_mods_and_a_lone_dll_uses_mod_engine() {
    let loader = tempfile::tempdir().unwrap();
    write(loader.path(), &["dinput8.dll", "mods/foo.dll"]);
    assert_eq!(
        destinations(loader.path()),
        ["Game/dinput8.dll", "Game/mods/foo.dll"]
    );

    let hook = tempfile::tempdir().unwrap();
    write(hook.path(), &["cool.dll", "hook.ini"]);
    assert_eq!(
        destinations(hook.path()),
        ["Game/modengine2/cool.dll", "Game/modengine2/hook.ini"]
    );
}

#[test]
fn a_native_dll_outside_mod_engine_needs_a_manual_pick() {
    let loose = tempfile::tempdir().unwrap();
    write(loose.path(), &["steam_api64.dll"]);
    assert!(manual(loose.path()));

    let packed = tempfile::tempdir().unwrap();
    write(packed.path(), &[
        "ModEngine-2.1.0.0-win64/modengine2_launcher.exe",
        "ModEngine-2.1.0.0-win64/steam_api64.dll",
    ]);
    assert_eq!(
        destinations(packed.path()),
        [
            "Game/modengine2/modengine2_launcher.exe",
            "Game/modengine2/steam_api64.dll",
        ]
    );
}

#[test]
fn ambiguous_archives_are_left_for_the_player() {
    let protected = tempfile::tempdir().unwrap();
    write(protected.path(), &["start_protected_game.exe", "regulation.bin"]);
    assert!(manual(protected.path()));

    let config = tempfile::tempdir().unwrap();
    write(config.path(), &["config_eldenring.toml"]);
    assert!(manual(config.path()));

    let tool = tempfile::tempdir().unwrap();
    write(tool.path(), &["helper.exe"]);
    assert!(manual(tool.path()));

    let both = tempfile::tempdir().unwrap();
    write(both.path(), &["dinput8.dll", "modengine2_launcher.exe"]);
    assert!(manual(both.path()));

    let duplicate = tempfile::tempdir().unwrap();
    write(duplicate.path(), &["cool.dll", "extra/cool.dll"]);
    assert!(manual(duplicate.path()));
}

#[test]
fn fomod_still_opens() {
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["fomod/ModuleConfig.xml", "Merchant/regulation.bin"]);
    fs::write(
        temp.path().join("fomod/ModuleConfig.xml"),
        include_bytes!("fixtures/ModuleConfig.xml"),
    ).unwrap();
    assert!(matches!(analyze(temp.path(), &game()).unwrap(), Analysis::Fomod { .. }));
}

#[test]
fn fomod_routes_regulation_to_mod_engine_instead_of_the_game_file() {
    use hearth_install::fomod::{self, FomodEnv};

    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), &["optional/regulation.bin"]);
    let xml = r#"<config><moduleName>Merchant</moduleName><requiredInstallFiles>
      <file source="optional/regulation.bin" destination="gAmE/REGULATION.bin" />
    </requiredInstallFiles></config>"#;
    fs::create_dir(temp.path().join("fomod")).unwrap();
    fs::write(temp.path().join("fomod/ModuleConfig.xml"), xml).unwrap();
    let Analysis::Fomod { config, base } = analyze(temp.path(), &game()).unwrap() else {
        panic!("expected a FOMOD");
    };
    let env = FomodEnv::default();
    let selections = fomod::default_selections(&config, &env);
    let plan = fomod::resolve_for_game(&config, &base, &selections, &env, &game()).unwrap();
    assert_eq!(plan.target, DeployTarget::GameRoot);
    assert_eq!(plan.files[0].dst, "Game/modengine2/mod/__hearth_mod__/regulation.bin");
}

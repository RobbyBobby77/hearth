use super::*;
use crate::tests::game;

#[test]
fn skse_compares_runtime_builds_and_accepts_matching_files_with_old_leftovers() {
    let extender = Extender::for_game(&game("skyrimse")).unwrap();
    let old = runtime_version(&extender, "SKSE64_1_6_640.DLL").unwrap();
    let current = runtime_version(&extender, "skse64_1_6_1170.dll").unwrap();
    assert_eq!(current, [1, 6, 1170, 0]);
    for filename in [
        "skse64_steam_loader.dll",
        "skse64_1_6_foobar.dll",
        "skse64_1_6_1170_5.dll",
    ] {
        assert_eq!(runtime_version(&extender, filename), None);
    }
    let actual = [1, 6, 1170, 1];
    let issue = version_issue(&extender, actual, &[old]).unwrap();
    assert_eq!(issue.code, "skse-version-mismatch");
    assert_eq!(issue.severity, Severity::Error);
    assert_eq!(issue.title, "SKSE doesn't match your game version");
    assert_eq!(issue.fix, Some(SKSE.fix()));
    assert!(version_issue(&extender, actual, &[old, current]).is_none());
    assert!(version_issue(&extender, actual, &[]).is_none());
    assert!(version_issue(&extender, [0; 4], &[old]).is_none());
}

#[test]
fn f4se_compares_runtime_builds() {
    let extender = Extender::for_game(&game("fallout4")).unwrap();
    let runtime = runtime_version(&extender, "f4se_1_10_984.dll").unwrap();
    assert_eq!(runtime, [1, 10, 984, 0]);
    assert_eq!(runtime_version(&extender, "f4sevr_1_2_72.dll"), None);
    let issue = version_issue(&extender, [1, 10, 163, 0], &[runtime]).unwrap();
    assert_eq!(issue.code, "f4se-version-mismatch");
    assert_eq!(issue.fix, Some(F4SE.fix()));
    assert!(version_issue(&extender, runtime, &[runtime]).is_none());
}

#[test]
fn nvse_matches_known_runtime_and_leaves_ambiguous_epic_patch_alone() {
    let extender = Extender::for_game(&game("falloutnv")).unwrap();
    let runtime = runtime_version(&extender, "nvse_1_4.dll").unwrap();
    assert_eq!(runtime, [1, 4, 0, 525]);
    assert_eq!(runtime_version(&extender, "nvse_1_4ng.dll"), Some(runtime));
    assert_eq!(runtime_version(&extender, "nvse_steam_loader.dll"), None);
    let issue = version_issue(&extender, [1, 4, 0, 500], &[runtime]).unwrap();
    assert_eq!(issue.code, "nvse-version-mismatch");
    assert!(matches!(issue.fix, Some(Fix::OpenUrl { .. })));
    assert!(version_issue(&extender, [1, 4, 0, 1338], &[runtime]).is_none());
    assert!(version_issue(&extender, runtime, &[runtime]).is_none());
}

#[test]
fn extender_issue_titles_fit_long_unicode_mod_names() {
    let title = needs_extender_title(&"龍".repeat(100), "SKSE");
    assert_eq!(title.chars().count(), 60);
    assert!(title.ends_with("… needs SKSE"));
}

#[cfg(windows)]
#[test]
fn reads_real_windows_executable_and_checks_root_dlls() {
    let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    let source = windows.join("System32/notepad.exe");
    let version = file_version(&source).expect("Notepad should have a fixed file version");
    assert!(version[0] > 0);

    let dir = tempfile::tempdir().unwrap();
    let game = game("skyrimse");
    let copied = dir.path().join(&game.executable);
    fs::copy(&source, &copied).unwrap();
    let copied_version = file_version(&copied).expect("The test executable needs a file version");
    let input = SetupCheck {
        game: &game,
        game_root: dir.path(),
        mod_dir: Path::new("Data"),
        plugins: &[],
    };
    let [major, minor, build, _] = copied_version;
    let stale = format!("skse64_{major}_{minor}_{}.dll", build ^ 1);
    let matching = format!("SKSE64_{major}_{minor}_{build}.DLL");
    let nested = dir.path().join("Data");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join(&stale), []).unwrap();
    assert_eq!(check_setup(&input), None);
    fs::write(dir.path().join(&stale), []).unwrap();
    assert_eq!(check_setup(&input).unwrap().code, "skse-version-mismatch");
    fs::write(dir.path().join(matching), []).unwrap();
    assert_eq!(check_setup(&input), None);
}

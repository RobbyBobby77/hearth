//! Health checks for Elden Ring.
//!
//! Playing the official game with Easy Anti-Cheat while `regulation.bin` or
//! other files are modified can ban the account. Seamless Co-op's author says
//! that mod stays off FromSoftware's servers
//! (<https://www.nexusmods.com/eldenring/mods/510>). Hearth still warns:
//! launching `start_protected_game.exe`, or copying a Seamless save back to a
//! vanilla `.sl2`, is the ban risk. The Nexus toggler is mods/90
//! ("Anti-cheat toggler and offline launcher", TechieW).
//!
//! Mod Engine 2 is the GitHub project soulsmods/ModEngine2, not a Nexus mod.
//! Asset files under `Game/modengine2/mod/<id>/` do nothing without
//! `modengine2_launcher.exe`. Hearth does not download it.
//!
//! Elden Mod Loader (`dinput8.dll`, Nexus mods/117) loads `Game/mods`. Mod
//! Engine 2 does not. When both are installed, Hearth launches Mod Engine 2.

use std::path::Path;

use hearth_core::paths::game_path;

use crate::{ArchiveOverride, Fix, Issue, ModCheck, Severity};

const TOGGLER_MOD: u64 = 90;
const ME2_RELEASES: &str = "https://github.com/soulsmods/ModEngine2/releases";

pub fn mod_file_override_issues(pairs: &[ArchiveOverride]) -> Vec<Issue> {
    pairs
        .iter()
        .filter(|pair| pair.files > 0 && pair.winner != pair.loser)
        .map(|pair| {
            let files = if pair.files == 1 {
                "1 file".to_string()
            } else {
                format!("{} files", pair.files)
            };
            Issue::new(
                "mod-file-override",
                Severity::Warning,
                &format!("{} overrides {files} from {}", pair.winner, pair.loser),
                format!(
                    "Both mods include the same path. Mod Engine 2 uses the copy from the first enabled mod in config_eldenring.toml ({}). The copies in {} do nothing. Drag {} above {} on the Load order page to use its files instead.",
                    pair.winner, pair.loser, pair.loser, pair.winner
                ),
            )
        })
        .collect()
}

pub(super) fn check_mod(input: &ModCheck<'_>, issues: &mut Vec<Issue>) {
    let files = rel_files(input.staging_dir);
    if files.is_empty() {
        return;
    }
    let loader_pack = files.iter().any(|rel| file_name(rel).eq_ignore_ascii_case("modengine2_launcher.exe"));
    let assets = files.iter().any(|rel| is_asset(rel));
    let seamless = files.iter().any(|rel| is_seamless(rel));
    let external_dll = !loader_pack && files.iter().any(|rel| is_external_dll(rel));
    let dinput = files.iter().any(|rel| file_name(rel).eq_ignore_ascii_case("dinput8.dll"));
    if assets || seamless || external_dll || dinput {
        issues.push(ban_issue());
    }
    if (assets || external_dll) && !has_me2(input) {
        issues.push(Issue::new(
            "missing-mod-engine",
            Severity::Warning,
            &format!("{} needs Mod Engine 2", input.mod_name),
            "Mod Engine 2 loads assets from Game/modengine2/mod and DLLs from external_dlls in its configuration. Install Mod Engine 2 with modengine2_launcher.exe in Game/modengine2.",
        ).shared(
            "Mods need Mod Engine 2",
            "Mod Engine 2 loads assets from Game/modengine2/mod and DLLs from external_dlls in its configuration. Install Mod Engine 2 with modengine2_launcher.exe in Game/modengine2.",
        ).with_fix(Fix::OpenUrl { url: ME2_RELEASES.into() }));
    }
    let wants_dll = files.iter().any(|rel| is_seamless_launcher(file_name(rel)));
    if wants_dll && !has_ersc_dll(input) {
        issues.push(Issue::new(
            "missing-seamless-dll",
            Severity::Warning,
            &format!("{} needs the Seamless Co-op DLL", input.mod_name),
            "Keep the SeamlessCoop folder next to the launcher in Game. Current releases load SeamlessCoop/ersc.dll and older releases use SeamlessCoop/elden_ring_seamless_coop.dll.",
        ).shared(
            "Mods need the Seamless Co-op DLL",
            "Keep the SeamlessCoop folder next to the launcher in Game. Current releases load SeamlessCoop/ersc.dll and older releases use SeamlessCoop/elden_ring_seamless_coop.dll.",
        ).with_fix(Fix::OpenNexusMod {
            domain: "eldenring".into(),
            mod_id: 510,
            name: "Seamless Co-op".into(),
        }));
    }
}

pub(super) fn setup_issues(game_root: &Path) -> Vec<Issue> {
    let game = game_path(game_root, "Game");
    let mut issues = Vec::new();
    let assets = dir_has_file(&game_path(&game, "modengine2/mod"));
    let mod_engine = game_path(&game, "modengine2/modengine2_launcher.exe").is_file();
    let hook = game_path(&game, "dinput8.dll").is_file();
    let modded = assets
        || hook
        || game_path(&game, "SeamlessCoop/ersc.dll").is_file()
        || game_path(&game, "SeamlessCoop/elden_ring_seamless_coop.dll").is_file()
        || game_path(&game, "ersc_launcher.exe").is_file()
        || game_path(&game, "launch_elden_ring_seamlesscoop.exe").is_file();
    if modded {
        issues.push(ban_issue());
    }
    if assets && !mod_engine {
        issues.push(Issue::new(
            "missing-mod-engine",
            Severity::Warning,
            "Asset mods need Mod Engine 2",
            "Regulation.bin and parts files are in Game/modengine2/mod, and modengine2_launcher.exe is not. Those files load through Mod Engine 2. Install it into Game/modengine2. Firefellow does not download it.",
        ).with_fix(Fix::OpenUrl { url: ME2_RELEASES.into() }));
    }
    if hook && mod_engine {
        issues.push(Issue::new(
            "two-loaders",
            Severity::Warning,
            "Elden Mod Loader is not used when Mod Engine 2 launches",
            "dinput8.dll loads DLLs from Game/mods. When you launch with Mod Engine 2, use its external_dlls list for DLL mods. On Linux, Steam controls the launch command.",
        ));
    }
    issues
}

fn ban_issue() -> Issue {
    Issue::new(
        "online-ban",
        // A standing risk while modded, not a fault: it stays listed but
        // doesn't count as a problem to fix.
        Severity::Warning,
        "Online play with modified files can ban you",
        "Playing on Elden Ring's official servers while regulation.bin or other files are modified can ban your account. Seamless Co-op uses separate matchmaking and saves. Keep Seamless saves out of vanilla .sl2 files. While these mods are deployed, avoid the protected launcher and keep official matchmaking off.",
    ).with_fix(Fix::OpenNexusMod {
        domain: "eldenring".into(),
        mod_id: TOGGLER_MOD,
        name: "Anti-cheat toggler and offline launcher".into(),
    })
}

fn has_me2(input: &ModCheck<'_>) -> bool {
    let launcher = "Game/modengine2/modengine2_launcher.exe";
    game_path(input.game_root, launcher).is_file()
        || std::iter::once(input.staging_dir)
            .chain(input.other_enabled_staging.iter().copied())
            .any(|root| game_path(root, launcher).is_file())
}

fn has_ersc_dll(input: &ModCheck<'_>) -> bool {
    let modern = "Game/SeamlessCoop/ersc.dll";
    let older = "Game/SeamlessCoop/elden_ring_seamless_coop.dll";
    game_path(input.game_root, modern).is_file()
        || game_path(input.game_root, older).is_file()
        || std::iter::once(input.staging_dir)
            .chain(input.other_enabled_staging.iter().copied())
            .any(|root| game_path(root, modern).is_file() || game_path(root, older).is_file())
}

fn is_asset(rel: &str) -> bool {
    let lower = forward(rel).to_ascii_lowercase();
    lower.contains("modengine2/mod/")
}

fn is_seamless(rel: &str) -> bool {
    let lower = forward(rel).to_ascii_lowercase();
    lower.contains("seamlesscoop/")
        || is_seamless_launcher(file_name(&lower))
        || file_name(&lower) == "ersc_settings.ini"
}

fn is_seamless_launcher(name: &str) -> bool {
    name.eq_ignore_ascii_case("ersc_launcher.exe")
        || name.eq_ignore_ascii_case("launch_elden_ring_seamlesscoop.exe")
}

fn is_external_dll(rel: &str) -> bool {
    let lower = forward(rel).to_ascii_lowercase();
    lower.contains("modengine2/")
        && lower.ends_with(".dll")
        && !lower.contains("modengine2/mod/")
        && !lower.ends_with("/modengine2.dll")
}

fn file_name(rel: &str) -> &str {
    rel.rsplit(['/', '\\']).next().unwrap_or(rel)
}

fn forward(rel: &str) -> String {
    rel.replace('\\', "/")
}

fn rel_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    walk(root, root, 0, &mut out);
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            walk(root, &entry.path(), depth + 1, out);
        } else if kind.is_file()
            && let Ok(rel) = entry.path().strip_prefix(root)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn dir_has_file(dir: &Path) -> bool {
    let mut found = Vec::new();
    walk(dir, dir, 0, &mut found);
    !found.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModCheck, SetupCheck, check_mod, check_setup};
    use hearth_core::{DeployTarget, GameDef, GameFamily, GameId, GameStore, StoreIds};
    use std::path::Path;

    fn game() -> GameDef {
        GameDef {
            id: GameId::new("eldenring"),
            name: "Elden Ring".into(),
            nexus_domain: "eldenring".into(),
            family: GameFamily::EldenRing,
            support: hearth_core::GameSupport::Full,
            store_ids: StoreIds { steam: vec![1_245_620], ..StoreIds::default() },
            executable: "Game/eldenring.exe".into(),
            required_files: vec![],
            install_rules: Default::default(),
            mod_dir: String::new(),
            script_extender: None,
            local_app_data_dir: None,
            my_games_dir: None,
        }
    }

    fn touch(dir: &Path, rel: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, rel).unwrap();
    }

    fn check<'a>(def: &'a GameDef, root: &'a Path, staging: &'a Path, others: &'a [&'a Path]) -> Vec<Issue> {
        check_mod(&ModCheck {
            game: def,
            store: GameStore::Steam,
            my_games: None,
            external_mods: None,
            game_root: root,
            mod_id: 7,
            mod_name: "Merchant",
            staging_dir: staging,
            target: DeployTarget::GameRoot,
            archive_md5: None,
            expected_md5: None,
            available_plugins: &[],
            other_enabled_staging: others,
        })
    }

    #[test]
    fn regulation_bin_warns_about_a_ban_and_missing_mod_engine() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        let staging = temp.path().join("mod");
        touch(&staging, "Game/modengine2/mod/merchant/regulation.bin");
        let issues = check(&def, temp.path(), &staging, &[]);
        assert!(issues.iter().any(|issue| issue.code == "online-ban" && issue.severity == Severity::Warning));
        assert!(issues.iter().any(|issue| issue.title.contains("ban")));
        assert!(issues.iter().any(|issue| issue.code == "missing-mod-engine"));
        // Shown once for every mod that needs it, so the shared wording must
        // not name this mod.
        let me2 = issues.iter().find(|issue| issue.code == "missing-mod-engine").unwrap();
        let shared = me2.shared.as_ref().expect("shared wording");
        assert_eq!(shared.title, "Mods need Mod Engine 2");
        assert!(me2.title.starts_with("Merchant"));
        assert!(!shared.detail.contains("Merchant"));
        let root = temp.path().join("install");
        touch(&root, "Game/modengine2/modengine2_launcher.exe");
        let issues = check(&def, &root, &staging, &[]);
        assert!(!issues.iter().any(|issue| issue.code == "missing-mod-engine"));
        assert!(issues.iter().any(|issue| issue.code == "online-ban"));
    }

    #[test]
    fn another_enabled_mod_can_provide_the_launcher_or_the_dll() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        let staging = temp.path().join("asset");
        let other = temp.path().join("loader");
        touch(&staging, "Game/modengine2/mod/merchant/parts/a.dcx");
        touch(&other, "Game/modengine2/modengine2_launcher.exe");
        let issues = check(&def, temp.path(), &staging, &[&other]);
        assert!(!issues.iter().any(|issue| issue.code == "missing-mod-engine"));

        let seamless = temp.path().join("seamless");
        touch(&seamless, "Game/ersc_launcher.exe");
        let missing = check(&def, temp.path(), &seamless, &[]);
        assert!(missing.iter().any(|issue| issue.code == "missing-seamless-dll"));
        touch(&other, "Game/SeamlessCoop/ersc.dll");
        let found = check(&def, temp.path(), &seamless, &[&other]);
        assert!(!found.iter().any(|issue| issue.code == "missing-seamless-dll"));
    }

    #[test]
    fn external_dll_mod_warns_until_mod_engine_is_available() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        let staging = temp.path().join("hook");
        let loader = temp.path().join("loader");
        touch(&staging, "Game/modengine2/hook.dll");
        let missing = check(&def, temp.path(), &staging, &[]);
        assert!(missing.iter().any(|issue| issue.code == "missing-mod-engine"));
        touch(&loader, "Game/modengine2/modengine2_launcher.exe");
        let found = check(&def, temp.path(), &staging, &[&loader]);
        assert!(!found.iter().any(|issue| issue.code == "missing-mod-engine"));
        assert!(found.iter().any(|issue| issue.code == "online-ban" && issue.severity == Severity::Warning));
    }

    #[test]
    fn the_game_folder_warns_when_mods_are_installed() {
        let temp = tempfile::tempdir().unwrap();
        let def = game();
        let root = temp.path();
        touch(root, "Game/eldenring.exe");
        touch(root, "Game/start_protected_game.exe");
        touch(root, "Game/regulation.bin");
        let setup = SetupCheck {
            game: &def,
            game_root: root,
            mod_dir: root,
            plugins: &[],
        };
        assert!(check_setup(&setup).is_empty());
        touch(root, "Game/modengine2/mod/merchant/regulation.bin");
        let issues = check_setup(&setup);
        assert!(issues.iter().any(|issue| issue.code == "online-ban" && issue.severity == Severity::Warning));
        touch(root, "Game/dinput8.dll");
        touch(root, "Game/modengine2/modengine2_launcher.exe");
        let issues = check_setup(&setup);
        assert!(issues.iter().any(|issue| issue.code == "two-loaders"));
    }

    #[test]
    fn an_override_names_the_mod_that_loads_first() {
        let issues = mod_file_override_issues(&[ArchiveOverride {
            winner: "Cleavers".into(),
            loser: "Merchant".into(),
            files: 1,
        }]);
        assert_eq!(issues[0].title, "Cleavers overrides 1 file from Merchant");
        assert!(issues[0].detail.contains("first"));
    }
}

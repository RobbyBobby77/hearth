use std::path::{Path, PathBuf};
use std::process::Command;

use hearth_core::{GameDef, GameFamily, GameStore, oblivion_remastered as obr};

use crate::GameError;

/// Check executable names because store launches may return a launcher PID
/// and the game may have been started outside Hearth.
#[cfg(windows)]
pub fn game_is_running(def: &GameDef) -> std::io::Result<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    let names = process_names(def);
    // SAFETY: Toolhelp returns a snapshot handle owned by this call. The
    // initialized entry is valid for both process enumeration calls.
    unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if handle == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut next = Process32FirstW(handle, &mut entry);
        let result = loop {
            if next == 0 {
                let error = std::io::Error::last_os_error();
                break if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) { Ok(false) } else { Err(error) };
            }
            let end = entry.szExeFile.iter().position(|&ch| ch == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            if names.iter().any(|expected| expected.eq_ignore_ascii_case(&name)) {
                break Ok(true);
            }
            next = Process32NextW(handle, &mut entry);
        };
        CloseHandle(handle);
        result
    }
}

/// File names a running game can show up as: its executable, its script
/// extender loader, and known alternative builds.
fn process_names(def: &GameDef) -> Vec<&str> {
    let mut names = vec![def.executable.as_str()];
    names.extend(def.script_extender.as_deref());
    match def.id.as_str() {
        "mountandblade2bannerlord" => names.push("Bannerlord.exe"),
        "reddeadredemption2" => names.push("PlayRDR2.exe"),
        "fallout3" => names.push("Fallout3ng.exe"),
        "oblivionremastered" => names.extend([obr::STEAM_SHIPPING, obr::XBOX_SHIPPING]),
        _ => {}
    }
    names.into_iter().filter_map(|name| name.rsplit(['/', '\\']).next()).filter(|name| !name.is_empty()).collect()
}

/// Proton runs the game's .exe through Wine, so `/proc` shows it in the
/// command line (often as a Windows path) and, shortened, in `comm`.
/// Processes that end or can't be read are skipped; an unreadable `/proc`
/// is an error, so callers don't swap files while the answer is unknown.
#[cfg(target_os = "linux")]
pub fn game_is_running(def: &GameDef) -> std::io::Result<bool> {
    let names = process_names(def);
    for entry in std::fs::read_dir("/proc")? {
        let Ok(entry) = entry else { continue };
        if !entry.file_name().to_str().is_some_and(|pid| pid.bytes().all(|b| b.is_ascii_digit())) {
            continue;
        }
        let cmdline = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
        let comm = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        if process_matches(&names, &cmdline, &comm) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn game_is_running(_def: &GameDef) -> std::io::Result<bool> {
    Ok(false)
}

/// True when a process's NUL-separated command line or its `comm` name
/// names one of the executables. Arguments are compared by file name, with
/// either separator, ignoring case; `comm` is cut to 15 bytes by the kernel.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn process_matches(names: &[&str], cmdline: &[u8], comm: &str) -> bool {
    let base = |arg: &str| arg.rsplit(['/', '\\']).next().unwrap_or(arg).to_owned();
    let args = cmdline
        .split(|&byte| byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| base(&String::from_utf8_lossy(arg)));
    let comm = comm.trim_end_matches('\n');
    args.chain((!comm.is_empty()).then(|| comm.to_owned()))
        .any(|seen| {
            names.iter().any(|name| {
                seen.eq_ignore_ascii_case(name)
                    || (seen.len() == 15 && name.len() > 15 && name.is_char_boundary(15) && seen.eq_ignore_ascii_case(&name[..15]))
            })
        })
}

/// True when the game executable and all required entries exist under `path`.
pub fn verify_install(def: &GameDef, path: &Path) -> bool {
    if def.executable.is_empty() {
        return false;
    }
    #[cfg(any(windows, test))]
    if def.support == hearth_core::GameSupport::Community
        && !def.store_ids.xbox.is_empty()
        && path.join("gamelaunchhelper.exe").is_file()
        && !is_shared_xbox_launcher(&game_executable(def, path))
    {
        return false;
    }
    // Daemon X Machina and Rune Factory both use Game.exe and Game/Content/Paks.
    // In a Steam library the app manifest distinguishes the two installations.
    if def.support == hearth_core::GameSupport::Community
        && def.executable.eq_ignore_ascii_case("Game.exe")
        && let Some(common) = path.parent().filter(|p| crate::steam::is_steamapps_common(p))
        && let Some(steamapps) = common.parent()
        && !def.store_ids.steam.iter().any(|id| {
            let manifest = steamapps.join(format!("appmanifest_{id}.acf"));
            matches!((crate::steam::read_install_dir(&manifest), path.file_name()),
                (Ok(Some(folder)), Some(name)) if name.eq_ignore_ascii_case(std::ffi::OsStr::new(&folder)))
        })
    {
        return false;
    }
    if matches!(def.id.as_str(), "enderalse" | "skyrimse") {
        let enderal = crate::game_path(path, "Data/Enderal - Forgotten Stories.esm").is_file();
        if enderal != (def.id.as_str() == "enderalse") {
            return false;
        }
    }
    game_executable(def, path).is_file()
        && def.required_files.iter().all(|file| {
            let required = crate::game_path(path, file);
            if def.support == hearth_core::GameSupport::Community && file.ends_with("Content/Paks") {
                required.is_dir()
            } else {
                required.exists()
            }
        })
}

/// The Game Pass launcher every Xbox PC title ships. It says nothing about
/// which game a folder holds.
#[cfg(any(windows, test))]
pub(crate) fn is_shared_xbox_launcher(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("gamelaunchhelper.exe"))
}

pub fn game_executable(def: &GameDef, install: &Path) -> PathBuf {
    #[cfg(any(windows, test))]
    if def.support == hearth_core::GameSupport::Community
        && !def.store_ids.xbox.is_empty()
        && install.join("gamelaunchhelper.exe").is_file()
        && let Some(identity) = crate::xbox::read_identity(&install.join("appxmanifest.xml"))
        && def.store_ids.xbox.iter().any(|id| id.eq_ignore_ascii_case(&identity))
    {
        return install.join("gamelaunchhelper.exe");
    }
    if def.family == GameFamily::OblivionRemastered {
        // The Xbox launcher is shared by many games. Require a game-specific
        // executable for discovery, even if we use the launcher to start it.
        for candidate in [
            def.executable.as_str(),
            obr::XBOX_SHIPPING,
            obr::STEAM_SHIPPING,
        ] {
            let executable = install.join(candidate);
            if executable.is_file() {
                return executable;
            }
        }
    }
    // The German no-gore build can ship Fallout3ng.exe instead.
    if def.id.as_str() == "fallout3" && install.join("Fallout3ng.exe").is_file() {
        return install.join("Fallout3ng.exe");
    }
    if def.id.as_str() == "witcher3" {
        // https://github.com/Nexus-Mods/Vortex/blob/master/extensions/games/game-witcher3/src/edition.ts
        let dx12 = install.join("bin/x64_dx12/witcher3.exe");
        if dx12.is_file() {
            return dx12;
        }
    }
    if def.id.as_str() == "kingdomcomedeliverance2" {
        // Store builds use different Bin folders. Game Pass ships
        // gamelaunchhelper.exe and loads mods from Documents, not the
        // install's Mods folder.
        // https://github.com/ChemGuy1611/ChemBoy1-Vortex-Games/blob/main/game-kingdomcomedeliverance2/index.js
        for rel in [
            "Bin/Win64MasterMasterSteamPGO/KingdomCome.exe",
            "Bin/Win64MasterMasterEpicPGO/KingdomCome.exe",
            "Bin/Win64MasterMasterGogPGO/KingdomCome.exe",
            "gamelaunchhelper.exe",
        ] {
            let path = install.join(rel);
            if path.is_file() {
                return path;
            }
        }
    }
    crate::game_path(install, &def.executable)
}

/// Spawn the script extender when `use_script_extender` is set and that loader
/// is in the install, otherwise the game executable. The working directory is
/// the install. Returns the process id.
pub fn launch(def: &GameDef, install: &Path, use_script_extender: bool) -> Result<u32, GameError> {
    launch_for_store(def, install, GameStore::Manual, use_script_extender)
}

/// Start the game or its store launcher and return the spawned process ID.
#[cfg(target_os = "linux")]
pub fn launch_for_store(
    def: &GameDef,
    install: &Path,
    _store: GameStore,
    _use_script_extender: bool,
) -> Result<u32, GameError> {
    let id = crate::linux_steam::steam_app_id(def, install)?;
    // Steam retains the game's configured Proton runtime and launch options.
    // NaK uses the same Steam URI handoff in src/scripts/steam_launch.sh.
    let executable = Path::new("xdg-open");
    let mut child = Command::new(executable)
        .arg(format!("steam://rungameid/{id}"))
        .spawn()
        .map_err(|err| {
            tracing::warn!(error = %err, "couldn't run xdg-open");
            GameError::Launch {
                path: executable.into(),
                message: "Firefellow asks Steam to start the game through it. Check that xdg-utils and Steam are installed, then try again.".into(),
            }
        })?;
    let pid = child.id();
    // Some desktop handlers wait for the application they open. Reap the
    // launcher without tying up Hearth's launch command for the game session.
    std::thread::spawn(move || match child.wait() {
        Ok(status) if status.success() => {}
        Ok(status) => tracing::warn!(%status, "Steam could not open the game link"),
        Err(error) => tracing::warn!(%error, "could not wait for the Steam link handler"),
    });
    Ok(pid)
}

/// Start the game or its store launcher and return the spawned process ID.
#[cfg(not(target_os = "linux"))]
pub fn launch_for_store(
    def: &GameDef,
    install: &Path,
    store: GameStore,
    use_script_extender: bool,
) -> Result<u32, GameError> {
    #[cfg(windows)]
    if let Some(target) = store_target(def, install, store) {
        let explorer = system_executable("explorer.exe");
        return spawn(&explorer, Command::new(&explorer).arg(target));
    }
    let use_script_extender = use_script_extender
        && !(store == GameStore::Xbox
            && matches!(
                def.id.as_str(),
                "fallout3" | "oblivionremastered" | "starfield" | "stardewvalley"
            ));
    let spec = launch_spec(def, install, use_script_extender)?;
    let mut command = Command::new(&spec.executable);
    command.current_dir(&spec.working_dir);
    command.args(&spec.args);
    if store == GameStore::Steam
        && matches!(def.id.as_str(), "stardewvalley" | "baldursgate3")
        && let Some(id) = def.store_ids.steam.first()
    {
        command.env("SteamAppId", id.to_string());
    }
    spawn(&spec.executable, &mut command)
}

#[cfg(any(not(target_os = "linux"), test))]
struct LaunchSpec {
    executable: PathBuf,
    working_dir: PathBuf,
    args: Vec<String>,
}

#[cfg(any(not(target_os = "linux"), test))]
fn launch_spec(
    def: &GameDef,
    install: &Path,
    use_script_extender: bool,
) -> Result<LaunchSpec, GameError> {
    if def.family == GameFamily::EldenRing
        && let Some(spec) = elden_launch(install)
    {
        return Ok(spec);
    }
    let executable = if def.id.as_str() == "reddeadredemption2" {
        let launcher = crate::game_path(install, "PlayRDR2.exe");
        if !launcher.is_file() {
            return Err(GameError::ExecutableNotFound { path: launcher });
        }
        launcher
    } else {
        launch_executable(def, install, use_script_extender)?
    };
    let working_dir = if def.family == GameFamily::OblivionRemastered {
        executable.parent().unwrap_or(install).to_path_buf()
    } else {
        install.to_path_buf()
    };
    // Coral Island's pak mods load when the game starts with this flag.
    // https://www.nexusmods.com/coralisland/mods/12
    let args = if def.id.as_str() == "coralisland" {
        vec!["-fileopenlog".into()]
    } else {
        Vec::new()
    };
    Ok(LaunchSpec {
        executable,
        working_dir,
        args,
    })
}

/// Elden Ring launch preference. Mod Engine 2 wins when it has a config or a
/// mod folder, and its working directory is `Game/modengine2`. Seamless Co-op
/// stays in `Game/` and is used only when Mod Engine 2 is not launching.
/// A modded game never starts through `start_protected_game.exe`.
#[cfg(any(not(target_os = "linux"), test))]
fn elden_launch(install: &Path) -> Option<LaunchSpec> {
    let game = install.join("Game");
    let me2_dir = game.join("modengine2");
    let launcher = me2_dir.join("modengine2_launcher.exe");
    let config = me2_dir.join("config_eldenring.toml");
    let eldenring = game.join("eldenring.exe");
    let protected = game.join("start_protected_game.exe");
    let ersc = game.join("ersc_launcher.exe");
    let legacy_ersc = game.join("launch_elden_ring_seamlesscoop.exe");
    let coop = game.join("SeamlessCoop");
    let modern_dll = coop.join("ersc.dll").is_file();
    let legacy_dll = coop.join("elden_ring_seamless_coop.dll").is_file();
    let mod_files = dir_has_file(&me2_dir.join("mod"));
    let config_exists = config.is_file();
    if launcher.is_file() && (config_exists || mod_files) && eldenring.is_file() {
        return Some(LaunchSpec {
            executable: launcher,
            working_dir: me2_dir,
            args: vec![
                "-t".into(),
                "er".into(),
                "-c".into(),
                "config_eldenring.toml".into(),
                "--game-path".into(),
                eldenring.to_string_lossy().into_owned(),
            ],
        });
    }
    let modern_launcher = ersc.is_file();
    let legacy_launcher = legacy_ersc.is_file();
    if (modern_launcher && modern_dll) || (legacy_launcher && legacy_dll) {
        return Some(LaunchSpec {
            executable: if modern_launcher && modern_dll { ersc } else { legacy_ersc },
            working_dir: game,
            args: Vec::new(),
        });
    }
    let modded = mod_files || game.join("dinput8.dll").is_file() || config_exists
        || modern_launcher || legacy_launcher || modern_dll || legacy_dll;
    if modded && eldenring.is_file() {
        return Some(LaunchSpec {
            executable: eldenring,
            working_dir: game,
            args: Vec::new(),
        });
    }
    if modded {
        return None;
    }
    if protected.is_file() {
        return Some(LaunchSpec {
            executable: protected,
            working_dir: game,
            args: Vec::new(),
        });
    }
    eldenring.is_file().then(|| LaunchSpec {
        executable: eldenring,
        working_dir: game,
        args: Vec::new(),
    })
}

#[cfg(any(not(target_os = "linux"), test))]
fn dir_has_file(dir: &Path) -> bool {
    fn walk(dir: &Path, depth: usize) -> bool {
        if depth > 8 {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_file() || walk(&entry.path(), depth + 1) {
                return true;
            }
        }
        false
    }
    walk(dir, 0)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn spawn(executable: &Path, command: &mut Command) -> Result<u32, GameError> {
    match command.spawn() {
        Ok(child) => Ok(child.id()),
        Err(err) => {
            tracing::warn!(error = %err, path = %executable.display(), "couldn't start the game");
            Err(GameError::Launch {
                path: executable.to_path_buf(),
                message: crate::error::launch_advice(&err),
            })
        }
    }
}

#[cfg(windows)]
fn system_executable(path: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join(path)
}

#[cfg(windows)]
fn store_target(def: &GameDef, install: &Path, store: GameStore) -> Option<String> {
    match (def.id.as_str(), store) {
        // Keep the normal Steam launch options and protected launchers intact.
        (_, GameStore::Steam) if def.support == hearth_core::GameSupport::Community
            && def.install_rules.rules.iter().any(|rule| matches!(
                rule.matcher, hearth_core::install_rules::RuleMatch::UnrealPak { .. }
            )) => Some(format!("steam://rungameid/{}", def.store_ids.steam.first()?)),
        // Steam and the EA app handle account linking and license checks.
        // https://developer.valvesoftware.com/wiki/Steam_browser_protocol
        ("thesims4" | "reddeadredemption2" | "monsterhunterworld", GameStore::Steam) => Some(format!(
            "steam://rungameid/{}",
            def.store_ids.steam.first()?
        )),
        (_, GameStore::Epic) if def.support == hearth_core::GameSupport::Community => {
            let id = def.store_ids.epic.first()?;
            Some(format!("com.epicgames.launcher://apps/{id}?action=launch&silent=true"))
        }
        ("fallout3", GameStore::Epic) if !fallout_3_patched(def, install) => {
            // vortex/src/renderer/src/util/EpicGamesLauncher.ts
            let id = def.store_ids.epic.first()?;
            Some(format!(
                "com.epicgames.launcher://apps/{id}?action=launch&silent=true"
            ))
        }
        ("oblivionremastered", GameStore::Xbox) if install.join(obr::XBOX_LAUNCHER).is_file() => {
            None
        }
        ("fallout3" | "oblivionremastered" | "starfield" | "stardewvalley", GameStore::Xbox) => {
            use std::os::windows::process::CommandExt;
            // The apps use the Game entry in their registered package. Query
            // Windows for the publisher suffix rather than hardcoding it.
            // vortex/src/renderer/src/util/xbox/XboxLauncher.ts
            let shell = system_executable("System32/WindowsPowerShell/v1.0/powershell.exe");
            let output = Command::new(shell)
                .creation_flags(0x08000000) // CREATE_NO_WINDOW
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "Get-StartApps | Select-Object -ExpandProperty AppID",
                ])
                .output()
                .ok()?;
            let app_ids = String::from_utf8_lossy(&output.stdout);
            let app = registered_game_app(&def.store_ids.xbox, &app_ids)?;
            Some(format!(r"shell:AppsFolder\{app}"))
        }
        _ => None,
    }
}

#[cfg(windows)]
fn registered_game_app<'a>(packages: &[String], app_ids: &'a str) -> Option<&'a str> {
    let mut matches = app_ids
        .lines()
        .map(str::trim)
        .filter(|line| {
            let Some((family, entry)) = line.split_once('!') else {
                return false;
            };
            let Some((package, publisher)) = family.rsplit_once('_') else {
                return false;
            };
            !entry.is_empty()
                && !publisher.is_empty()
                && publisher.bytes().all(|byte| byte.is_ascii_alphanumeric())
                && packages.iter().any(|id| id.eq_ignore_ascii_case(package))
        })
        .peekable();
    let first = matches.peek().copied()?;
    if let Some(game) = matches.clone().find(|line| {
        line.rsplit_once('!')
            .is_some_and(|(_, entry)| entry.eq_ignore_ascii_case("Game"))
    }) {
        return Some(game);
    }
    matches.nth(1).is_none().then_some(first)
}

#[cfg(any(not(target_os = "linux"), test))]
pub(crate) fn launch_executable(
    def: &GameDef,
    install: &Path,
    use_script_extender: bool,
) -> Result<PathBuf, GameError> {
    if !install.is_dir() {
        return Err(GameError::InstallNotFound {
            path: install.to_path_buf(),
        });
    }
    if let Some(loader_path) = script_extender_if_present(def, install, use_script_extender) {
        return Ok(loader_path);
    }
    if def.family == GameFamily::OblivionRemastered && obr::is_xbox(install) {
        let launcher = install.join(obr::XBOX_LAUNCHER);
        if verify_install(def, install) && launcher.is_file() {
            return Ok(launcher);
        }
    }
    if def.id.as_str() == "enderalse" && install.join("Enderal Launcher.exe").is_file() {
        return Ok(install.join("Enderal Launcher.exe"));
    }
    let executable = game_executable(def, install);
    if executable.is_file() {
        Ok(executable)
    } else {
        Err(GameError::ExecutableNotFound { path: executable })
    }
}

#[cfg(any(not(target_os = "linux"), test))]
fn script_extender_if_present(
    def: &GameDef,
    install: &Path,
    use_script_extender: bool,
) -> Option<PathBuf> {
    if !use_script_extender {
        return None;
    }
    // https://github.com/ianpatt/obse64#runtime-support
    if def.family == GameFamily::OblivionRemastered && obr::is_xbox(install) {
        return None;
    }
    if def.id.as_str() == "oblivion" && install.join("obse_steam_loader.dll").is_file() {
        // On Steam xOBSE loads when Oblivion.exe starts.
        // https://github.com/llde/xOBSE#installation
        return None;
    }
    if def.id.as_str() == "fallout3" && fallout_3_patched(def, install) {
        // The Anniversary Patcher creates this backup. Its patched game
        // executable loads FOSE directly.
        // https://github.com/c6-dev/FalloutAnniversaryPatcher/blob/master/code/Patcher.cpp
        return None;
    }
    let loader = def
        .script_extender
        .as_deref()
        .filter(|loader| !loader.is_empty())?;
    let loader_path = install.join(loader);
    loader_path.is_file().then_some(loader_path)
}

#[cfg(any(not(target_os = "linux"), test))]
fn fallout_3_patched(def: &GameDef, install: &Path) -> bool {
    game_executable(def, install)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| install.join(format!("{stem}_backup.exe")).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find_game;
    use hearth_core::GameId;

    fn skyrim() -> GameDef {
        find_game(&GameId::new("skyrimse")).unwrap()
    }

    #[test]
    fn identical_unreal_layouts_use_the_correct_steam_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("steamapps");
        let root = apps.join("common/Example");
        std::fs::create_dir_all(root.join("Game/Content/Paks")).unwrap();
        std::fs::write(root.join("Game.exe"), []).unwrap();
        for (id, folder) in [(1342490, "Other"), (2864560, "Example")] {
            std::fs::write(
                apps.join(format!("appmanifest_{id}.acf")),
                format!(r#""AppState" {{ "appid" "{id}" "installdir" "{folder}" }}"#),
            ).unwrap();
        }
        let rune = find_game(&GameId::new("runefactoryguardiansofazuma")).unwrap();
        let daemon = find_game(&GameId::new("daemonxmachinatitanicscion")).unwrap();
        assert!(verify_install(&rune, &root));
        assert!(!verify_install(&daemon, &root));
    }

    #[cfg(windows)]
    #[test]
    fn unreal_uses_the_store_launcher_and_checks_the_project() {
        let game = find_game(&GameId::new("halloweenthegame")).unwrap();
        let other = find_game(&GameId::new("gearsofwareday")).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::write(root.join("start_protected_game.exe"), []).unwrap();
        std::fs::create_dir_all(root.join("Ravage/Content/Paks")).unwrap();
        assert!(verify_install(&game, root));
        assert!(!verify_install(&other, root));
        assert_eq!(store_target(&game, root, GameStore::Steam).as_deref(), Some("steam://rungameid/3219630"));
        assert_eq!(store_target(&game, root, GameStore::Manual), None);
    }

    #[test]
    fn witcher_detects_dx12_only_installs() {
        let temp = tempfile::tempdir().unwrap();
        let def = find_game(&GameId::new("witcher3")).unwrap();
        let path = temp.path().join("bin/x64_dx12/witcher3.exe");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, []).unwrap();
        assert!(verify_install(&def, temp.path()));
        assert_eq!(launch_executable(&def, temp.path(), false).unwrap(), path);
    }

    #[test]
    fn coral_island_verifies_the_steam_install_and_launches_with_pak_support() {
        let def = find_game(&GameId::new("coralisland")).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let launcher = root.join("ProjectCoral.exe");
        std::fs::write(&launcher, []).unwrap();
        assert!(!verify_install(&def, root));

        let shipping = root.join("ProjectCoral/Binaries/Win64/ProjectCoral-Win64-Shipping.exe");
        std::fs::create_dir_all(shipping.parent().unwrap()).unwrap();
        std::fs::write(shipping, []).unwrap();
        assert!(verify_install(&def, root));

        let spec = launch_spec(&def, root, false).unwrap();
        assert_eq!(spec.executable, launcher);
        assert_eq!(spec.working_dir, root);
        assert_eq!(spec.args, ["-fileopenlog"]);
    }

    #[test]
    fn red_dead_uses_the_store_launcher() {
        let game = find_game(&GameId::new("reddeadredemption2")).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::write(root.join("RDR2.exe"), []).unwrap();
        assert!(launch_spec(&game, root, false).is_err());
        std::fs::write(root.join("PlayRDR2.exe"), []).unwrap();
        assert_eq!(launch_spec(&game, root, false).unwrap().executable, root.join("PlayRDR2.exe"));
        #[cfg(windows)]
        assert_eq!(store_target(&game, root, GameStore::Steam).as_deref(), Some("steam://rungameid/1174180"));
    }

    #[test]
    fn monster_hunter_wilds_uses_the_root_executable() {
        let def = find_game(&GameId::new("monsterhunterwilds")).unwrap();
        let temp = tempfile::tempdir().unwrap();
        assert!(!verify_install(&def, temp.path()));
        let path = temp.path().join("MonsterHunterWilds.exe");
        std::fs::write(&path, []).unwrap();
        assert!(verify_install(&def, temp.path()));
        assert_eq!(launch_executable(&def, temp.path(), false).unwrap(), path);
    }

    #[test]
    fn elden_ring_prefers_mod_engine_then_seamless_then_the_unprotected_game() {
        let def = find_game(&GameId::new("eldenring")).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let game = root.join("Game");
        std::fs::create_dir_all(&game).unwrap();
        let eldenring = game.join("eldenring.exe");
        let protected = game.join("start_protected_game.exe");
        std::fs::write(&eldenring, []).unwrap();
        std::fs::write(&protected, []).unwrap();
        assert!(verify_install(&def, root));
        let vanilla = launch_spec(&def, root, false).unwrap();
        assert_eq!(vanilla.executable, protected);
        assert_eq!(vanilla.working_dir, game);
        assert!(vanilla.args.is_empty());

        let me2 = game.join("modengine2");
        std::fs::create_dir_all(&me2).unwrap();
        let launcher = me2.join("modengine2_launcher.exe");
        std::fs::write(&launcher, []).unwrap();
        let engine_only = launch_spec(&def, root, false).unwrap();
        assert_eq!(engine_only.executable, protected, "an empty Mod Engine 2 install is still vanilla");

        std::fs::write(me2.join("config_eldenring.toml"), "loose_params = false\n").unwrap();
        let with_config = launch_spec(&def, root, false).unwrap();
        assert_eq!(with_config.executable, launcher);
        assert_eq!(with_config.working_dir, me2);
        assert_eq!(
            with_config.args,
            vec![
                "-t".to_string(),
                "er".to_string(),
                "-c".to_string(),
                "config_eldenring.toml".to_string(),
                "--game-path".to_string(),
                eldenring.to_string_lossy().into_owned(),
            ]
        );

        let mod_dir = me2.join("mod").join("merchant");
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::write(mod_dir.join("regulation.bin"), []).unwrap();
        std::fs::remove_file(me2.join("config_eldenring.toml")).unwrap();
        let with_mod = launch_spec(&def, root, false).unwrap();
        assert_eq!(with_mod.executable, launcher);

        let ersc = game.join("ersc_launcher.exe");
        std::fs::create_dir_all(game.join("SeamlessCoop")).unwrap();
        std::fs::write(&ersc, []).unwrap();
        std::fs::write(game.join("SeamlessCoop").join("ersc.dll"), []).unwrap();
        let both = launch_spec(&def, root, false).unwrap();
        assert_eq!(both.executable, launcher, "Mod Engine 2 stays the launch target");
        assert!(ersc.is_file(), "Seamless Co-op stays in the Game folder");

        std::fs::remove_file(&launcher).unwrap();
        let seamless = launch_spec(&def, root, false).unwrap();
        assert_eq!(seamless.executable, ersc);
        assert_eq!(seamless.working_dir, game);
        assert!(seamless.args.is_empty());

        std::fs::remove_file(&ersc).unwrap();
        let offline = launch_spec(&def, root, false).unwrap();
        assert_eq!(offline.executable, eldenring, "a modded game does not start the protected launcher");

        std::fs::remove_dir_all(me2.join("mod")).unwrap();
        std::fs::write(game.join("dinput8.dll"), []).unwrap();
        let loader = launch_spec(&def, root, false).unwrap();
        assert_eq!(loader.executable, eldenring);
    }

    #[test]
    fn elden_ring_launches_legacy_seamless_and_avoids_protected_launch_for_partial_installs() {
        let def = find_game(&GameId::new("eldenring")).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().join("Game");
        let coop = game.join("SeamlessCoop");
        std::fs::create_dir_all(&coop).unwrap();
        let base = game.join("eldenring.exe");
        let legacy = game.join("launch_elden_ring_seamlesscoop.exe");
        std::fs::write(&base, []).unwrap();
        std::fs::write(game.join("start_protected_game.exe"), []).unwrap();
        std::fs::write(&legacy, []).unwrap();
        let dll = coop.join("elden_ring_seamless_coop.dll");
        std::fs::write(&dll, []).unwrap();
        assert_eq!(launch_spec(&def, temp.path(), false).unwrap().executable, legacy);

        std::fs::remove_file(dll).unwrap();
        assert_eq!(launch_spec(&def, temp.path(), false).unwrap().executable, base);
    }

    #[test]
    fn kingdom_come_accepts_each_store_executable() {
        let def = find_game(&GameId::new("kingdomcomedeliverance2")).unwrap();
        for rel in [
            "Bin/Win64MasterMasterSteamPGO/KingdomCome.exe",
            "Bin/Win64MasterMasterEpicPGO/KingdomCome.exe",
            "Bin/Win64MasterMasterGogPGO/KingdomCome.exe",
            "gamelaunchhelper.exe",
        ] {
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, []).unwrap();
            assert!(verify_install(&def, temp.path()), "{rel}");
            assert_eq!(launch_executable(&def, temp.path(), false).unwrap(), path);
        }
    }

    #[test]
    fn remaster_selects_steam_shipping_root_launcher_and_obse64() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let def = find_game(&GameId::new("oblivionremastered")).unwrap();
        let shipping = root.join(obr::STEAM_SHIPPING);
        std::fs::create_dir_all(shipping.parent().unwrap()).unwrap();
        std::fs::write(&shipping, []).unwrap();
        assert!(verify_install(&def, root));
        assert_eq!(launch_executable(&def, root, false).unwrap(), shipping);

        let launcher = root.join(&def.executable);
        let loader = root.join(obr::OBSE_LOADER);
        std::fs::write(&launcher, []).unwrap();
        std::fs::write(&loader, []).unwrap();
        assert_eq!(launch_executable(&def, root, false).unwrap(), launcher);
        assert_eq!(launch_executable(&def, root, true).unwrap(), loader);
    }

    #[test]
    fn remaster_uses_xbox_launcher_only_in_a_verified_install() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let def = find_game(&GameId::new("oblivionremastered")).unwrap();
        let launcher = root.join(obr::XBOX_LAUNCHER);
        std::fs::write(&launcher, []).unwrap();
        assert!(!verify_install(&def, root));

        let shipping = root.join(obr::XBOX_SHIPPING);
        std::fs::create_dir_all(shipping.parent().unwrap()).unwrap();
        std::fs::write(&shipping, []).unwrap();
        let loader = root.join(obr::OBSE_LOADER);
        std::fs::create_dir_all(loader.parent().unwrap()).unwrap();
        std::fs::write(&loader, []).unwrap();
        assert!(verify_install(&def, root));
        assert_eq!(launch_executable(&def, root, true).unwrap(), launcher);

        std::fs::remove_file(&launcher).unwrap();
        assert_eq!(launch_executable(&def, root, true).unwrap(), shipping);
    }

    #[test]
    fn does_not_confuse_enderal_and_skyrim_se_installs() {
        let temp = tempfile::tempdir().unwrap();
        let def = find_game(&GameId::new("enderalse")).unwrap();
        std::fs::write(temp.path().join("SkyrimSE.exe"), []).unwrap();
        assert!(!verify_install(&def, temp.path()));
        std::fs::create_dir(temp.path().join("Data")).unwrap();
        std::fs::write(temp.path().join("Data/Enderal - Forgotten Stories.esm"), []).unwrap();
        std::fs::write(temp.path().join("Enderal Launcher.exe"), []).unwrap();
        assert!(verify_install(&def, temp.path()));
        assert!(!verify_install(&skyrim(), temp.path()));
        assert!(
            launch_executable(&def, temp.path(), false)
                .unwrap()
                .ends_with("Enderal Launcher.exe")
        );
    }

    #[cfg(windows)]
    #[test]
    fn finds_the_registered_xbox_game_entry() {
        let ids = vec!["BethesdaSoftworks.ProjectGold".into()];
        let listing = "BethesdaSoftworks.ProjectGold_3275kfvn8vcwc!Tools\r\nOther!Game\r\nBethesdaSoftworks.ProjectGold_3275kfvn8vcwc!Game\r\n";
        assert_eq!(
            registered_game_app(&ids, listing),
            Some("BethesdaSoftworks.ProjectGold_3275kfvn8vcwc!Game")
        );
    }

    #[test]
    fn fallout_3_launches_nogore_and_uses_the_patched_executable_when_available() {
        let tmp = tempfile::tempdir().unwrap();
        let def = find_game(&GameId::new("fallout3")).unwrap();
        std::fs::write(tmp.path().join("Fallout3ng.exe"), []).unwrap();
        std::fs::write(tmp.path().join("fose_loader.exe"), []).unwrap();
        assert!(verify_install(&def, tmp.path()));
        assert!(
            launch_executable(&def, tmp.path(), true)
                .unwrap()
                .ends_with("fose_loader.exe")
        );
        std::fs::write(tmp.path().join("Fallout3ng_backup.exe"), []).unwrap();
        assert!(
            launch_executable(&def, tmp.path(), true)
                .unwrap()
                .ends_with("Fallout3ng.exe")
        );
    }

    #[test]
    fn verify_and_launch_target() {
        let tmp = tempfile::tempdir().unwrap();
        let def = skyrim();
        assert!(!verify_install(&def, tmp.path()));
        std::fs::write(tmp.path().join("SkyrimSE.exe"), b"not a pe").unwrap();
        assert!(verify_install(&def, tmp.path()));

        let plain = launch_executable(&def, tmp.path(), true).unwrap();
        assert_eq!(plain.file_name().unwrap(), "SkyrimSE.exe");

        std::fs::write(tmp.path().join("skse64_loader.exe"), b"not a pe").unwrap();
        let loader = launch_executable(&def, tmp.path(), true).unwrap();
        assert_eq!(loader.file_name().unwrap(), "skse64_loader.exe");
        let forced = launch_executable(&def, tmp.path(), false).unwrap();
        assert_eq!(forced.file_name().unwrap(), "SkyrimSE.exe");
    }

    #[test]
    fn missing_install_and_executable() {
        let def = skyrim();
        let missing = Path::new("C:/no/such/hearth-games-install");
        assert!(matches!(
            launch_executable(&def, missing, false),
            Err(GameError::InstallNotFound { .. })
        ));
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            launch_executable(&def, tmp.path(), true),
            Err(GameError::ExecutableNotFound { .. })
        ));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn launch_reports_a_spawn_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let def = skyrim();
        std::fs::write(tmp.path().join("SkyrimSE.exe"), b"not a pe").unwrap();
        let err = launch(&def, tmp.path(), false).unwrap_err();
        assert!(matches!(err, GameError::Launch { .. }));
        let text = err.to_string();
        assert!(text.starts_with("Couldn't start SkyrimSE.exe. Windows says"), "{text}");
        assert!(text.contains("Verify the game's files"), "{text}");
        let folder = tmp.path().to_string_lossy();
        assert!(!text.contains(folder.as_ref()) && !text.contains("%1") && !text.contains("os error"), "{text}");
        let back: GameError = serde_json::from_str(&serde_json::to_string(&err).unwrap()).unwrap();
        assert_eq!(err, back);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn launch_requires_a_steam_install() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("SkyrimSE.exe"), b"MZ").unwrap();
        assert_eq!(launch(&skyrim(), tmp.path(), false), Err(GameError::NotSteamInstall));
    }

    #[test]
    fn proton_game_processes_are_recognised() {
        let def = skyrim();
        let names = process_names(&def);
        assert!(names.iter().any(|name| name.eq_ignore_ascii_case("SkyrimSE.exe")));

        // Wine shows the game as a Windows path in argv[0].
        let wine = b"Z:\\home\\casey\\.steam\\steam\\steamapps\\common\\Skyrim Special Edition\\SkyrimSE.exe\0";
        assert!(process_matches(&names, wine, "SkyrimSE.exe\n"));
        // Steam's launch wrapper names it as a later argument.
        let wrapper = b"/home/casey/.steam/steam/ubuntu12_32/reaper\0SteamLaunch\0--\0/proton\0waitforexitandrun\0/games/Skyrim Special Edition/skyrimse.EXE\0";
        assert!(process_matches(&names, wrapper, "reaper"));
        // A kernel-shortened comm still counts for a long executable name.
        assert!(process_matches(&["OblivionRemastered-Win64-Shipping.exe"], b"", "OblivionRemaste\n"));

        // Other processes, and names that only contain the executable's name, don't.
        assert!(!process_matches(&names, b"/usr/bin/hearth-app\0", "hearth-app"));
        assert!(!process_matches(&names, b"/usr/bin/cat\0/tmp/NotSkyrimSE.exe.txt\0", "cat"));
        assert!(!process_matches(&names, b"", ""));
    }
}

# Linux port design

The Linux port targets the Steam versions of Skyrim Special Edition,
Fallout 4, Cyberpunk 2077, Baldur's Gate 3, Monster Hunter Wilds, Elden Ring,
and Hogwarts Legacy under Proton. Use an x86-64
AppImage on desktop Linux or Steam Deck in Desktop Mode. Keep Windows
discovery, launch, paths, and release tooling on their existing code paths.

## Prior art

- [Amethyst Steam discovery](https://github.com/ChrisDKN/Amethyst-Mod-Manager/blob/6c5d068b904dc0a33f691ab7c847653caff362ea/src/Utils/launchers/steam.py)
  enumerates native, XDG, Flatpak, Snap, and symlink roots, reads VDF libraries
  (including removable drives on Deck), and prefers the game's library when
  resolving compatdata. Its [Bethesda game class](https://github.com/ChrisDKN/Amethyst-Mod-Manager/blob/6c5d068b904dc0a33f691ab7c847653caff362ea/src/Games/Bethesda/bethesda_base.py)
  uses prefix-local settings and can temporarily swap the Steam launcher for
  the extender, with a backup and restore. Hearth will leave the launcher
  intact and explain user-controlled Steam launch options for extenders.
- [Amethyst standard deployment](https://github.com/ChrisDKN/Amethyst-Mod-Manager/blob/6c5d068b904dc0a33f691ab7c847653caff362ea/src/Utils/deployment/standard.py)
  indexes folded paths, preserves existing destination names, and projects
  files into shared physical directories. [Limo's case matching deployer](https://github.com/limo-app/limo/blob/ffdb4f9b9e97208fb481023c0b3b7bcd6663f9f6/src/core/casematchingdeployer.cpp)
  matches each directory level and reconciles spellings across mods by
  renaming their staged files. Hearth already caches destination directory
  listings and can reuse that resolver while keeping staged files intact.
- [NaK's Steam handoff](https://github.com/SulfurNitride/NaK/blob/7ab7f02848a9790e85f7e1bb4685afc791cefa9d/src/scripts/steam_launch.sh)
  opens the Steam game URI for a Proton MO2 setup. [SteamTinkerLaunch's MO2
  notes](https://github.com/sonic2kk/steamtinkerlaunch/wiki/Mod-Organizer-2/7cd0ec36568c39d4e45d4cdd83b024e28967f2f0)
  describe Steam-side launch configuration for a Windows mod manager. Hearth
  uses physical deployment, so the game can see files when launched from Steam.
- [Amethyst NXM registration](https://github.com/ChrisDKN/Amethyst-Mod-Manager/blob/6c5d068b904dc0a33f691ab7c847653caff362ea/src/Nexus/nxm_handler.py)
  uses a user desktop entry and registers the MIME scheme through XDG. Hearth
  can use that convention and its existing single-instance argv forwarding.
  Use the outer AppImage path for the desktop entry because the mounted path
  changes between runs.

These references were studied for behavior. No source was copied.

## Portability audit

| Area | Windows assumption and Linux plan |
| --- | --- |
| Discovery | `hearth-games` scans Steam registry, GOG, Epic, Xbox, and Bethesda registry. Keep the Windows modules on Windows (and fixture scanners in tests). Discover Linux Steam roots and reuse the VDF and ACF parsers. Gate the Linux catalog to the seven games listed above. |
| Game data | Store layouts are relative Windows folder names. The app resolves Local AppData for plugins and BG3, Documents for Bethesda health and INIs, and external folders for deploy and staging. Resolve these through one install-aware Proton path module. Preserve the missing-prefix message, and leave Proton to initialize its directories. |
| Plugin libraries | libloadorder and libloot have their own path assumptions, including `Data`, game executable names, and INI discovery. Supply explicit local paths and exercise the bundled libraries against fake Proton trees. Preserve the formats expected by the Windows game under Proton, including Windows-1252 and existing line endings. |
| Paths | `winutil` suppresses offline drive dialogs and handles drive letters and `\\?\` canonical paths. Linux uses normal canonical paths, symlinks for Steam roots, and case-sensitive install identity. Reuse folded game-relative paths for game asset lookup. Keep drive-qualified and traversal paths rejected in archives on both platforms. |
| Deploy | The transaction already indexes destination names by folded component and records physical paths, including overwritten vanilla files. It uses Windows file indexes and reparse checks on Windows and device/inode and symlink checks on Unix. Extract and test the resolver, including new shared directories, ambiguity, incremental redeploy and purge. Cross-filesystem copies already exist. Linux can default staging to Hearth's writable data dir rather than the filesystem root. |
| Launch and health | Windows spawns an executable or opens a store URI. Linux asks Steam to launch the app through its configured Proton runtime. Steam launch options control script extenders, Mod Engine 2 and Seamless Co-op. Keep `.exe` names for install verification and extender health, and don't use a spawned Steam client PID as the game PID. Win32 version probing remains Windows-only and needs separate validation for PE file versions under Proton. |
| System integration | Replace the registry NXM handler and Windows Credential Manager with desktop registration and Secret Service on Linux. Test registration with isolated XDG directories. Verify the opener, clipboard, updater, and WebKitGTK child views there. Use the system browser and registered NXM handler when the embedded flow cannot run safely. |
| Build and tests | Gate `windows-registry`, `windows-sys`, and `winreg` to Windows. Check Linux WebKitGTK, GTK and AppIndicator development dependencies and run clippy on all targets. Windows PowerShell suites use WebView2 CDP, so run the core UI flow with a Linux-native test driver, isolated XDG data, and fake Steam/Proton. |
| Packaging | Add a Linux Tauri config for the AppImage target and signed updater artifacts. Document the Linux entry in the update manifest and build on a supported Ubuntu baseline. Keep `tools/release.ps1` as the Windows release path. |

The first WSL baseline attempt on Ubuntu 26.04 stopped before compilation
because Cargo was missing. WSL also lacked the C toolchain and WebKitGTK
development packages. The installed toolchain and package set will be used
to build a copy of the baseline on the WSL filesystem. After setup the
baseline reached Rust compilation and hit E0282 in `hearth-games` because
the Windows-only discovery branch was the only source of the vector's type.

## Verification order

1. Build and lint the unmodified workspace. Address Linux-only build and
   test failures before relying on feature tests.
2. Exercise discovery, prefix resolution, and case-matched deploy/purge
   against temporary trees before connecting them to app commands.
3. Run a WebKitGTK desktop session with a fake Steam library, fake Proton
   prefix and case-mixed archives over
   [Tauri WebDriver](https://v2.tauri.app/develop/tests/webdriver/) or isolated
   test-only IPC. Cover install, conflict priority, disable, enable, and purge.
4. Add Linux workspace clippy and tests to CI, verify Windows regression
   suites in their interactive session, and document real-game checks and
   [AppImage](https://v2.tauri.app/distribute/appimage/)
   [updater](https://v2.tauri.app/plugin/updater/) packaging.

# Test Firefellow on Linux and Steam Deck

## Install and detect Steam games

1. Use the unsigned x86-64 test AppImage. On the Windows build machine, find
   it in `%LOCALAPPDATA%\hearth-build\linux-test\`. Once **Linux test AppImage**
   is on the repository’s default branch, run it from **Actions** and download
   the `hearth-linux-test-x86_64` artifact from the completed run. Extract
   the artifact ZIP and copy the AppImage to your Linux machine. Run
   `chmod +x Firefellow*.AppImage` (or `Hearth*.AppImage` on older builds) and
   open it. On Steam Deck, switch to Desktop Mode first. Test builds do not
   self-update. A signed release AppImage with updates will come later. If your
   machine lacks FUSE support, use
   `APPIMAGE_EXTRACT_AND_RUN=1 ./Firefellow*.AppImage`.
2. Install the Steam versions of Skyrim Special Edition, Fallout 4,
   Cyberpunk 2077, Baldur's Gate 3, Monster Hunter Wilds, Elden Ring, and
   Hogwarts Legacy. If Steam offers a native build, select
   Proton under the game's Compatibility settings for this test.
3. Use **Rescan** in Hearth. Try Steam's default library and a secondary
   library. On Deck, include a microSD library if available. If using Flatpak
   or Snap Steam, check that Steam and Hearth can both access the game library.
4. Add a game that has never run. Hearth should say “Start the game once
   through Steam so Proton can set it up.” Launch the game through Steam, let
   it reach the title screen, quit, and add it again.
5. Check that Hearth lists the seven supported games. Use **Play through Steam**
   with each one and verify that Steam uses the configured compatibility tool.

## Install, deploy, and purge

Run the following with test mods and record which Steam package, library
filesystem, distro, desktop environment, and Proton version you used.

| Game | What to verify |
| --- | --- |
| Skyrim Special Edition | Install an ESP and a loose texture or mesh. Check **Load order**, enable the ESP, and confirm that `AppData/Local/Skyrim Special Edition/Plugins.txt` in this game's Proton prefix changes. Test a FOMOD and an INI-related health warning if available. |
| Fallout 4 | Install a BA2 with a plugin and an obvious loose-file mod. Check activation and LOOT sorting, and confirm that the game reads the intended overrides. Check `AppData/Local/Fallout4` and `Documents/My Games/Fallout4` in its prefix. |
| Cyberpunk 2077 | Install a legacy archive and a mod that uses a framework such as CET. Verify physical placement under the existing game directories, check archive load order, then launch and check the result. Verify any DLL overrides required by the framework separately. |
| Baldur's Gate 3 | Install a PAK and check the mod in game. Verify the PAK under `AppData/Local/Larian Studios/Baldur's Gate 3/Mods` and the Public profile's `modsettings.lsx` under `PlayerProfiles`. Check that a pre-existing load-order entry survives. |
| Monster Hunter Wilds | Deploy a loose-file mod into `natives` and verify REFramework detection. Confirm that deployment reuses an existing differently cased directory. |
| Elden Ring | Deploy a Mod Engine 2 asset mod and check the generated TOML under `Game/modengine2`. Configure Steam to use the intended mod launcher under Proton before playing with mods. Verify modded play offline or through Seamless Co-op's separate matchmaking. |
| Hogwarts Legacy | Deploy an asset pak under `Phoenix/Content/Paks/~mods`. For UE4SS mods, verify loader detection and preservation of entries in the existing `mods.txt`. |

For a loose-file test, use two archives with paths differing by case, such as
`Data/Textures/Sky/Cloud.dds` and `data/textures/sky/CLOUD.DDS`. Deploy and
check that one physical destination exists using the original file name,
and that the higher-priority mod wins. Disable the winner and check that the
lower-priority bytes return. Enable it and check again. Purge and verify
that the original file returns, external edits remain, and Hearth removes the
empty directories it created.

Repeat with Hearth's data on a different filesystem from Steam, such as a
game on a Steam Deck's SD card. Deployment should succeed using copies, with
a short "Saving copies to disk" step before the files appear. Check disk
space before taking a large loadout through this test.

## Script extenders, Nexus links, and desktop services

1. Stage the matching versions of SKSE for Skyrim SE and F4SE for Fallout 4.
   Hearth displays **Play through Steam**. To test the extender, configure
   a Steam-side wrapper such as SteamTinkerLaunch with the relevant loader
   executable and the game's Proton runtime. Check the extender log or
   in-game version command. Hearth leaves Steam launch options and the
   original Steam launcher intact.
2. With Secret Service running and unlocked, connect to your Nexus account
   in Hearth and restart. Confirm Hearth can still access the credential.
   Use a disposable test account if you are verifying logout or credential
   replacement.
3. In Hearth Settings, register Nexus links. Run
   `xdg-mime query default x-scheme-handler/nxm` and expect
   `app.hearth.modmanager-nxm.desktop`. With Hearth open, click **Mod Manager
   Download** on a Nexus Mods file page in your system browser, signed in to
   the same account as Hearth. The mod should download and install by
   itself. If Hearth says "Downloading without installing" instead, report
   it. Repeat with Hearth closed to verify cold start. If you move the
   AppImage, register Nexus links again.
4. In Hearth's **Browse** view, try the same button. If the page or link
   fails in WebKitGTK, use **Open in browser** and the registered link
   handler. Check the same flow on KDE Desktop Mode and GNOME if available.
5. Open the game and staging folders from Hearth. Once signed releases
   are available, use a signed release AppImage to verify the update to
   the next signed version.

## Window and theme

1. On a tiling window manager such as Hyprland, Sway, i3 or niri, Hearth's top
   bar should have no minimize, maximize or close buttons, and dragging it
   shouldn't float or move the window. Close Hearth with your usual keybind.
2. On KDE, Hearth should use KWin's title bar. On GNOME and other floating
   desktops, it keeps its own buttons. Try each choice under **Settings →
   Appearance → Title bar** and check that the window follows straight away.
3. With **Match my desktop** on (the default on Linux), switch the desktop
   between light and dark, and on KDE or GNOME 47+ change the accent colour.
   Hearth should follow without a restart. Check that accent-coloured text
   and buttons stay readable.
4. On the first-run screen, **Skip for now** should open the full app.
   **Mods** should then offer **Choose a game** instead of an empty list.

## Automated tests

Use Rust stable, CMake, GTK/WebKitGTK 4.1 development libraries, D-Bus
development libraries, and the other system dependencies listed in
`.github/workflows/ci.yml`.

```sh
HEARTH_SKIP_INSTALL_DISCOVERY=1 cargo clippy --workspace --all-targets -- -D warnings
HEARTH_SKIP_INSTALL_DISCOVERY=1 cargo test --workspace
```

For the Linux desktop suite, install Node 22, Python 3, Xvfb, xauth,
`dbus-run-session`, and `WebKitWebDriver` for WebKitGTK 4.1
(`webkit2gtk-driver` on Ubuntu 24.04 or `webkitgtk-webdriver` on Ubuntu
26.04). Port 5199 should be free for the test Vite server.

```sh
cargo install tauri-driver --version 2.1.0 --locked
npm ci --prefix app
cargo build --bin hearth-app
xvfb-run -a node tests/e2e/e2e-linux.mjs
```

Pass the absolute path to the debug binary as an argument if you use a
custom Cargo target directory. The suite creates its own Steam and Proton
trees, app data, credential fixture, and loopback page.

## Deployment and release limits

The test workflow uses a private copy of Ubuntu's GTK 3 library. Before
packaging, `tools/appimage_privacy.py` replaces Inkscape export paths in
embedded SVGs with equal-length whitespace. It leaves the system library
untouched. The workflow extracts the finished AppImage and checks regular
files for home paths before upload. The scanner recognizes Proton's virtual
login and standard GitHub runner build directories.

- Linux supports Steam installs of the seven listed games with their standard
  Proton prefixes. Custom prefix overrides, other stores and launchers, and
  Steam Deck Gaming Mode are outside this port.
- Hearth uses the plugin list name required by libloadorder and LOOT. It can
  adopt a single differently cased `plugins.txt` by renaming it to
  `Plugins.txt` inside the prefix. It reports an error if it finds multiple
  lists that differ only by case.
- SKSE, F4SE, Mod Engine 2, and Seamless Co-op require a user-configured
  Steam launch path. Windows PE
  version checks, real game sessions, and Steam Deck behavior need manual
  verification. AppImage self-updates require signed release artifacts.

An owner-approved Linux release can build on an x86-64 Ubuntu desktop
baseline with WebKitGTK 4.1, Node 22, and the CI system dependencies. In
`app/`, use the Tauri CLI with `build --bundles appimage` and the existing
updater signing key supplied through the release environment. Verify the
AppImage and detached signature, then add the Linux artifact URL and
signature under `linux-x86_64` in the release's `latest.json`. Test the
update from a previous AppImage before publishing. The Windows
`tools/release.ps1` remains the Windows release workflow.

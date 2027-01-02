<p align="center"><img src="docs/assets/firefellow-guy.png" alt="Firefellow" width="84"><br><img src="docs/assets/firefellow-plaque.png" alt="Firefellow" width="220"></p>
<h1 align="center">Firefellow</h1>
<p align="center">A friendly Windows mod manager that works with Nexus Mods and Vortex collections.</p>
<p align="center"><a href="https://github.com/RobbyBobby77/hearth/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/RobbyBobby77/hearth/actions/workflows/ci.yml/badge.svg"></a></p>
<p align="center"><a href="#install">Install</a> · <a href="#supported-games">Supported games</a> · <a href="#developing">Developing</a> · <a href="#contributing">Contributing</a></p>

![Firefellow’s Mods view showing a sample Skyrim setup with enabled mods and file conflicts](docs/assets/mods.png)

## What Firefellow does

- **Install collections with one click.** Review the list, pick optional mods, and start the install. Premium downloads run automatically. Free users get a guide to each download page. Each installed collection shows its game, revision and mod count.
- **See what changed after an update.** Use **Update** or **Update all** in Mods, then **View results** to see which versions installed and which mods need another try. **Update history** keeps the last ten runs across games.
- **Browse Nexus Mods inside Firefellow.** Use Mod Manager Download from the built-in browser. You can also drop ZIP, 7z, RAR, and supported mod files into the app.
- **Deploy with hardlinks.** Deploy quickly without duplicating mod files on the same drive. Firefellow tracks what it puts in the game folder, backs up originals, and restores them when you purge.
- **Catch problems before playing.** Health checks identify missing masters, script extenders, frameworks, and corrupted downloads, with a fix when Firefellow can offer one.
- **Manage your load order.** Sort Bethesda plugins with LOOT, see Starfield’s small and medium masters, arrange Baldur’s Gate 3 PAKs in its Public profile, order Kingdom Come: Deliverance II mods (the last one wins), order Elden Ring mods (the first one wins), and order Hogwarts Legacy paks (the last pak wins).
- **Mod Cyberpunk 2077.** Firefellow places common archive, CET, redscript, RED4ext, ArchiveXL, TweakXL, and ASI files where the game expects them.
- **Mod Kingdom Come: Deliverance II.** Firefellow installs `Mods/<id>` folders, writes `mod_order.txt`, and warns when two mods change the same file inside a `.pak`.
- **Mod Monster Hunter Wilds.** Firefellow installs REFramework, loose `natives/` files, scripts, and `.pak` mods where the game loads them.
- **Mod Elden Ring.** Firefellow installs Mod Engine 2 mods under `Game/modengine2/mod`, writes `config_eldenring.toml` (the first mod wins), keeps Seamless Co-op in the Game folder, and warns that official online play with modified files can ban the account.
- **Mod Hogwarts Legacy.** Firefellow installs asset paks under `Phoenix/Content/Paks/~mods`, blueprint logic mods under `LogicMods`, and UE4SS lua under `Phoenix/Binaries/Win64/Mods`. The last pak wins.
- **Ask Firefellow for help.** Ask about your mods in plain words. Connect Claude, OpenAI, OpenCode, Google Gemini, OpenRouter or another service with your own API key, or use Ollama or LM Studio on your PC. Ask Firefellow looks at your setup before it answers, and you approve every change it suggests. It’s off until you connect a service.
- **Set up games Firefellow doesn’t support.** Ask Firefellow looks at the game’s folder and at a mod you downloaded, and suggests where mods go. Once you approve the setup, mods for that game install like any others. These games are marked **Experimental**.
- **Keep separate profiles.** Each profile has its own mods and load order. In the Bethesda games, a profile can also keep its own game settings (INI files) and its own save folder.
- **See your saves.** The Saves tab lists a game’s saves, points out plugins a save needs that aren’t active, turns them on, and backs saves up. It covers the Skyrim, Fallout, Oblivion, Enderal, and Starfield games.
- **Choose a theme.** Pick from 24 themes based on [Omarchy](https://github.com/basecamp/omarchy)'s, including Tokyo Night, Catppuccin, Gruvbox, Nord and Rosé Pine, or follow Windows light and dark mode. Firefellow opens with a short animated intro in your theme’s colors, which you can skip or turn off.

## Supported games

| | |
| --- | --- |
| Baldur’s Gate 3 | Cyberpunk 2077 |
| Elden Ring | Enderal Special Edition |
| Fallout 3 and Game of the Year Edition | Fallout 4 |
| Fallout 4 VR | Fallout: New Vegas |
| Hogwarts Legacy | Kingdom Come: Deliverance II |
| Monster Hunter Wilds | Oblivion (classic) |
| Oblivion Remastered | Skyrim Classic / Legendary Edition |
| Skyrim Special Edition | Skyrim VR |
| Stardew Valley | Starfield |
| The Sims 4 | The Witcher 3: Wild Hunt |

Firefellow also has basic support for Breaking Wheel, Carrier Command 2, Coral
Island, Elex, Enderal, Farthest Frontier, Godsworn, Grim Dawn, Kerbal Space
Program, Luma Island, My Time at Sandrock, Potion Permit, State of Decay, Team
Fortress 2, The Witcher, and The Witcher 2. It installs and deploys their
mods, without the game-specific extras above.

For a game that isn’t listed, Ask Firefellow can work out a setup with you.

### Windows game support in testing

- **Monster Hunter: World** installs `nativePC` mods, complete Stracker’s Loader
  packages and named ReShade presets. Install ReShade itself separately.
- **Red Dead Redemption 2** supports Story Mode mods. Firefellow warns before
  launch. Remove mods and loaders before going online.
- **Mount & Blade II: Bannerlord** previews single-player module order before
  launch. Your Firefellow mods start together with what's turned on in the game's
  own launcher, such as War Sails and Steam Workshop mods.
- **[150 Community games](docs/community-games.md)** include Lethal Company,
  Hollow Knight, Resident Evil 4 (2023) and 87 Unreal Engine games such as
  Clair Obscur: Expedition 33. Check the supported file types for each game
  and install any required loader separately.

The first three games are labelled **Beta**. Try one mod before installing
a collection. See [game setup and limitations](docs/game-support.md).

## Screenshots

These views use sample data.

| First-run setup | Collections |
| --- | --- |
| [![First-run welcome screen](docs/assets/welcome.png)](docs/assets/welcome.png) | [![Collection browser](docs/assets/collections.png)](docs/assets/collections.png) |
| [Load order](docs/assets/plugins.png) · [Downloads](docs/assets/downloads.png) | [Themes and settings](docs/assets/settings.png) · [Built-in browser preview](docs/assets/browse.png) |

## Install

Download the Windows installer (`*_x64-setup.exe`, currently `Hearth_0.2.30_x64-setup.exe`)
from the [latest release](https://github.com/RobbyBobby77/hearth/releases/latest)
and run it. Every published release update is signed, and the app refuses any
that isn't. Existing Hearth installs stay on Hearth until the first signed
Firefellow release is published and the upgrade path is verified. On first
launch, select a detected game or choose its install folder. Connect a Nexus
Mods account when you’re ready to download mods.

## Use at your own risk

- **Bans.** Mods can get you banned from online games. Check a game's rules
  before you play online with mods installed. Firefellow warns you about some
  games, but it can't check every game's rules. Firefellow's developers aren't
  responsible for any ban, whether it comes from a game, a platform such as
  Steam, or Nexus Mods.
- **No warranty.** Firefellow comes with no warranty. As far as the law allows, its
  developers aren't responsible for any damage, such as lost saves or a broken
  game. The full terms are in sections 15 and 16 of the
  [GNU GPL v3](LICENSE.md).

## Developing

Firefellow uses Rust, Tauri 2, and Svelte 5. On Windows, install stable Rust with
the MSVC toolchain, Node.js, and Visual Studio Build Tools with C++ support.

```powershell
cd app
npm.cmd install
npx.cmd tauri dev
npx.cmd tauri build
```

- Set `CARGO_TARGET_DIR` or use a local `.cargo/config.toml` to keep Rust
  build output outside a synced folder.
- Run `cargo test --workspace` and `cargo clippy --workspace --all-targets`
  from the repository root. Run `npx.cmd svelte-check` from `app/`.
- The [end-to-end runner](tests/e2e/run.ps1) uses a fake game and Nexus API.
  Install its Node dependencies in `tests/e2e/` first and use its configured
  debug build directory.
- See [the architecture and crate contracts](ARCHITECTURE.md) and
  [the mock UI preview instructions](tools/ui-preview/README.md).

## Contributing

Bug reports, fixes and game support are welcome. Read
[CONTRIBUTING.md](CONTRIBUTING.md) first. If you work with an AI coding agent,
point it at [AGENTS.md](AGENTS.md): it lists the rules that keep players' game
folders, saves and accounts safe. Report security problems privately, as
[SECURITY.md](SECURITY.md) describes.

Firefellow is free software under the [GNU GPL v3](LICENSE.md).
Firefellow is not affiliated with or endorsed by Nexus Mods or the Vortex team.

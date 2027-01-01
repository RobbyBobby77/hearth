# Windows game support in testing

Start with a single mod, confirm it appears in the game, then disable and
redeploy it to check the original game still works. Full games have dedicated
support. Basic games install files with limited extras. Community games use
reviewed definitions. Beta games have their own rules, but still need testing
with the real game. Experimental games are ones you set up with Ask Hearth.

Readmes, web links and preview pictures that come beside a mod are left out.
Pictures inside the mod's own folders are installed with it.

## Monster Hunter: World

Choose the folder with MonsterHunterWorld.exe. Keep the nativePC folder in
the archive. If a mod has several versions, choose the folder containing the
nativePC folder for just one version.

DLL plugins in nativePC/plugins need [Stracker’s Loader](https://www.nexusmods.com/monsterhunterworld/mods/1982).
Install its current package with loader.dll, loader-config.json and dinput8.dll
together. Legacy injector layouts need separate review. Ordinary texture
replacements do not trigger the loader warning.

Install ReShade separately. Hearth accepts a single named preset containing
both Techniques and TechniqueSorting. Select it in ReShade’s overlay.
Hearth leaves ReShade.ini alone.

The Steam ID and nativePC layout were checked against the
[Vortex extension by Nexus Mods](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-monster-hunter-world)
(GPL-3.0). See also the [loader file list](https://github.com/Gargauth/mhworld-dlss/blob/main/docs/companions.md).

## Red Dead Redemption 2

Use **Story Mode only**. Hearth shows a reminder before Play. It cannot
prevent you from joining Online. Remove all deployed mods and any manually
installed plugins or loaders first.

Choose the folder containing RDR2.exe and PlayRDR2.exe. Steam discovery and
the Rockstar registry entry are checked on Windows. If discovery misses your
copy, select that folder manually.

- For [Lenny’s Mod Loader](https://www.rdr2mods.com/downloads/rdr2/tools/76-lennys-mod-loader-rdr/)
  choose the ModLoader folder. The separate manager program is excluded.
  Mods can include an lml tree or a named folder containing install.xml.
  Keep the loader's existing lml/mods.xml separate.
- [Script Hook RDR2](https://www.dev-c.com/rdr2/scripthookrdr2/) and its
  bundled dinput8.dll go beside the executable. Hearth also accepts ASI
  plugins and matching INI files. Use only one ASI loader.

## Mount & Blade II: Bannerlord

Use the Windows single-player build. Choose the folder containing Modules and
bin. Archives may contain Modules, one or more named module folders or a
single SubModule.xml with its files.

Enable the mods you want for this profile and press Play. Review the proposed
order. Hearth reads required DependedModules entries, uses profile priority
to break ties and checks for missing requirements, duplicate IDs and loops.
Install any missing libraries named in the message, then redeploy.
Removing mods from the game folder leaves your profile choices intact.
Until you deploy again, Play uses only the game's own modules and launcher
choices, including Workshop mods.
Version constraints, optional requirements, BLSE-specific rules and
multiplayer are outside this first integration.

Play starts your enabled Hearth mods together with the modules that are turned
on in Bannerlord's own launcher: the game's own parts, War Sails, Steam
Workshop mods and mods you added by hand. The preview names the ones from
outside Hearth, and the ones that stay off and why. To change them, open the
launcher, turn modules on or off, close it and press Play again. Keep Steam
running for Workshop mods. If Hearth can't read the launcher's list, only the
modules Bannerlord turns on by default load with your mods.

Hearth reads that list from `Documents\Mount and Blade II Bannerlord\Configs\LauncherData.xml`
and never changes it. See [TaleWorlds’ module guide](https://moddocs.bannerlord.com/asset-management/quickguide_create_a_mod/)
and the [single-player launch example](https://github.com/Atria-Bannerlord-Modding/BannerlordModdingDocumentation/blob/master/docs/_tutorials/basic-csharp-mod.md).

## Community games

Check the [game list and supported loaders](community-games.md) before
downloading a mod. For games with two loaders, use an archive containing
either BepInEx/plugins or Mods at its top level. If the author ships both
versions, select the folder containing just the version you need. A loose
DLL alone cannot tell Hearth which version to install.

### Check a setup before playing

Open **Setup health** and select **Troubleshoot** to check the active profile,
including deployed files. **Game readiness** shows loader files and any
versions Hearth could read. A plugin can still require a particular loader
build. Check the author's instructions. **Ask Hearth about this setup**
prepares a question. You can review it before sending and approve any
proposed fix separately.

After playing, choose **Works** or **Has problems**. Hearth saves the latest
result locally for that profile. Changing the enabled mods, priority, detected
loaders, deployment options or a known game version can make it out of date.
When a readable executable version changes, check compatibility and record a
new result after testing.

To isolate a problem, close the game, select **Safe mode** and confirm.
Hearth uses the profile's Disable all and Restore controls. Wait for deployment
to finish. Manual files, loaders and external Workshop mods may still run.
Avoid overwriting saves that need mods. After closing the game, select
**Restore** in Setup health to turn the same managed mods back on.

### Store discovery

The [Community list](community-games.md#unreal-engine) also identifies Epic,
GOG and Xbox PC editions with catalog IDs. An Xbox install using the shared
launcher needs the expected package identity and project folder. Check the
mod's edition before using it. Xbox builds can use WinGDK where Steam uses
Win64. Hearth never disables anti-cheat or signed content checks.

## Contribute a Community definition

[Lethal Company](https://steamdb.info/app/1966720/config/) is the first
example. Install [BepInEx](https://www.nexusmods.com/lethalcompany/mods/42)
first. Explicit BepInEx plugin trees can include DLL dependencies and config
files. Keep BepInEx/config beside BepInEx/plugins. MelonLoader packages can
pair Mods with UserLibs DLLs and per-mod UserData configuration. A picture
next to a loose DLL may be loaded by the plugin and still needs review.
Thunderstore's own manifest.json and icon.png are left out.

Share a proposed entry in [community.json](../crates/hearth-games/src/community.json)
through a pull request. Include the source for each game fact, a synthetic
archive test and the results of any player testing. The catalog is bundled at
build time. No game or account data belongs in a definition.

| Layout | Accepted payload | Destination relative to the game |
| --- | --- | --- |
| bepinex | Plugin DLLs | BepInEx/plugins |
| melon_loader | Mod DLLs | Mods |
| unity_plugins | DLLs in BepInEx/plugins or Mods | Keep the named plugin tree |
| re_framework | Lua, plugin DLLs, mod data and native assets | reframework/autorun, reframework/plugins, reframework/data, natives/stm or natives/x64 |
| unreal_pak | PAK files and optional IoStore sets | Content/Paks/~mods |
| ue4ss | A Mods tree | ue4ss/Mods |
| unreal | PAK files and a Mods tree | Both Unreal destinations above |
| asi | ASI plugins | Game folder |

### Unreal Engine project folders

See the [87 Unreal games and supported layouts](community-games.md#unreal-engine).
Select the installation folder that contains both the configured
executable and the project's Content/Paks directory. For a detected Steam
installation, Play opens Steam so the game's normal launcher and options apply.
If you use a protected or online mode, check the game's rules first. A
successful deployment does not guarantee the game accepts a mod.

For `unreal_pak`, `ue4ss` or `unreal`, set `unreal_project` when the
game keeps its content in a subfolder. This fictional example accepts
both mod types.

```json
{
  "domain": "example",
  "name": "Example",
  "steam": 123,
  "executable": "Sample/Binaries/Win64/Sample-Win64-Shipping.exe",
  "layout": "unreal",
  "unreal_project": "Sample",
  "io_store": true
}
```

- Set `io_store` to true for games accepting [IoStore containers](https://dev.epicgames.com/documentation/unreal-engine/project-section-of-the-unreal-engine-project-settings?lang=en-US).
  Hearth accepts a standalone PAK or a matching set such as `Style.pak`,
  `Style.ucas` and `Style.utoc` in one archive folder. Partial sets are refused.
- Set `pak_root` to true only for games that load mods directly from
  `Content/Paks`. Leave it off for the default `~mods` subfolder.
- A standalone PAK goes to `Sample/Content/Paks/~mods`.
- `Mods/Tool/Scripts/main.lua` goes to
  `Sample/Binaries/Win64/ue4ss/Mods/Tool/Scripts/main.lua`. Install
  [UE4SS](https://docs.ue4ss.com/release/) under `Sample/Binaries/Win64`.
  Leave shared loader files such as `Mods/mods.txt` out of mod archives.

Omit `unreal_project` for the root-relative destinations in the table.
The executable may be at the root or in a subfolder for Unreal layouts.
Other layouts require a root executable. Use forward slashes and ordinary
folder names. Absolute paths, parent references and Windows device names
are rejected. Install frameworks separately.

For presets supporting both PAKs and UE4SS, put Blueprint packages directly
in a LogicMods folder. Check the Blueprint loader named in the mod instructions.
Hearth keeps the files under Content/Paks/LogicMods. If a partial set or a
mixture of winners would split an IoStore package, disable the conflicting
mod or move the complete set to higher priority.

**Unreal deployment options** in Setup health apply to the current profile.
Both start off in a new profile. Copying a profile copies both options,
including script activation. Changes to the copy leave the original profile
alone. Record a separate compatibility result for each profile.
Prefixing names in ~mods can influence load order in games
that sort by filename. Leave this off for packages with required names.
UE4SS activation adds enabled.txt to named script or native mods with a
Scripts/main.lua or dlls/main.dll entry point. Hearth leaves the shared
loader list alone. Only enable code you trust.

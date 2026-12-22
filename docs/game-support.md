# Windows game support in testing

Start with a single mod, confirm it appears in the game, then disable and
redeploy it to check the original game still works. Full games have dedicated
support. Basic games install files with limited extras. Community games use
reviewed definitions. Beta games have their own rules, but still need testing
with the real game. Experimental games are ones you set up with Ask Hearth.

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
Version constraints, optional expansions, Workshop modules, BLSE-specific
rules and multiplayer are outside this first integration.

Play passes the five base modules and enabled Hearth modules to Bannerlord.exe.
It leaves LauncherData.xml alone. See [TaleWorlds’ module guide](https://moddocs.bannerlord.com/asset-management/quickguide_create_a_mod/)
and the [single-player launch example](https://github.com/Atria-Bannerlord-Modding/BannerlordModdingDocumentation/blob/master/docs/_tutorials/basic-csharp-mod.md).

## Contribute a Community definition

[Lethal Company](https://steamdb.info/app/1966720/config/) is the first
example. Install [BepInEx](https://www.nexusmods.com/lethalcompany/mods/42)
first. Start with an archive containing a plugin DLL. Mixed packages with
configuration, dependencies or other assets need separate review.

Share a proposed entry in [community.json](../crates/hearth-games/src/community.json)
through a pull request. Include the source for each game fact, a synthetic
archive test and the results of any player testing. The catalog is bundled at
build time. No game or account data belongs in a definition.

| Layout | Accepted payload | Destination relative to the game |
| --- | --- | --- |
| bepinex | Plugin DLLs | BepInEx/plugins |
| melon_loader | Mod DLLs | Mods |
| re_framework | Lua scripts | reframework/autorun |
| unreal_pak | Single-file PAK mods | Content/Paks/~mods |
| ue4ss | A Mods tree | ue4ss/Mods |
| asi | ASI plugins | Game folder |

Only use a preset when the game uses those exact paths. The executable must
be at the root. A game that needs different paths, game-specific setup or
special loading rules needs its own integration. Frameworks are installed
separately. No framework downloads run in the background.

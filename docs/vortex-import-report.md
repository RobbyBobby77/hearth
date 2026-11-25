# Vortex game import

Scanned 86 bundled Vortex extensions at `116c8aba95ae2ef31dfdc7083eb909d611d3712a`.
Imported 3 as Basic. Hearth already supports 11 of
the extensions' games. The remaining 72 extensions need the work
listed below. The discovery and setup group includes facts that need manual
confirmation. External stubs need review of the separate extension they point to.

Regenerate from the repository root with
`node tools/vortex-import/report.mjs <Vortex-checkout> > docs/vortex-import-report.md`.

## Imported as Basic (3)

- [game-breakingwheel](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-breakingwheel) — Breaking Wheel
- [game-kerbalspaceprogram](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-kerbalspaceprogram) — Kerbal Space Program
- [game-stateofdecay](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-stateofdecay) — State of Decay

## Already supported (11)

- [game-cyberpunk2077](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-cyberpunk2077) — Cyberpunk 2077
- [game-fallout3](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-fallout3) — Fallout 3
- [game-fallout4](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-fallout4) — Fallout 4
- [game-fallout4vr](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-fallout4vr) — Fallout 4 VR
- [game-falloutnv](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-falloutnv) — Fallout: New Vegas
- [game-oblivion](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-oblivion) — Oblivion
- [game-sims4](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-sims4) — The Sims 4
- [game-skyrim](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-skyrim) — Skyrim
- [game-skyrimse](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-skyrimse) — Skyrim Special Edition
- [game-skyrimvr](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-skyrimvr) — Skyrim VR
- [game-starfield](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-starfield) — Starfield

## Metadata, discovery or setup review (6)

- [game-darksouls](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-darksouls) — custom launcher, registration needs manual review, setup steps
- [game-enderal](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-enderal) — registry lookup, tools to review
- [game-grimdawn](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-grimdawn) — registry lookup, setup steps
- [game-nehrim](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-nehrim) — tools to review
- [game-starbound](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-starbound) — custom launcher, setup steps, unresolved Windows executable
- [game-wolcen](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-wolcen) — setup steps

## Game-specific integration (59)

- [game-7daystodie](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-7daystodie) — custom deployment, custom installer, custom launcher, dynamic or external mod path, load order, mod types, setup steps, unresolved Windows executable, unresolved game metadata
- [game-ahatintime](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-ahatintime) — custom installer, setup steps, tools to review
- [game-baldursgate3](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-baldursgate3) — custom installer, dynamic or external mod path, load order, mod types, setup steps, tools to review, unresolved game metadata
- [game-battletech](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-battletech) — dynamic or external mod path, setup steps
- [game-bladeandsorcery](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-bladeandsorcery) — custom installer, custom launcher, dynamic or external mod path, load order, mod types, setup steps, tools to review, unresolved Windows executable, unresolved detection files, unresolved game metadata
- [game-bloodstainedritualofthenight](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-bloodstainedritualofthenight) — custom deployment, custom installer, custom launcher, dynamic or external mod path, load order, setup steps, unresolved game metadata
- [game-codevein](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-codevein) — custom deployment, custom installer, dynamic or external mod path, load order, setup steps, unresolved game metadata
- [game-conanexiles](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-conanexiles) — load order, setup steps
- [game-daggerfallunity](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-daggerfallunity) — custom installer
- [game-darkestdungeon](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-darkestdungeon) — custom installer, custom launcher, registry lookup, setup steps, unresolved Windows executable
- [game-darksouls2](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-darksouls2) — custom installer, registration needs manual review, tools to review, unresolved game metadata
- [game-dawnofman](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-dawnofman) — custom installer, extension dependency, mod types, registry lookup, setup steps
- [game-divinityoriginalsin2](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-divinityoriginalsin2) — dynamic or external mod path, multiple or unresolved registrations, registry lookup, setup steps
- [game-dragonage](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-dragonage) — custom launcher, dynamic or external mod path, extension dependency, registry lookup, setup steps
- [game-dragonage2](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-dragonage2) — dynamic or external mod path, extension dependency, registry lookup, setup steps
- [game-dragons-dogma](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-dragons-dogma) — custom installer, dynamic or external mod path, extension dependency, setup steps
- [game-elex](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-elex) — custom installer, setup steps
- [game-factorio](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-factorio) — dynamic or external mod path, setup steps
- [game-galciv3](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-galciv3) — custom installer, dynamic or external mod path, mod types, registry lookup
- [game-gardenpaws](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-gardenpaws) — extension dependency, registry lookup, setup steps
- [game-greedfall](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-greedfall) — custom installer, setup steps
- [game-grimrock](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-grimrock) — dynamic or external mod path, setup steps, unresolved Windows executable, unresolved detection files
- [game-kenshi](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-kenshi) — custom installer, custom launcher, setup steps, tools to review, unresolved Windows executable
- [game-kingdomcome-deliverance](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-kingdomcome-deliverance) — custom deployment, custom launcher, dynamic or external mod path, load order, setup steps, unresolved Windows executable, unresolved game metadata
- [game-masterchiefcollection](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-masterchiefcollection) — custom installer, custom launcher, mod types, registration needs manual review, tools to review, unresolved detection files, unresolved game metadata
- [game-microsoftflightsimulator](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-microsoftflightsimulator) — custom deployment, custom installer, custom launcher, dynamic or external mod path, load order, mod types, setup steps
- [game-monster-hunter-world](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-monster-hunter-world) — custom installer, mod types, registry lookup, setup steps, tools to review
- [game-morrowind](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-morrowind) — load order, registry lookup, setup steps, tools to review, unresolved game metadata
- [game-mount-and-blade](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-mount-and-blade) — custom installer, registry lookup, setup steps, unresolved Windows executable, unresolved detection files, unresolved game metadata
- [game-neverwinter-nights](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-neverwinter-nights) — custom installer, dynamic or external mod path, multiple or unresolved registrations, registry lookup, setup steps
- [game-neverwinter-nights2](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-neverwinter-nights2) — custom installer, dynamic or external mod path, mod types, registry lookup, setup steps
- [game-nomanssky](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-nomanssky) — custom launcher, mod types, setup steps, unresolved game metadata
- [game-oni](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-oni) — extension dependency, registry lookup, setup steps
- [game-pathfinderkingmaker](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-pathfinderkingmaker) — extension dependency, registry lookup, setup steps
- [game-pathfinderwrathoftherighteous](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-pathfinderwrathoftherighteous) — extension dependency, setup steps
- [game-pillarsofeternity2](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-pillarsofeternity2) — custom deployment, custom launcher, dynamic or external mod path, setup steps, unresolved Windows executable
- [game-prisonarchitect](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-prisonarchitect) — dynamic or external mod path, registry lookup, setup steps
- [game-rimworld](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-rimworld) — custom installer, custom launcher
- [game-sekiro](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-sekiro) — custom installer, setup steps
- [game-shadowrunreturns](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-shadowrunreturns) — custom deployment, setup steps, tools to review
- [game-sims3](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-sims3) — dynamic or external mod path, registry lookup, setup steps
- [game-spyroreignitedtrilogy](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-spyroreignitedtrilogy) — custom deployment, custom installer, dynamic or external mod path, load order, setup steps, unresolved game metadata
- [game-stardewvalley](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-stardewvalley) — custom installer, dynamic or external mod path, mod types, registration needs manual review, unresolved Windows executable, unresolved detection files, unresolved game metadata
- [game-survivingmars](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-survivingmars) — custom installer, dynamic or external mod path, registry lookup, setup steps, unresolved Windows executable
- [game-sw-kotor](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-sw-kotor) — custom installer, custom launcher, mod types, registry lookup, setup steps, unresolved Windows executable, unresolved detection files, unresolved game metadata
- [game-teamfortress2](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-teamfortress2) — custom installer, tools to review
- [game-teso](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-teso) — dynamic or external mod path, registry lookup
- [game-torchlight2](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-torchlight2) — custom installer, custom launcher, dynamic or external mod path, registry lookup, setup steps, unresolved Windows executable, unresolved detection files
- [game-totalwarthreekingdoms](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-totalwarthreekingdoms) — custom installer, custom launcher, setup steps, tools to review, unresolved Windows executable
- [game-untitledgoose](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-untitledgoose) — custom launcher, extension dependency, setup steps, unresolved game metadata
- [game-vtmbloodlines](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-vtmbloodlines) — custom launcher, mod types, registry lookup, setup steps
- [game-warthunder](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-warthunder) — mod types, setup steps
- [game-witcher](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-witcher) — mod types, registry lookup, setup steps
- [game-witcher2](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-witcher2) — mod types, registry lookup, setup steps, unresolved Windows executable, unresolved detection files
- [game-witcher3](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-witcher3) — custom installer, load order, mod types, registry lookup, setup steps, tools to review, unresolved Windows executable, unresolved game metadata
- [game-worldoftanks](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-worldoftanks) — dynamic or external mod path, registry lookup
- [game-x4foundations](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-x4foundations) — custom installer, mod types, registry lookup, setup steps
- [game-xcom2](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-xcom2) — custom installer, load order, multiple or unresolved registrations, setup steps, tools to review
- [game-xrebirth](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-xrebirth) — custom installer, multiple or unresolved registrations, unresolved game metadata

## External extension review (7)

- [game-dmc5](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-dmc5) — custom deployment, external extension stub, unresolved Windows executable
- [game-mount-and-blade2](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-mount-and-blade2) — custom deployment, external extension stub, unresolved Windows executable
- [game-palworld](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-palworld) — custom deployment, external extension stub, unresolved Windows executable
- [game-re2remake](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-re2remake) — custom deployment, external extension stub, unresolved Windows executable
- [game-re3remake](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-re3remake) — custom deployment, external extension stub, unresolved Windows executable
- [game-subnautica](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-subnautica) — custom deployment, external extension stub, unresolved Windows executable
- [game-subnauticabelowzero](https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-subnauticabelowzero) — custom deployment, external extension stub, unresolved Windows executable

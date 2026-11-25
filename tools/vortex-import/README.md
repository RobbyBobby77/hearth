# Vortex game facts

From the Hearth checkout, install the UI's locked TypeScript parser with
`npm ci --prefix app`, then run:

```sh
node tools/vortex-import/scan.mjs <Vortex-checkout> > vortex-scan.json
```

The input is a read-only checkout of [Nexus Mods Vortex](https://github.com/Nexus-Mods/Vortex).
The scanner reads the bundled `extensions/games/game-*/src` source into
syntax trees. It emits one entry per extension, with one set of facts for each
registration call it finds. Unresolved fields are explicit. Steam, GOG, Epic
and Xbox identifiers are included when their store can be identified from the source.

High confidence requires a fixed install-relative mod folder, a Windows
executable, known detection files and standard deployment. The scanner
translates a supported subset of installer and mod-type callbacks into
Hearth rules. It checks the support predicate and the copy instructions,
resolves literal paths and priorities, and records any unrecognized behavior
in the report. The BepInEx integration emits a prerequisite check for games
that declare the extension and use the standard plugins directory.

Directory-only setup is covered by Hearth's deployment. Game-specific setup,
custom launchers, load order, generated files, external destinations, and
unrecognized filters or transforms need review. Archives with unmatched
payloads or conflicting destinations open the folder picker.

## Regenerate the Basic game definitions

```sh
node tools/vortex-import/generate.mjs <Vortex-checkout>
```

The generator checks the extracted domains against the committed
`nexus-domains.json` fixture and uses the checkout's commit for source links.
To refresh the fixture, download [Nexus Mods' public games.json](https://data.nexusmods.com/file/nexus-data/games.json)
once and pass its local filename as the second argument. The fixture stores
only the domains relevant to the scan. Generation and tests work offline.

Run `node tools/vortex-import/report.mjs <Vortex-checkout>` to regenerate
`docs/vortex-import-report.md`. Run `node --test tools/vortex-import/scan.test.mjs`
to check extraction and classification against synthetic extensions.

## Community game extensions

Use an external cache directory. Cache the public catalogs and the GitHub
source revisions cited in the report, then scan the local files:

```sh
python tools/vortex-import/cache-community.py <community-cache>
node tools/vortex-import/community.mjs <community-cache> <cached-games.json>
```

The current Vortex catalog provides the list of game extensions. Legacy
GitHub manifest links, public GitHub repository searches, and extension-owned
`info.json` files help identify source. Put newly verified public sparse
checkouts in the cache's `repos/` directory and create a `.source-ready` file
at the checkout root. Keep the Nexus games list in a separate local file.
The scanner emits Rust facts, a Markdown report and a JSON analysis in the
cache. It checks licenses directly from the source and reports missing or
unrecognized licenses as “needs independent sourcing.” Only high-confidence
static definitions with an allowlisted GPL-compatible license are eligible.
Pass `--refresh-catalog` to the cache helper before each pass to refresh
the [public extension catalog](https://api.nexusmods.com/v3/vortex/extensions).
If over 25 additions qualify, supply an optional third
argument pointing to a JSON object mapping Nexus mod IDs to their public total
download counts. Remaining candidates are listed as deferred.

The same report data generates the community credits in
`app/src/lib/credits.generated.json` and `docs/credits.html`. Dependency
licenses for the selected packages come from Cargo metadata and installed
npm package manifests. Run `npm ci --prefix app` before regenerating.

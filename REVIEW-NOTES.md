# Categories and collection authoring review

## Proven findings

None yet. The review stopped before adding any regression tests or fixes.

## Untested leads

- The export pulls the connected Nexus account name into `info.author` without an author field or opt-in in the wizard. Test an actual export with a synthetic account and check the manifest and archive for private data.
- Vortex applies `after` rules to installed mod references. Hearth generates synthetic logical filenames from display names, so a renamed Nexus mod may leave a rule unresolved in Vortex. The adjacent rule chain may also lose precedence when an intermediate optional mod is skipped.
- The export emits explicit nulls for optional manifest fields. Check the exported JSON against Vortex's validator and installer, including `collectionConfig`. The upstream source distinguishes `source.md5` from rule `fileMD5`, `source.logicalFilename` from rule `logicalFileName`, and uses manifest `choices` for installer choices. Verify plugin order separately from enabled flags. [Vortex collection installer](https://github.com/Nexus-Mods/extension-collections/blob/109ae729e82a9b27ade67969f771ba7f6542346b/src/collectionInstall.ts) · [Collection schema types](https://github.com/Nexus-Mods/extension-collections/blob/109ae729e82a9b27ade67969f771ba7f6542346b/src/types/ICollection.ts)
- Bundle authoring reads whole source archives under the store lock and duplicates archive buffers. Test large inputs, links and junctions on the source path, case-insensitive name collisions, and non-ASCII names. The wizard displays a redistribution warning. The Vortex creator writes bundled directories and the installer has a compatibility path for prepacked 7z bundles. Verify Hearth's nested ZIP behavior in Vortex.
- Category backfill snapshots pending rows before network requests and later assigns categories unconditionally. Check whether a manual assignment made while a lookup is in flight gets overwritten. Check offline recovery, quota with missing headers, and continued progress past a repeatedly failing record.
- Existing database migration, duplicate and renamed categories, category deletion expectations, grouped drag reorder, and UI error recovery still need targeted review.

## Where the review stopped

- Merged `origin/main` in `5df906a` and resolved six conflict files. The e2e runner includes all eight suites from the two branches.
- Read the architecture authoring section and branch handoff. Located the current Vortex downloader and reference matcher in the main checkout's Vortex clone and inspected the upstream Collections extension. The requested round trip with a renamed mod and comparison against real collection manifests are pending.
- `npm ci` completed in `app/` and `tests/e2e/`. `cargo test --workspace` reported 316 passed, 0 failed, and 1 ignored using the review's dedicated Cargo target.
- Clippy, Svelte check, accessibility, privacy, and e2e are pending. E2e suites run so far are 0 of 8. Maintain the one-minute quiet period on ports 9333, 9444, 5199, and 9555 before running them.
- Merge verdict is pending the regression work and remaining verification.

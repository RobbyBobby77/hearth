# Categories and collection authoring review

Reviewed `categories-authoring-final` from `origin/categories-authoring-reviewed` with the first `origin/main` merge in `9829e5d`. A second merge in `435a209` incorporated the per-checkout desktop runner from `77fc511`. The runner includes all nine suites, and authoring uses the shared sandbox and port configuration.

## Proven findings

The regression checks below failed before the fixes in `4ea82c3`.

| Finding | Regression evidence and fix |
| --- | --- |
| Collection export disclosed the connected Nexus account name. | `e2e-authoring.mjs` found the synthetic account name in the ZIP manifest and in the reimport preview. The wizard now starts with a blank, editable author. Revisions remember an explicitly chosen author and let the user clear it. The fixture also checks archive entries, the synthetic API key and the sandbox path. Previously saved ZIPs retain the contents they were exported with. |
| Optional manifest fields contained values Vortex's validator rejects. | `vortex_export_omits_absent_optional_fields` failed on serialized null fields. Vortex's generated validator reported 82 errors on the original desktop export. Absent values are omitted, including `collectionConfig`, so the installer can use its default config. The regression checks the distinct `source.md5` and rule `fileMD5` spellings and the `choices` payload. |
| Bundled entries emitted a synthetic logical filename and an empty clone file list. | `vortex_export_keeps_bundled_file_expression_and_fresh_install_mode` exercises the conditions used by Vortex's rule converter. The export now preserves the exact file expression and omits empty clone, patch and override lists. |
| A curator's local mod name did not identify a Nexus file on another machine. | `vortex_rules_identify_renamed_nexus_mods_by_repository_file` failed on the missing repository reference. The order rules use exact Nexus file IDs and shared source/rule tags for bundled files. The current Vortex reference matcher also rejected the original export against a synthetic recipient mod with different names. |
| Skipping an optional middle mod disconnected the Vortex order rules. | `vortex_rules_connect_required_mods_across_skipped_optionals` failed when the selected endpoints had no direct rule. Rules now span a run of optional predecessors to the preceding required mod and preserve the relative order of any subset. |
| Archive names collided on case-insensitive filesystems. | `bundle_names_are_unique_on_case_insensitive_filesystems` uses case variants of a non-ASCII basename. The exporter now de-duplicates names without changing their archive extension. |
| Backfill overwrote a manual choice made during a Nexus lookup. | `backfill_preserves_a_manual_assignment_during_lookup` sets the category after the mock receives the request and before it replies. Backfill now writes only when the category is still pending. |
| One failing Nexus record starved subsequent records. | `repeated_lookup_failure_does_not_starve_later_mods_without_quota_headers` reproduces repeated HTTP 500 responses and a one-request budget. The rotating cursor lets a healthy mod progress and the failing mod recover later. Rate limits, connection failures, and expired authentication stop the batch. |

The collection compatibility checks used the [pinned schema](https://github.com/Nexus-Mods/extension-collections/blob/109ae729e82a9b27ade67969f771ba7f6542346b/out/generatedSchemas/ICollection.schema.json), [generated validator](https://github.com/Nexus-Mods/extension-collections/blob/109ae729e82a9b27ade67969f771ba7f6542346b/src/validationCode/ICollection.validate.js), [installer](https://github.com/Nexus-Mods/extension-collections/blob/109ae729e82a9b27ade67969f771ba7f6542346b/src/collectionInstall.ts), and the locally available Vortex matcher at `116c8ab`.

## Unproven

- A live Vortex round trip, a comparison against published collection manifests, and Nexus Collections upload compatibility remain open. The installer copies bundles into collection staging and the current Vortex downloader hands the recorded local path to its download importer. That source check leaves open whether current Vortex and Nexus accept the nested ZIP, reproduce FOMOD choices throughout the install, and apply the expected conflict rules. The fixture round trip exercises Hearth's importer.
- The export records plugin sequence and enabled flags separately. Vortex's Gamebryo parser reads the enabled flags and applies separate LOOT rules. The exported sequence alone leaves recipient plugin order unverified. [Vortex Gamebryo parser](https://github.com/Nexus-Mods/extension-collections/blob/109ae729e82a9b27ade67969f771ba7f6542346b/src/util/gameSupport/gamebryo.tsx)
- Large bundles, redirected source paths such as symlinks and junctions, and inspection of arbitrary bytes inside user-supplied archives remain unverified. The export still reads bundle bytes while holding the store lock and buffers archive data before writing. The desktop privacy check covers only its synthetic inputs. Users see the archive basename and a redistribution warning before export.
- Store tests cover pre-category migration, idempotent reopen, normalized duplicate user names, and retaining a user rename across a Nexus refresh. Nexus sync retains rows that disappear remotely, and the UI has no delete action. Duplicate entries within a remote category payload and deletion semantics beyond that documented behavior remain unverified.
- Recovery after record-level HTTP failures was tested with absent quota headers. Recovery after a real network disconnect and reconnection remains unverified.

## Verification

- `cargo test --workspace` passed with 333 passed, 0 failed, 1 ignored.
- `cargo clippy --workspace -- -D warnings` passed.
- `npm run check` in `app/` passed with 0 errors and 0 warnings.
- `tools/check-privacy.ps1` passed, including its self-test and 273 tracked paths.
- `node tests/a11y/run.mjs` passed across 30 view and theme combinations with zero serious or critical findings. Keyboard flows passed.
- The isolated desktop run passed all 9 suites with 287 reported checks (e2e 65, e2e-cyberpunk 18, e2e-collections 50, e2e-authoring 45, e2e-assistant 41, e2e-oblivion-remastered 24, e2e-kcd2 23, e2e-basic 5, e2e-oauth 16). The authoring suite covered duplicate-name recovery, grouped priority, flat pointer reorder, plugin sequence in the manifest, and enabled flags after Hearth reimport.
- Vortex's pinned generated validator accepted the revised desktop manifest with zero errors. The current Vortex matcher resolved its exact Nexus rule against the synthetic renamed install that the original rule missed.

## Merge verdict

**Merge after an isolated Vortex import and bundle-source privacy check.** Validate nested ZIPs, FOMOD choices and conflict order with a disposable Vortex profile, confirm what the recipient can expect for plugin sequence, and verify exports from redirected bundle paths before shipping the feature.

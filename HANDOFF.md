# Handoff: categories-authoring

Branch `categories-authoring`. Both features are in one commit (`7423e32`) because of a usage cutoff. The tree was green when it was committed. Do not push to `main`.

Target dir: `%LOCALAPPDATA%\hearth-build\target-grok-authoring`.
E2e sandbox: `%LOCALAPPDATA%\hearth-build\e2e-authoring`.
Commit identity for this worktree: `RobbyBobby77` / `287314636+RobbyBobby77@users.noreply.github.com`.

## Done and tested

Mod categories:

- Every mod has a category. Nexus mods use the Nexus category. `NexusClient::game` reads the game info endpoint (category list). `mod_info` has `category_id`. The list is cached per game (`categories.synced_at.{game}`, 24h).
- Users can rename a category, create their own, and reassign one mod or a selection. A rename sets `renamed` and is kept when the Nexus list refreshes. Sync matches on `nexus_id`, updates `nexus_name`, and does not delete vanished Nexus rows or touch user/uncategorized rows.
- Mods page: category chip, category filter next to All/Enabled/Disabled/Conflicts/Updates, optional Group by category (collapsible, priority order kept inside each group), bulk select then Set category.
- Store migration is `ensure_categories` in `crates/hearth-core/src/store.rs`. It creates the tables if missing and sets `user_version` to 4 only when the current version is lower, so a later migration on another branch can coexist. Local mods are backfilled to Uncategorized. Nexus mods with a null `category_id` stay pending for the lazy backfill.
- Backfill (`app/src-tauri/src/categories.rs`) uses a floor of 20 on the tighter of the hourly and daily remaining counts. If both are unknown it makes one call. A stale list takes the first call. Mod lookups use the rest, capped at 4, with 400ms between them. The loop starts after 2 seconds, then every 15 minutes. `categories::kick` runs one pass after the API key is saved. A new Nexus install copies `category_id` only when a cached Nexus row matches. Otherwise the mod stays null so backfill can still run.
- The store mutex is not reentrant. `finalize` in `install.rs` resolves `category_id` before `insert_mod_for_profiles`. Doing that lookup inside the insert deadlocks when a Nexus category id is set.

Collection authoring:

- Collections page has New Collection. Steps: pick mods (enabled mods included by default, with a category filter), required or optional, Nexus file or bundled archive (permissions warning for bundles), install note, FOMOD choices taken from the saved choices (`save_fomod_choices`), mod-order `after` rules, plugin load order (`name` plus `enabled`), then name, summary, version, and an image.
- Export is a deflate zip that Hearth's importer and Vortex can read: `collection.json` at the archive root plus `bundled/<fileExpression>`. The picture is stored beside the revision history, not inside the zip. Saving again bumps the revision and keeps each zip under `{HEARTH_DATA_DIR}/collections/authored/{id}/r{rev}.zip`.
- There is no Nexus upload. The button is Save collection file, with a short note to upload the file on the Nexus website.
- Round trip: export, then `hearth-collections` plan, matches the original setup, including FOMOD choices and optional mods. Dropping an optional mod in the middle drops only the rules that touch it.

## Partial, and what is left

- Uploading to Nexus is intentionally not implemented. It needs the Collections upload API and an approved application.
- Plugin load order is stored as `plugins: [{name, enabled}]`. `apply_order` still runs LOOT and then applies enabled flags only. It does not restore plugin sequence. Leave that unless a new task asks for it.
- A mod whose source was guessed from a file name (`ModSource::Nexus` with no `file_id`) cannot be bundled. The wizard blocks Next and Save for that row. A true local install (`ModSource::Archive`) can be bundled.
- The collection image is not packed into the zip.

Nothing else in this task is unfinished.

## Known problems

- None blocking on this branch.
- The install hang was a same-thread deadlock: `ctx.store().insert_mod_for_profiles(..., category_id: nexus_category_row(...))` locked the store, then the argument locked it again. Archive mods skipped the inner lock and installed. Nexus mods with a category id hung until the test killed the process. The lookup is now a separate statement.
- Category `<select>` values must be compared as strings. `String(categoryId) !== categoryFilter` hides every mod when Svelte keeps the option value as a number.
- `e2e-authoring.mjs` scopes Close, Next, and mod names to the dialog. The window chrome also has a Close button, and install toasts repeat the mod name.
- E2e ports 9333, 9444, 5199, and 9555 (assistant) are shared. Run `tests/e2e/run.ps1` only when they are free. Another worktree's mock, without the game-info route, answers `games/{domain}.json` with 404 and the category-list wait times out. Do not kill `hearth-app` or Vite processes this worktree did not start.
- PowerShell turns cargo's stderr into a `NativeCommandError`. Trust `$LASTEXITCODE` and the `test result:` lines.
- Do not rustfmt existing files such as `store.rs` and `downloads.rs`. Clippy `-D warnings` does not include line length.
- Pre-existing test fixtures mention `RYZEN-BOX` and `Casey Quinn` in redact/report tests. Do not add real names, emails, or machine names.

## Vortex `collection.json`

Vortex's collections extension (the in-tree `extensions/collections` installer, and the creator that ships as `Nexus-Mods/extension-collections`) writes one `collection.json` at the archive root plus a top-level `bundled/` directory. `collectionInstall.ts` requires that manifest and treats `bundled/` as files that ship with the collection rather than as another mod. A collection archive is a zip or 7z that 7-Zip can read.

The manifest Hearth already parses is that document:

- `info`: name, author, description, `domainName`
- `mods`: Nexus `modId` / `fileId`, or `source.type: "bundle"` with `fileExpression`; also `optional`, FOMOD `choices`, and install notes
- `modRules`: `before` / `after` on a logical file name, Nexus repo id, md5, or file expression
- `plugins`: `name` plus `enabled`, in load order

Hearth writes a deflate zip (the `zip` crate), not an upload. Mod order is a chain of `after` rules, which `plan` turns back into the same low-to-high order. The same note is in `ARCHITECTURE.md` under "### Authoring (prior art)".

## What was verified

- `cargo test --workspace` passed after the deadlock fix (0 failed, 1 ignored).
- `cargo clippy --workspace --all-targets --offline -- -D warnings` passed.
- `npx svelte-check --threshold warning` from the repo: 0 errors, 0 warnings.
- `node tests/a11y/run.mjs` passed (0 serious/critical).
- `powershell -File tests/e2e/run.ps1` with the target dir and `HEARTH_E2E_DIR` above. `E2E_EXIT:0`. Pass counts: e2e 57, e2e-cyberpunk 18, e2e-oblivion-remastered 24, e2e-collections 50, e2e-authoring 33, e2e-assistant 34.
- Preview screenshots via `tools/ui-preview/inline.mjs`: `%LOCALAPPDATA%\hearth-build\ui-authoring\mods-categories.png` and `collections-authoring.png`. The passing e2e run also wrote `a01-categories.png`, `a02-authoring.png`, and `a03-reimported.png` under the e2e shots directory. The live Tauri window was not driven with preview browser tools. E2e is the live check.

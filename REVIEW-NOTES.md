# Profile settings and saves merge review

Merged `origin/profiles-saves-reviewed` into Hearth 0.2.14, then merged
`origin/main` at `a2d07c0` (Hearth 0.2.15). The combined branch includes Monster
Hunter Wilds, Elden Ring, Hogwarts Legacy, About & credits, the Kingdom Come
fixes, and startup repair for an active game that Hearth no longer supports.
The three new games have no Saves tab or profile INI controls. Coral Island
remains removed.

## Changes

- Copying a profile carries over its mod choices, load order, INI copies and
  both profile flags. If the source owns the live INIs, the copy includes
  current edits. Hearth removes the source's save path override from the
  copied INIs and gives a copy with local saves enabled its own empty folder.
- Deleting the live INI owner installs the next profile's settings through
  the same INI swap and save path logic used for a normal switch. It skips
  the outgoing save-back, removes the deleted profile's INI copies and save
  path bookkeeping, and keeps its saves and co-saves. The confirmation shows
  the folder where they stay.
- The INI editor disables editing while a file loads. The two profile
  settings in the game menu support arrow-key navigation and keyboard
  activation. “Manage profiles…” remains the last item.
- Profile copy and deletion also handle Elden Ring and Hogwarts Legacy
  load-order settings.

## Verification

Ran on Windows with
`$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'hearth-build\profiles-saves-merge'`.
The initial locked test detected a stale `hearth-saves` entry after the merge.
`cargo update --workspace --offline` synchronized that entry with the
inherited workspace version and left third-party dependencies unchanged.
The desktop runner selected its own ports and used a separate fixture directory
and mock Nexus.

Installed frontend test dependencies with `npm.cmd ci` in `app/` and
`tests/e2e/` (both exited 0). Cleared `HEARTH_E2E_PORT_BASE` and `HEARTH_E2E_DIR`
in the runner shell to use the checkout defaults.

The first full desktop run exited 1. In `e2e-saves`, the test checked the
deployed plugin before the Enable action queued deployment. The test now
waits for the save list to update, then waits for deployment before checking
the file. The second full run passed `e2e-saves` and exited 1 with one suite
failure. A follow-up `powershell -ExecutionPolicy Bypass -File tests/e2e/run.ps1 e2e-collections`
exited 0. The table records the final full run.

| Command | Result |
| --- | --- |
| `cargo test --workspace --locked` | Exit 0. 438 passed, 1 ignored (the 20,000-file deployment benchmark). |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | Exit 0. |
| `npm.cmd run check` in `app/` | Exit 0. Zero errors and zero warnings. Used `npm.cmd` under PowerShell's Restricted execution policy. |
| `node tests/a11y/run.mjs` | Exit 0. Zero serious or critical axe findings. Keyboard flows passed. |
| `powershell -ExecutionPolicy Bypass -File tests/e2e/run.ps1` | Exit 0. All twelve suites passed, including `e2e-saves`. The execution policy was scoped to the runner process. |

`e2e-saves` verified the local-save toggle, the custom INI path and trailing
backslash, and restoration of the shared save list. It also verified that a
copy uses a different empty folder, that deleting the active profile installs
the next profile's INI, and that the deleted profile's save and co-save remain.
The individual-save action moved the fixture save and co-save to the Windows
Recycle Bin.

## Remaining risks

- Desktop save tests use constructed Skyrim SE fixtures. Other save formats
  have parser fixtures, and Oblivion Remastered has desktop coverage for Saves
  tab visibility. Actual game behavior with live saves remains unverified.
- The INI swap journal recovers interrupted replacements. The SQLite update
  and file cleanup are separate steps, so an interrupted or failed cleanup can
  leave a retired profile available for deletion again.

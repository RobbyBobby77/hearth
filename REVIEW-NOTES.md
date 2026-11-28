# Profile settings and saves merge review

Merged `origin/profiles-saves-reviewed` into Hearth 0.2.14, then incorporated
main's Monster Hunter Wilds, Elden Ring, Hogwarts Legacy, and About & credits
updates. The merged tree keeps main's profile manager, multi-select Mods
list, and per-checkout desktop test ports. Conflict resolution dropped
the incoming Ask Hearth references.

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

Ran on Windows. Cargo used
`%LOCALAPPDATA%\hearth-build\profiles-saves-merge`. The desktop runner used
a separate fixture directory, its checkout-specific ports, and mock Nexus.

| Command | Result |
| --- | --- |
| `cargo test --workspace --locked` | Exit 0. 427 passed, 1 ignored. Includes profile flag persistence, INI duplication, independent save folders, and deletion that preserves saves. |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | Exit 0. |
| `npm.cmd run check` in `app/` | Exit 0. Zero errors and zero warnings. Used `npm.cmd` because PowerShell blocked `npm.ps1`. |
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

**Verdict: Ready to merge.**

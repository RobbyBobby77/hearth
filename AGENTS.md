# AGENTS.md

Instructions for AI coding agents (Codex, Claude Code, Cursor, Copilot and
others) working on Hearth. People should read [CONTRIBUTING.md](CONTRIBUTING.md);
this file says the same things more densely. This file is the source of truth
for agent behaviour in this repository.

Hearth is a mod manager for Nexus Mods games (a Vortex rewrite): Rust
workspace, Tauri 2 desktop app, Svelte 5 interface. It ships to real players on
Windows, with Linux (Steam + Proton) in testing. **It writes into people's game
folders. Mistakes can break someone's game or lose their saves.**

## Hard rules

Never break these, even if a task seems to ask for it. If a task conflicts
with them, stop and say so.

1. **Tests never touch real user data.** Not the real `%APPDATA%\Hearth` (use
   `HEARTH_DATA_DIR`), not the real Documents folder (use
   `HEARTH_DOCUMENTS_DIR`), not real game folders, not the OS credential store,
   not real Nexus Mods accounts, not real AI services, not the network. Use temp
   dirs, the fixtures, the mock Nexus server (`tests/e2e/mock-nexus.mjs`,
   `HEARTH_NEXUS_API_BASE`) and the mock AI services (`tests/e2e/mock-ai.mjs`,
   `HEARTH_ASSISTANT_API_BASE`).
2. **Game folders change only through the deploy engine** (`crates/hearth-deploy`).
   It journals, backs up originals, checks ownership and can purge. Don't
   write, move or delete files in a game folder any other way.
3. **Respect Nexus Mods.** Never automate the "Slow download" button or
   otherwise get around the rules for free accounts. Never impersonate Vortex
   or use another app's OAuth client id or API key. Requests the player
   didn't ask for (update checks, category lookups) go through
   `NexusClient::background()` and run only while **Check for mod updates
   automatically** is on (`mod_updates::automatic`). Don't add new timers
   that poll Nexus. At the request limit, wait for the reset
   (`NexusClient::paused_until`) instead of retrying.
4. **Credentials live only in the OS keyring.** Never in files, the database,
   logs, test fixtures or error messages. Text that goes into problem reports
   passes through `app/src-tauri/src/redact.rs`.
5. **No personal information** in code, tests, docs, commits or binaries:
   no real names, user names, home paths (`C:\Users\<name>`, `/home/<name>`),
   machine names or emails. Use obvious fakes (`Casey Quinn`, `casey`,
   `RYZEN-BOX`, `example.com`). Commit with a GitHub noreply email.
   `tools/check-privacy.ps1` enforces part of this in CI.
6. **No secrets or signing keys** in the repository. Only the maintainer
   publishes releases, with `tools/release.ps1`. Don't run it unless the
   maintainer explicitly asks you to in the current session, and never
   change the updater keys or endpoints.
7. **Clean up only what you created.** Never kill processes your code or
   tests didn't start. Never delete files outside temp dirs you made.
8. **Stay in scope.** Change what the task needs. Don't reformat unrelated
   code, rename things for taste, or "simplify" safeguards you don't fully
   understand (see below).
9. **Dependencies:** add one only with a clear reason, and say why. Pin GitHub
   Actions to full commit SHAs. Keep GPL obligations: credit new third-party
   code and tools.

## Safeguards that look odd but are deliberate

Read the surrounding comments and tests before touching these:

- Downloads write per-job partials named `.hearth-<16 alphanumerics>.part`,
  then publish with a hard link (falling back to reserve-and-rename), so two
  downloads never overwrite each other. Startup cleanup only removes partials
  no queued, running or paused download owns.
- Archive extraction has size, entry-count and memory limits. Solid RAR4 goes
  through a bundled 7-Zip helper process with a 2 GiB memory cap.
- The deploy engine journals every batch (`pending.json`) and checks the game
  folder's identity before recovering.
- Collection caches swap a `current` pointer under a lock shared with
  cancellation.
- Profile INI and save-folder swaps refuse to run while the game is running.
- Every release also posts a "bridge" `latest.json` to the old
  `hearth-releases` repository, so installs from 0.2.16 and older still update.
- Every copy of the Nexus client shares one request-limit record
  (`crates/hearth-nexus/src/quota.rs`). After a spent allowance or a 429 it
  holds back every request until the reset. Background copies also stop at
  500 requests left for the day, so automatic work never uses what the
  player's downloads need.
- The INI editor refuses to save over a file that changed after it read it.
  A profile settings swap keeps any live INI it can't match to a saved copy
  in `game-settings/<game>/kept` before replacing it.
- A staged mod folder stays reserved until its record is saved, so a
  database error can't leave untracked files in staging.
- `app/src/themes.generated.css` and `app/src/lib/themes.generated.json` come
  from `tools/themes/omarchy.mjs`. Regenerate them; don't edit them. A test
  fails when they're out of date.
- The Linux AppImage build strips private export paths from GTK's embedded
  SVGs (`tools/appimage_privacy.py`) and checks the bundle before upload.
- The e2e runner deletes only sandbox folders that hold its
  `.hearth-e2e-sandbox` marker.
- Whatever Ask Hearth changes waits on a card, and saying yes runs the saved
  `Action` behind that card, never something the model wrote later. Cards expire
  when the game, folder or profile changes. Everything sent to an AI service goes
  through `assistant/privacy.rs`.
- Ask Hearth has no tools that read Nexus Mods, because of its terms on AI.

## Project map

| Path | What it is |
|---|---|
| `crates/hearth-core` | Shared types, SQLite store, app paths, progress |
| `crates/hearth-games` | Game definitions, install detection (Steam, GOG, Epic, Xbox; Steam + Proton on Linux), launching, profile INIs and save folders |
| `crates/hearth-nexus` | Nexus Mods API client and its request limit, `nxm://` links, sign-in |
| `crates/hearth-download` | Resumable download manager |
| `crates/hearth-install` | Archive extraction, install heuristics, FOMOD |
| `crates/hearth-libarchive-sys` | Vendored libarchive for RAR |
| `crates/hearth-deploy` | Hardlink deployment, conflicts, purge, journal |
| `crates/hearth-plugins` | Bethesda `plugins.txt`, load order, LOOT sorting |
| `crates/hearth-saves` | Bethesda save headers and missing plugins |
| `crates/hearth-bg3` | Baldur's Gate 3 package metadata and `modsettings.lsx` |
| `crates/hearth-collections` | Collection parsing and install planning |
| `crates/hearth-health` | Setup and install health checks (deployments, dependencies, collections, save compatibility) |
| `crates/hearth-redarchive` | Cyberpunk 2077 archive conflicts |
| `crates/hearth-assistant` | Ask Hearth: AI services, the skills the model reads (`skills/*/SKILL.md`) and the tool loop |
| `app/src-tauri` | The desktop app: Tauri commands and wiring |
| `app/src` | Svelte 5 interface |
| `tests/e2e` | End-to-end suites that drive the real app (Windows; `e2e-linux.mjs` on Linux) |
| `tests/a11y` | Accessibility check: the preview interface in headless Chromium with axe-core |
| `tools` | Release, privacy check, 7-Zip fetch, build-cache cleanup, AppImage privacy and smoke tests, theme generator (`themes/`), Vortex import scan |
| `docs` | The website (GitHub Pages) and `linux-testing.md` |

`ARCHITECTURE.md` documents each crate's contract. Read the relevant part
before changing a crate.

## Commands

Run from the repository root. Keep build output out of synced folders
(`CARGO_TARGET_DIR` pointing at a local folder).

```powershell
$env:HEARTH_7ZIP = & .\tools\fetch-7zip.ps1   # first: archive tests skip without it
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cd app; npx svelte-check --threshold warning; npm run build; cd ..   # if app/src changed
node --test tools/vortex-import/scan.test.mjs tools/themes/omarchy.test.mjs tools/clean-build-cache.test.mjs app/src/lib/intro.test.mjs app/src/lib/modUpdates.test.mjs app/src/lib/assistantText.test.mjs tests/e2e/cleanup-linux.test.mjs
node tests/a11y/run.mjs                                    # if app/src changed
powershell -NoProfile -ExecutionPolicy Bypass -File tools\check-privacy.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File tests\e2e\run.ps1   # all suites
powershell -NoProfile -ExecutionPolicy Bypass -File tests\e2e\run.ps1 e2e-saves   # one suite
```

These match CI (`.github/workflows/ci.yml`). The `node --test` files are
listed by hand, so add a new `*.test.mjs` to this command and to CI. The
accessibility check needs `npm ci` in `app` and `tests/e2e` and, once,
`node tests/e2e/node_modules/playwright-core/cli.js install chromium`. CI
can't run the Windows desktop suites (the app can't open on hosted runners),
so run them yourself when a change touches installs, deploys, downloads,
collections, Nexus requests or game folders.

Linux: see `docs/linux-testing.md` (set `HEARTH_SKIP_INSTALL_DISCOVERY=1` for
cargo test and clippy; the desktop suite runs under `xvfb-run`). CI runs the
Linux checks on every push; for Linux-only code you can't run locally, put
the logic in a platform-neutral function with tests, keep the
`#[cfg(target_os = "linux")]` part thin, and check the CI run.

## Definition of done

- All the commands above that apply pass, with no new warnings.
- New behaviour and every bug fix have tests. A fix's test fails without it.
- User-facing messages are plain language and say what to do next.
- Errors are typed (`thiserror`). Never panic on user data or file contents.
- Docs (`ARCHITECTURE.md`, `docs/`) are updated when a contract changes.

## Code style

- Small functions with one job. Put tests next to the code (`mod tests`).
- Pure logic in functions that take their inputs (paths, env lookups,
  clocks) as parameters, so it's testable without touching the system.
- Comments explain why, not what.
- Match the style of the file you're in.

## When you finish

Report:

1. What changed, by file, and why.
2. What you ran, with results and counts (for example "cargo test: 518
   passed, 0 failed").
3. What you didn't verify, such as Linux-only behaviour, real games, or real
   Nexus accounts.
4. Anything you skipped or are unsure about.

Never claim a check passed if you didn't run it.

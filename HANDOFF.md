# Handoff: profiles-saves

This is the handoff for the original implementation. See [REVIEW-NOTES.md](REVIEW-NOTES.md)
for current verification and [ARCHITECTURE.md](ARCHITECTURE.md) for the current implementation.

Branch `profiles-saves`. First commit `cd0882f` is the feature. This commit fixes the last e2e failure that was found after that push. No pull request was opened.

Do not read or write the real Documents, My Games, save folders, or game folders. Do not touch `%APPDATA%\Hearth`. Do not kill `hearth-app` processes you did not start. Ports 9333, 9444, 5199, and 9555 are shared with other agents. Wait until all four are free, then run e2e. A private sandbox avoids clobbering them:

```
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\hearth-build\target-grok-saves"
$env:HEARTH_E2E_DIR = "$env:LOCALAPPDATA\hearth-build\e2e-sandbox-grok-saves"
powershell -File tests/e2e/run.ps1
```

`run.ps1` sets `HEARTH_DOCUMENTS_DIR` to the fixture's `documents` folder for every suite.

## Done and tested

Per-profile INIs, off by default. Toggle copy is "Use separate game settings for this profile" in the game menu and in Settings. Turning it on copies the live files into `game-settings/<game>/originals` once (that backup is never overwritten), seeds `game-settings/<game>/profiles/<id>`, and installs those copies. Profile switch and Play save the live files back to the owning profile, then install the destination. Turning the toggle off saves back and restores the originals. Every replacement is a sibling temp file plus rename. `state.json` resumes a crash. A live file that matches neither the incoming copy nor the originals is kept under `game-settings/<game>/kept`.

File names do not change per store. The My Games folder still comes from `my_games_dir`. Oblivion Remastered is the exception: `my_games_folder` passes the game root, and the files live under `Saved/Config/Windows` or `WinGDK`.

| Game | INI files | `SLocalSavePath` written into |
| --- | --- | --- |
| Skyrim LE | `Skyrim.ini`, `SkyrimPrefs.ini` | `Skyrim.ini` |
| Skyrim SE | `Skyrim.ini`, `SkyrimPrefs.ini`, `SkyrimCustom.ini` | Custom, then `Skyrim.ini` |
| Skyrim VR | `SkyrimVR.ini`, `SkyrimPrefs.ini`, `SkyrimCustom.ini` | Custom, then `SkyrimVR.ini` |
| Enderal SE | `Enderal.ini`, `EnderalPrefs.ini`, `EnderalCustom.ini` | Custom, then `Enderal.ini` |
| Fallout 3 | `Fallout.ini`, `FalloutPrefs.ini` | `Fallout.ini` |
| Fallout New Vegas | `Fallout.ini`, `FalloutPrefs.ini`, `FalloutCustom.ini` | Custom, then `Fallout.ini` |
| Fallout 4 | `Fallout4.ini`, `Fallout4Prefs.ini`, `Fallout4Custom.ini` | Custom, then `Fallout4.ini` |
| Fallout 4 VR | those three plus `Fallout4VRCustom.ini` | VR custom, Custom, `Fallout4.ini` |
| Oblivion | `Oblivion.ini` | `Oblivion.ini` |
| Starfield | `StarfieldPrefs.ini`, `StarfieldCustom.ini`, `Starfield.ini` in My Games, and `Starfield.ini` in the game root | Custom, My Games `Starfield.ini`, game-root `Starfield.ini` |
| Oblivion Remastered | `Game.ini`, `Engine.ini`, `GameUserSettings.ini`, `Input.ini` | no local-saves toggle |

"Keep this profile's saves in their own folder" writes an absolute `SLocalSavePath` with a trailing backslash to `<hearth data>/saves/<game>/<profile-id>\`. The previous value is remembered and restored when the toggle goes off. Hiding another profile's path (when the destination does not use separate INIs) does not forget that memory. Existing saves are not moved.

The INI editor opens from the Games tile "…" item "Game INI files…". It is raw text. Save rejects a line that is not a comment, a `[section]`, or `key=value`, and leaves the file unchanged. A good save is written to the profile copy and to the live file when this profile owns it.

The Saves tab is shown when `game.managesInis` is true (same idea as `LOAD_ORDER_FAMILIES`). It lists name, character, level, location, play time, date, and a screenshot thumbnail. Each save says "This save needs N mods you don't have enabled" and names missing versus turned-off plugins. Enable is offered only when the plugin belongs to an installed mod. Delete asks for confirmation and uses `trash::delete`. There is no permanent-delete fallback. Backup copies the save and its co-save (`.skse`, `.f4se`, `.nvse`, `.fose`, `.obse`, `.sfse`) under `backups/<game>/saves`.

Store columns `separate_inis` and `local_saves` are added with an idempotent `ALTER TABLE` after the versioned migrations. `user_version` stays 3 so another branch can still add its own migration. Inserts omit the new columns.

`crates/hearth-saves` never panics on corrupt input. `random_bytes_never_panic` feeds it random bytes. Fixtures are built in the tests and in `make_fixture.py`. No real saves were downloaded.

### What works per game

- Skyrim LE: INIs, local saves, `.ess` header, RGB screenshot, no compression field. Co-save `.skse`.
- Skyrim SE / VR / Enderal: INIs, local saves, `.ess` with the 13-byte `TESV_SAVEGAME` magic. A trailing NUL is accepted only when the header size that follows it matches. Compression after the screenshot can be none, zlib, or LZ4. RGBA screenshot. Light plugins when `formVersion >= 78`. Enderal and VR share the SE parser and the `.skse` co-save.
- Fallout 4 / 4 VR: INIs, local saves, `FO4_SAVEGAME` (12 bytes), same shape as Skyrim without a compression field, RGBA. Light plugins when version is 15 and `formVersion >= 68`. Co-save `.f4se`.
- Fallout 3 / New Vegas: INIs, local saves, pipe-delimited `FO3SAVEGAME`. New Vegas has a 64-byte language field and a nickname. RGB screenshot. Plugin marker `0x15` (FO3) or `0x1B` (NV). Co-saves `.fose` and `.nvse`.
- Oblivion: `Oblivion.ini`, local saves, `TES4SAVEGAME`. Play time comes from `gameTicks`. Saves live in `My Games\Oblivion\Saves`. Co-save `.obse`.
- Starfield: INIs including the game-root `Starfield.ini`, local saves, `.sfs` as `BCPS` wrapping `SFS_SAVEGAME`. The header this crate reads has no screenshot. Extra plugin data depends on `formVersion`. Co-save `.sfse`.
- Oblivion Remastered: INI files under `Saved/Config`, Saves tab, no local-saves toggle. The body is GVAS and is not parsed. Character, level, location, and play time come from the file name (`Save <n>, Playing Time <H.M.S> - <character> - <location>, Level <n>`). Extension `.sav`. Autosaves that do not match that name are still listed.
- Cyberpunk, Stardew, and the other non-Bethesda games: no Saves tab and no profile INIs.

### Prior art

Written up in `ARCHITECTURE.md` under "Profile INI files and saves".

Mod Organizer 2 (`modorganizer-game_gamebryo` `gamebryolocalsavegames.cpp`, commit `6645c40`): local INIs default on. USVFS redirects `Documents\My Games\…\*.ini` at the profile copies, so MO2 does not copy them on each launch. Local saves default off. Turning them on writes `SLocalSavePath=__MO_Saves\` and maps that dummy directory onto `profiles/<name>/saves`. The previous value is stored in the profile's `savepath.ini`.

Vortex (wiki "Managing Save Games"; TanninOne on issues 3238, 3459, and 5226): a profile can have its own settings and saves. Deploy writes `SLocalSavePath=Saves\<profile id>\` into the game INI. `SkyrimCustom.ini` and `Fallout4Custom.ini` override the main INI. The change applies on deploy, not when the checkbox flips. In-game edits are not reliably copied back. Hearth has no virtual filesystem, so it copies files, save-backs on profile switch and Play, writes the key into Custom.ini as well as the main INI, and uses an absolute path under Hearth's data directory.

### Save format sources

Cited in `crates/hearth-saves/src/parse.rs` and `ARCHITECTURE.md`:

- UESP, *Skyrim Mod:Save File Format* and *Oblivion Mod:Save File Format*. Skyrim magic is `char[13]` `"TESV_SAVEGAME"` with no trailing NUL, so `headerSize` is at offset `0x0D`.
- Wrye Bash `Mopy/bash/bosh/save_headers.py` for Skyrim, Fallout 3/NV/4, Oblivion, Starfield `BCPS`, and Oblivion Remastered file names. The `u16` string length is a UTF-8 byte count, not UTF-16. Sharlikran's note on wrye-bash issue 330 reads the same 13 bytes.
- MO2 `gamebryosavegame.cpp` for that byte-count string.
- Nexus-Mods/StarfieldSaveTool `SFS.bt` for the `BCPS` zlib chunks.
- Fallout 4 follows the Skyrim header shape (`FO4_SAVEGAME`) with no compression field, matching Wrye's `Fallout4SaveHeader`.

Screenshot width or height above 8192, or a pixel buffer above 8_000_000 bytes, is rejected before allocation. A broken screenshot still returns the player fields.

## Verified

- `cargo test --workspace --offline` with `CARGO_TARGET_DIR=%LOCALAPPDATA%\hearth-build\target-grok-saves`: exit 0. `hearth-saves` 16 passed (includes the random-byte fuzz and constructed headers). `hearth-games` 44 passed (INI swap, crash windows, journal resume, `hide_local_save`). `hearth-core` includes `profile_flags_are_added_even_when_another_migration_raised_the_version`.
- `cargo clippy --workspace --all-targets --offline -- -D warnings`: exit 0.
- `npx svelte-check --threshold warning` in `app/`: 0 errors, 0 warnings. That run was before the screenshot `alt` change, which is a string only.
- `node tests/a11y/run.mjs`: 0 serious or critical axe findings on mods, games, downloads, welcome, and assistant across six themes. Keyboard walk passed, including Arrow Up wrapping to "Game INI files…" and then "Game settings".
- End-to-end, one quiet-port run against `%LOCALAPPDATA%\hearth-build\e2e-sandbox-grok-saves`, after the screenshot `alt`, the `profileId` page-function, and the INI disk wait were fixed:
  - `e2e`: all checks passed
  - `e2e-cyberpunk`: all checks passed (Saves tab stays hidden; no profile INIs)
  - `e2e-oblivion-remastered`: all checks passed (Saves tab shown; local saves off)
  - `e2e-collections`: all checks passed
  - `e2e-assistant`: all checks passed
  - `e2e-saves`: 33 checks passed, then the run died. See below.

An earlier run of the same five suites also passed, and `e2e-saves` failed three checks that those fixes addressed (empty `alt` so the thumbnail had no img role, a `waitForFunction` that closed over `profileId` in the page, and a save-button check that ran before the write landed). A run that started while another agent held the ports failed in a cascade. That was a port collision, not a product failure. Do not treat it as a regression.

## Partial, and what is left

`e2e-saves` did not finish. After "turning it off does not delete the profile copy", the test clicked the game-menu button again. That button toggles. The menu was still open from the separate-settings switch, so the click closed it, and the local-saves switch timed out at 30s. Not reached:

- `SLocalSavePath` written into `SkyrimCustom.ini` with a trailing backslash
- the profile save directory being created
- the Saves page showing "No saves for this profile yet."
- turning local saves off and removing the key
- the Recycle Bin confirmation and the save plus `.skse` leaving the folder

This commit presses Escape before opening the menu again (`tests/e2e/e2e-saves.mjs`). That fix has not been re-run. Re-run at least `powershell -File tests/e2e/run.ps1 e2e-saves` on free ports. If `trash::delete` fails headless, the toast will say the save could not be moved. Do not "fix" that with `fs::remove`.

Also still open:

- No pull request.
- Preview PNGs were taken from the mock (`HEARTH_PREVIEW=1`), not from the e2e app, before the `alt` text change. The pixels are the same.
- Starfield and Oblivion Remastered were not given their own e2e save fixtures. Unit fixtures cover their headers. Remastered metadata is the file name only.
- A second full `run.ps1` after the Escape fix is the remaining proof.

## Screenshots

Preview HTML from `tools/ui-preview/inline.mjs`, then Playwright:

- `%LOCALAPPDATA%\hearth-build\profiles-saves-preview\saves.html`
- `%LOCALAPPDATA%\hearth-build\profiles-saves-preview\saves.png`
- `%LOCALAPPDATA%\hearth-build\profiles-saves-preview\ini-editor.html`
- `%LOCALAPPDATA%\hearth-build\profiles-saves-preview\ini-editor.png`

The e2e shots from the run that reached the Saves page and the INI editor:

- `%LOCALAPPDATA%\hearth-build\e2e-sandbox-grok-saves\shots\saves-list.png`
- `%LOCALAPPDATA%\hearth-build\e2e-sandbox-grok-saves\shots\ini-editor.png`

## Known problems

- The local-saves half of `e2e-saves` has not passed in a run. The Escape fix is untested.
- Recycle Bin deletion is untested in e2e for the same reason.
- `lz4_flex` must stay on `default-features = false` with `safe-encode` and `safe-decode`. The default features pull `twox-hash`, which is not in the lockfile, and an offline build fails.
- Windows `rename` cannot replace an existing file. The INI swap uses `.hearth-tmp`, `.hearth-ready`, and `.hearth-prev`. Do not switch that to `Path::with_added_extension`.
- Another branch may also migrate the SQLite store. Keep using the idempotent column add. Do not bump `user_version` just for these two flags.

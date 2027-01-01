# Hearth Mod Manager: architecture

A fast, small desktop mod manager for Nexus Mods games, written in Rust with a
Tauri 2 shell and a Svelte UI. GPL-3.0-or-later. Vortex (`./vortex`, a local
reference clone, not part of the build) is read for behaviour, never copied
wholesale.

The Linux build supports Steam installs under Proton for Skyrim Special
Edition, Fallout 4, Cyberpunk 2077, Baldur's Gate 3, Monster Hunter Wilds,
Elden Ring, and Hogwarts Legacy. Hearth resolves profile data inside each
game's Proton prefix, preserves the case of existing game paths, and registers
`nxm://` through XDG. **Play through Steam** uses the game's configured
Steam launch options. Elden Ring's Mod Engine 2 and Seamless Co-op launchers
require a separate Steam-side setup under Proton.

On Linux the window follows the desktop (`app/src-tauri/src/desktop.rs`,
`app/src/lib/desktop.svelte.ts`). Under a tiling window manager (Hyprland,
Sway, i3, niri and others, found from their sockets or `XDG_CURRENT_DESKTOP`)
Hearth shows no window buttons and its top bar doesn't drag the window. On KDE
it uses KWin's title bar; elsewhere it keeps its own. Settings → Appearance →
Title bar overrides this. The **Match my desktop** theme, the Linux default,
reads `color-scheme` and `accent-color` from the XDG settings portal (KDE,
GNOME, and the GTK portal on wlroots and Hyprland desktops), follows
`SettingChanged` live, and adjusts the accent until it has 4.5:1 contrast on
every background of the theme in use.

The 24 themes are generated, not written by hand: `tools/themes/omarchy.mjs`
turns Omarchy's `colors.toml` palettes (copied with Omarchy's MIT license
into `tools/themes/omarchy/`) into Hearth's color tokens
(`app/src/themes.generated.css`, `app/src/lib/themes.generated.json`, the
default theme's tokens in `app/src/app.css`) and the website's copy
(`docs/assets/themes.css` and the picker in `docs/index.html`). It keeps
error, warning, success and info colors recognisable when a palette's own
slots aren't, and fails if any text color falls below 4.5:1 on any background
it can sit on; `omarchy.test.mjs` also fails when a generated file is out of
date. Theme ids from before the switch map to the closest new theme
(`theme.ts`).

Every launch opens with an intro (`app/src/lib/components/Intro.svelte`):
the HEARTH wordmark drawn by one of seven terminal text effects
(`app/src/lib/intro.ts`, the same effects as the website's
`docs/assets/intro.js`) in the theme's colors, for about three seconds while
the app loads underneath. A timer, not animation frames, ends it, so it also
ends in a window that isn't being painted. Any key or click skips it, and
that key or click goes no further. It doesn't play when the system asks for
reduced motion or when Settings → Appearance turns it off (`hearth.intro` in
localStorage). The e2e harness waits for it to finish before it drives the
app (`tests/e2e/desktop.mjs`).

See the [Linux port design](docs/linux-port.md) and
[Linux testing guide](docs/linux-testing.md) for the WebKitGTK suite and the
unsigned Ubuntu 22.04 test AppImage.

Supported games: **Skyrim Special Edition**, **Skyrim VR**, **Skyrim Classic /
Legendary Edition**, **Enderal Special Edition**, **Oblivion (classic)**,
**Fallout 3** (including GOTY), **Fallout 4**, **Fallout 4 VR**,
**Fallout: New Vegas**, and **Starfield** (family `bethesda`), **Baldur's Gate 3**
(family `baldurs_gate3`), **Stardew Valley** and **The Witcher 3**
(family `generic`), **The Sims 4** (family `sims4`),
**Cyberpunk 2077** (family `red_engine`), **The Elder Scrolls IV:
Oblivion Remastered** (family `oblivion_remastered`), **Kingdom Come:
Deliverance II** (family `kingdom_come`), **Monster Hunter Wilds**
(family `re_engine`), **Elden Ring** (family `elden_ring`), and **Hogwarts Legacy**
(family `hogwarts_legacy`).
Games are definitions in `hearth-games`; engine
families decide install rules, plugin handling and health checks.

## Principles

1. **The UI thread never touches disk or network.** All I/O happens in Rust on
   tokio tasks or `spawn_blocking`; the UI gets events. Tauri runs non-async
   commands on the main thread, so commands that copy files or wait on
   `profile_files_lock` are `async` and do their work in `blocking`.
2. **No whole-state blobs.** State lives in SQLite rows (`hearth-core::store`).
3. **Subsystem crates don't depend on each other.** Each depends only on
   `hearth-core`. The app (`app/src-tauri`) wires them together.
4. **Everything user-facing is `Serialize`** so it crosses to the UI as JSON.
5. **Long operations take a `ProgressSink`** (`hearth-core::progress`) and are
   cancellable where it matters.
6. **Errors are typed** (`thiserror`), never panics on user data.

## Layout

```
crates/
  hearth-core      shared types, SQLite store, paths, progress
  hearth-assistant Ask Hearth: AI services, skills and the tool loop
  hearth-games     game definitions + install detection
  hearth-nexus     Nexus API client, nxm:// links, SSO
  hearth-download  resumable download manager
  hearth-install   archive extraction, install heuristics, FOMOD
  hearth-deploy    hardlink deployment, conflicts, purge
  hearth-plugins   plugins.txt / load order / LOOT sort
  hearth-saves     Bethesda save headers and plugin gaps
  hearth-bg3       package metadata and modsettings.lsx
  hearth-collections collection.json parsing + install planning
  hearth-health    plain-language install/setup health checks
  hearth-redarchive RED archive file tables and Cyberpunk load order
app/
  (root)           Svelte 5 + Vite + Tailwind 4 UI
  src-tauri        Tauri 2 app: commands, events, wiring
tests/e2e          end-to-end tests driving the real app
```

Cargo uses its default target directory. For a checkout in a synced folder,
set `CARGO_TARGET_DIR` or use a local `.cargo/config.toml` to put build
output elsewhere.

## Crate contracts

Signatures below are the contract the app codes against. Crate owners may add
anything, but must keep these shapes (or report the change).

### hearth-games

```rust
pub fn builtin_games() -> Vec<GameDef>;                 // skyrimse, fallout4 at least
pub fn find_game(id: &GameId) -> Option<GameDef>;
pub struct DetectedInstall { pub game: GameId, pub path: PathBuf, pub store: GameStore }
pub fn detect_installs(defs: &[GameDef]) -> Vec<DetectedInstall>;   // never fails; logs
pub fn verify_install(def: &GameDef, path: &Path) -> bool;          // executable exists
pub fn launch(def: &GameDef, install: &Path, use_script_extender: bool) -> Result<u32, GameError>; // pid
```
Detection: Steam (registry `HKCU\Software\Valve\Steam\SteamPath` →
`steamapps/libraryfolders.vdf` → `appmanifest_<id>.acf` → `installdir`), GOG
(`HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\<id>` `path`), Epic
(`%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item` JSON,
`AppName`/`CatalogItemId` → `InstallLocation`), Xbox (best effort: `XboxGames`
folders / `ModifiableWindowsApps`). Reference:
`vortex/extensions/games/game-skyrimse`, `game-fallout4`,
`vortex/src/renderer/src/util/{Steam,GOG,EpicGamesLauncher}*`.

Games Hearth doesn't know can be set up on the player's PC, today only with
Ask Hearth:

```rust
pub fn installed_titles() -> Vec<InstalledTitle>;      // everything the stores installed, supported or not
pub fn probe_game(install: &Path) -> GameFindings;     // engine, programs, mod loaders, mod folders, anti-cheat
pub fn list_folder(install: &Path, folder: &str) -> Result<FolderListing, FolderProblem>;
pub fn custom_game(request: &SetupRequest, install: &Path, findings: &GameFindings, store_ids: StoreIds,
                   known: &[GameDef], replaces: Option<&GameId>) -> Result<GameDef, SetupProblem>;
pub fn is_custom(id: &GameId) -> bool;                 // "custom-<name>": no built-in game's id starts like that
```
The first three only read. `custom_game` checks a request against the real
folder and returns an ordinary `GameDef` (family `generic`), so everything after
that works as it does for any other game. A request names one of five layouts
(`ModLayout`: a mods folder, the game's own folders, BepInEx, MelonLoader, or
Unreal `.pak` files) and never writes install rules itself: `custom.rs` builds
them. The program has to exist and not be a crash reporter or an installer. Mod
folders have to be inside the game folder, not behind a link, and not a folder
for saves or personal files. `SetupProblem` says how to put a request right.

### hearth-nexus

```rust
pub struct NexusClient;  // reqwest; clones share one request-limit record (x-rl-* headers)
impl NexusClient {
  pub fn new(api_key: String, app_name: &str, app_version: &str) -> Self;
  pub async fn validate(&self) -> Result<User, NexusError>;  // name, user_id, is_premium, profile_url
  pub async fn mod_info(&self, domain: &str, mod_id: u64) -> Result<ModInfo, NexusError>;
  pub async fn mod_files(&self, domain: &str, mod_id: u64) -> Result<Vec<FileInfo>, NexusError>;
  pub async fn download_links(&self, domain: &str, mod_id: u64, file_id: u64,
                              key: Option<&NxmKey>) -> Result<Vec<DownloadLink>, NexusError>;
  pub async fn file_by_md5(&self, domain: &str, md5: &str) -> Result<Vec<Md5Match>, NexusError>;
  pub async fn rate_limits(&self) -> RateLimits;
  pub fn background(&self) -> NexusClient;      // a copy for requests nobody asked for
  pub fn paused_until(&self) -> Option<u64>;    // while the limit holds requests back
}
pub struct NxmLink { domain, mod_id, file_id, key: Option<NxmKey>, user_id: Option<u64> }
impl FromStr for NxmLink;  // nxm://skyrimspecialedition/mods/12604/files/35407?key=..&expires=..&user_id=..
pub fn register_nxm_handler(exe: &Path) -> Result<(), NexusError>; // HKCU\Software\Classes\nxm
pub mod sso { pub async fn login(app_slug: &str, open_url: impl Fn(&str)) -> Result<String /*api key*/, NexusError>; }
```
API v1 base `https://api.nexusmods.com/v1`. A personal API key is sent as
`apikey`. An OAuth login is sent as `Authorization: Bearer` on v1 and v2, and
a 401 refreshes the access token once. Free accounts can only download via
`nxm://` links (key + expires); premium can request links directly. SSO is
`wss://sso.nexusmods.com` and needs an app slug registered with Nexus.
API-key paste is the always-available fallback. Never impersonate Vortex's
slug or user agent.

Every copy of a client shares one record of the account's request limit
(`quota.rs`). After a response whose `x-rl-*` headers show both the daily and
the hourly allowance at zero, or a 429, the client holds back every request
until the hourly reset those headers give (at most 61 minutes; one minute for
a 429 without spent allowances). Each request made meanwhile fails at once with
`NexusError::RateLimited { retry_at }` and never reaches Nexus. Requests Hearth
makes without the player asking go through `background()`, a copy that also
stops while 500 or fewer requests are left for the day (`retry_at: None`), so
automatic work never takes what the player's own downloads need.

OAuth stays off until Nexus issues Hearth a client id (`HEARTH_NEXUS_CLIENT_ID`
at build time). Debug builds may set that variable for tests. The redirect to
register is `http://127.0.0.1:47391/callback` and the scope is `openid public`.
There is no client secret. Hearth does not use another app's client id.

Prior art for the login, not copied wholesale: Amethyst Mod Manager
(GPL-3.0, `src/Nexus/nexus_oauth.py`) showed PKCE, a loopback callback, token
refresh, and revocation. Hearth does not use Amethyst's client id, client
secret, or port 7890. The endpoints and scopes come from
`https://users.nexusmods.com/.well-known/openid-configuration`. The public-client
PKCE shape and the Bearer header come from
`https://modding.wiki/en/api/oauth2-guide`. Tokens live in Windows Credential
Manager under the user `nexus-oauth`, separate from `nexus-api-key`.

### hearth-download

```rust
pub struct DownloadManager;  // Clone (Arc inside)
impl DownloadManager {
  pub fn new(client: reqwest::Client, max_concurrent: usize) -> Self;
  pub fn enqueue(&self, req: DownloadRequest) -> DownloadId;   // url(s), dest dir, filename hint, meta json
  pub fn pause(&self, id: DownloadId); pub fn resume(&self, id: DownloadId); pub fn cancel(&self, id: DownloadId);
  pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<DownloadEvent>;
  pub fn list(&self) -> Vec<DownloadInfo>;
}
```
HTTP Range resume with a unique `.part` file per job, renamed on completion, filename from
`Content-Disposition` when present, falls back across mirror URLs, events
throttled to ~5/s per download, final MD5 computed for Nexus lookup.
Hearth appends only when `Content-Range` starts at the saved partial's length,
its end agrees with any `Content-Length`, and any reported total matches the
size already recorded for those bytes. The recorded size survives pause and
mirror fallback within the session. A range that fails these checks or a
partial longer than the recorded size starts again from byte zero.
Requests ask for `Accept-Encoding: identity`, so lengths and ranges count file
bytes. A `206` without `Content-Range` to a request without `Range` is read as
the whole file. A `206` with a range is used only when the full length is
known, from `Content-Range` or remembered from an earlier response. To a
request without `Range` it must cover the whole file. A plain request that
gets `bytes 0-1023/*` fails that mirror. A resume with no known total starts
again from byte zero.
Each download is capped at 128 GiB, matching the expanded mod archive limit.
Hearth checks declared lengths, existing partial files and each body write.
A mirror that exceeds the limit loses its partial file. The next mirror starts
with an empty partial.
Pause and Cancel take effect while a request waits for headers as well as
between body chunks. A paused transfer emits `Resumed` when it starts running
again, even if no response has arrived yet. A mirror that sends no headers or
no body bytes for 60 seconds counts as failed. The next mirror resumes from
the saved partial.
There is no total time limit. The app's client adds a 30-second connect
timeout.
`redirect_policy()` follows up to ten redirects like reqwest's default, but
refuses to continue over plain http once a chain has used https. The app's
download and collection-archive clients use it.

### hearth-install

```rust
pub fn extract(archive: &Path, dest: &Path, progress: ProgressSink, cancel: &AtomicBool) -> Result<(), InstallError>; // zip, 7z, rar
pub fn analyze(extracted: &Path, game: &GameDef) -> Result<Analysis, InstallError>;
pub enum Analysis {
  Fomod { config: fomod::ModuleConfig, base: PathBuf },
  Simple { plan: InstallPlan },          // data root found heuristically
  NeedsManual { tree: Vec<String> },     // UI lets the user pick the root
}
pub struct InstallPlan { pub files: Vec<PlannedFile>, pub target: DeployTarget }  // src abs → dst rel
pub fn plan_from_root(extracted: &Path, root: &Path, game: &GameDef) -> InstallPlan;
pub mod fomod {
  pub fn parse(base: &Path) -> Result<ModuleConfig, InstallError>;  // ModuleConfig.xml (+ info.xml), UTF-16/UTF-8/BOM tolerant
  pub struct FomodEnv { pub installed_files: HashSet<String>, pub active_plugins: HashSet<String>,
                        pub game_version: Option<String>, pub script_extender_version: Option<String> }
  pub fn visible_steps(cfg: &ModuleConfig, sel: &Selections, env: &FomodEnv) -> Vec<usize>;
  pub fn default_selections(cfg: &ModuleConfig, env: &FomodEnv) -> Selections;
  pub fn validate(cfg: &ModuleConfig, sel: &Selections, env: &FomodEnv) -> Vec<String>;  // same checks as resolve, visible steps only
  pub fn resolve(cfg: &ModuleConfig, base: &Path, sel: &Selections, env: &FomodEnv) -> Result<InstallPlan, InstallError>;
}
pub fn apply_plan(plan: &InstallPlan, staging_dir: &Path, progress: ProgressSink) -> Result<(), InstallError>;
```
RAR extraction uses the RAR4 and RAR5 readers from a static build of
[libarchive 3.8.11](https://github.com/libarchive/libarchive/releases/tag/v3.8.11).
Hearth removed the linked UnRAR library because its additional restriction
on producing RAR archives is incompatible with Hearth's GPL-3.0-or-later
distribution of the linked program. The source tarball is verified against
SHA-256 `900fe9fc7237c2b04f090f3c3648de8fe597525771f5035016537ce2d667d12b`.
The local Rust binding is GPL-3.0-or-later. CMake builds libarchive's read
core and RAR codecs without system compression packages. The linked
libarchive code is BSD-2-Clause, its internal PPMd is public domain, and
its internal BLAKE2 is used under CC0-1.0. The pinned source tarball also
retains BSD-3-Clause and 0BSD code excluded from Hearth's build, along with
the original file notices and upstream build tooling. The tooling includes
permissively licensed macros and GPL-2.0-or-later and GPL-3.0-or-later scripts
with exceptions. The historical advertising clause in the unused `shar.1`
manual falls under the [University of California's 1999 rescission](https://cgit.freebsd.org/doc/tree/website/content/en/copyright/license.adoc).

The RAR5 reader uses the stored-byte counter for stored members. It verifies
their checksums at the end of packed data, checks any declared unpacked size
and reports the actual end offset even when the unpacked size was unknown.
On Linux, the native RAR reader uses a thread-local UTF-8 locale to decode
Unicode filenames.

Only libarchive's explicit solid RAR4 error triggers the separate
[7-Zip 26.06 console program](https://github.com/ip7z/7zip/releases/tag/26.06).
Read and checksum errors fail immediately. The helper lists members first.
Every member must declare an unpacked size, and regular files must include a
CRC. Hearth checks the listed total and entry count before extraction and
rejects encrypted, split-volume, alternate-stream and unsafe entries.
The console emits member data in archive order over stdout. Hearth writes
each member through its own size and CRC checks and discards the staged tree
on missing or excess data. This enforces a hard output ceiling even for RAR4
VM filters that can write past the decoder's normal size clamp.
The helper has a 2 GiB process memory limit. Windows starts it suspended,
assigns it to a kill-on-close job, then resumes it. Windows also passes
`-sns-` to disable alternate streams. Linux applies `RLIMIT_AS` before exec.

Windows stages `7z.exe` and `7z.dll` from the official x64 MSI. Linux stages
`7zz` from the official x86-64 archive. The Windows installer and AppImage
include upstream `License.txt` and the full LGPL-2.1 text beside the helper.
The latter is `DOC/copying.txt` from the 7-Zip source archive. Builds verify
the official binary release hashes before staging. The AppImage packager
sets the bundled executable's ELF library search path. Windows releases
attach the official `7z2606-src.tar.xz` after checking its SHA-256
`a4e374c8f864f51df48c2cfd0e1413ec3b2ea030deae852d6a655402ebb61ac4`.

The 7z reader uses the Apache-2.0 `sevenz-rust2` 0.27.0 source in
`vendor/sevenz-rust2` (upstream commit `f4f532cc68d720235f2399a70af17e6ff704a682`).
Hearth adds an entry limit to the reader constructor so it checks `NumFiles`
before allocating typed file metadata. A shared 128 MiB allocation budget
covers parsed tables, indexes, bitmaps, and names across both header passes.
The parser checks the available wire bytes before reserving each table.
The independent 128 MiB header buffer and decoder memory limits still apply.
The Windows installer and AppImage include the crate's Apache-2.0 license.
The Linux AppImage test workflow uploads an archive of the built source
commit alongside the binary.

The provenance review of `rars` found an Apache-2.0 license, public-domain
PPMd, and a later clean-room rule. Its companion specifications previously
referenced 7-Zip's restricted RAR decoder, and the available history did not
establish independence for the decoder. Hearth uses only the repository's
small Apache-2.0 solid-RAR fixture as test data.
[Research history](https://github.com/bitplane/rar-research/commit/c8a280d28a466e13d05812a2415ab0359950c823)

FOMOD wizard rules. `validate` walks the steps with the same visibility rules
as `resolve`, so a hidden step's groups are never checked, even when the
wizard sends an empty answer for them. The app fills `game_version` from the
game executable's file version and `script_extender_version` from the
extender loader's (`GameDef::script_extender`), both read with
`hearth_core::file_version` (Windows only; `None` elsewhere). An unknown game
version counts as 0, so `gameDependency` holds only when it asks for version
0, as in Vortex's installer (unknown reads as 0.0.0.0). Script extender
conditions deliberately differ: an unknown version passes, and Hearth
compares only a version it actually read. Vortex fails them, but Hearth
hasn't confirmed that every extender loader carries a version resource, and
Linux can't read one, so failing would mark extender options unusable for
players who have the extender installed. An installer with no visible step (only required files, or
every step hidden) installs with its defaults without opening the wizard,
as Vortex does.

Data-root heuristics for Bethesda: the folder containing `*.esp|esm|esl|bsa|ba2`
or `meshes|textures|scripts|interface|sound|skse|f4se|...`; a `Data/` folder
means "root is parent". Script extender / ENB / `*.dll` loaders target
`GameRoot`. Reference: `vortex/src/renderer/src/extensions/installer_fomod_*`,
`mod_management/InstallManager.ts`, `extensions/common-interpreters`.

`inspect_mod` describes an unpacked mod without a game definition: its files,
the mod loader its DLLs were built for, and whether it is a loader itself or
has an installer. `read_mod_text` reads the start of one text file in it. Two
matchers in `hearth_core::install_rules` exist for custom games.
`UnwrappedFolder` is a `TopFolder` that also sees through one folder around the
whole archive. `Rest` takes every file no other rule did, except top-level
documentation.

### hearth-deploy

```rust
pub struct DeployMod { pub id: ModId, pub name: String, pub staging_dir: PathBuf, pub target: DeployTarget }
pub struct GeneratedFile { pub rel_path: PathBuf, pub target: DeployTarget, pub source: PathBuf }
pub struct DeployInput { pub game_root: PathBuf, pub mod_dir: PathBuf, pub mods: Vec<DeployMod>, /* low → high priority */
                         pub generated: Vec<GeneratedFile> }
pub fn plan(input: &DeployInput) -> Result<DeployPlan, DeployError>;   // winners, ConflictWinner list
impl DeployPlan { pub fn conflict_destinations(&self) -> impl Iterator<Item = (&ConflictWinner, PathBuf)>; }
    // each conflict with its winner's game-root-relative path, after redirects and pak-folder prefixes
pub fn deploy(plan: &DeployPlan, previous: Option<&Manifest>, backup_dir: &Path, progress: ProgressSink) -> Result<Manifest, DeployError>;
pub fn purge(manifest: &Manifest, backup_dir: &Path, progress: ProgressSink) -> Result<PurgeReport, DeployError>;
pub fn check_same_volume(a: &Path, b: &Path) -> bool;
pub fn has_pending(backup: &Path) -> bool;                    // an interrupted batch waits in pending.json
pub fn recover(game_root: &Path, backup_dir: &Path, progress: ProgressSink) -> Result<(), DeployError>; // finish it, plan nothing new
pub fn checkpoint(backup: &Path) -> Result<Option<Manifest>, DeployError>;
pub struct Manifest { /* serde; per file: rel path, target, mod id, size, file index/inode */ }
impl Manifest { pub fn owns(&self, game_relative: &Path) -> bool; } // a deployed, unedited mod file is there
```
Hardlinks by default, copy fallback across volumes, case-insensitive paths.
Incremental: only add/remove the diff vs `previous`. Never delete a file it
didn't create: verify a deployed file is still our link (same file index)
before removing; anything a user/game changed is left and reported. Original
game files that get overwritten are moved to `backup_dir` and restored on purge.
A restore recreates its folder (as an owned directory) when a game repair or
update deleted it. Replaying an older journal whose restore folder is gone
keeps the backup, and the next plan restores it.

Every copy the engine prepares (a mod file, a backup of an original, an
original to restore) is on disk before the journal names it, so after a
power cut recovery never publishes a half-written copy or removes an
original whose backup never landed. Windows copies flush one by one. Linux
copies don't, because flushing file by file crawls on SD cards and hard
drives: the engine flushes each filesystem that received copies once
(`syncfs`, which reports write errors from Linux 5.8) and shows "Saving
copies to disk" meanwhile.

Play takes the app's deploy lock and, when `has_pending` says a batch was
interrupted, runs `recover` only (never a fresh deploy, which would undo a
purge) before launching. If recovery fails, the game does not start and the
player sees what to do. Closing the window first runs a scheduled deploy and
waits for a running one ("Finishing deployment…"); if that deploy fails, the
window stays open once with an error, and a second close quits.
Parallel (rayon). Reference: `vortex/src/renderer/src/extensions/hardlink_activator`,
`mod_management/util/deploy*`.

`generated` files are applied after mod files, so they win their path, and
they are not reported as mod conflicts. Hearth uses this for Cyberpunk's
`archive/pc/mod/modlist.txt` and for Kingdom Come's `Mods/mod_order.txt`.
The source has to sit outside the game folder. Leaving the file out of the
next plan removes it when Hearth still owns it.

The app keeps the last plan's conflicts (counts and shared files, from every
deploy and from `refresh_conflicts` at startup) in memory. The
`mod_conflicts(mod_id)` command groups one mod's shared files by the other
mod, in list order, with whether this mod's copy wins, the total, and the
first 20 paths as `conflict_destinations` reports them. It reads nothing from
the game folder. The Mods list opens it from the Conflicts column.

### hearth-plugins

```rust
pub struct PluginEntry { pub name: String, pub active: bool, pub is_master: bool, pub is_light: bool, pub is_medium: bool,
                         pub masters: Vec<String>, pub missing_masters: Vec<String>, pub locked: bool /* implicitly active */,
                         pub unreadable: bool /* header unreadable; flags and masters unknown */ }
pub struct PluginManager;
impl PluginManager {
  pub fn new(game: &GameDef, install: &Path) -> Result<Self, PluginError>;
  pub fn load(&mut self) -> Result<Vec<PluginEntry>, PluginError>;
  pub fn set_order(&mut self, names: &[String]) -> Result<(), PluginError>;
  pub fn set_active(&mut self, name: &str, active: bool) -> Result<(), PluginError>;
  pub fn sort(&mut self, masterlist: Option<&Path>) -> Result<SortResult, PluginError>; // LOOT if available
}
impl PluginError { pub fn is_plugin_limit(&self) -> bool; pub fn is_file_access(&self) -> bool; }
```
Uses Ortham's `loadorder` and `esplugin` crates and sorts with `libloot`.
`load` resolves Wrye Bash's `.ghost` suffix read-only and never fails on one
plugin's header: that entry comes back with `unreadable` set.
For timestamp-based games, load-order writes update the durable deploy
manifest only for files whose contents and identity still match, so the next
deploy or purge recognizes files Hearth redated.
Each Bethesda profile stores plugin order and enabled flags in
`plugins.profile.<id>`. The owner of the live list is recorded in
`plugins.live_profile.<game>`. Under the deploy lock Hearth captures external
changes, restores the incoming list, and remembers disabled plugins even when
their files leave the game. Purge keeps profile choices and marks the game
with `deploy.removed.<game>` until the next successful deploy.

A deploy switches on new plugins unless the profile remembers them as off. Each failure
(plugin limit, read-only or locked `plugins.txt`, ...) comes back in
`DeploySummary.pluginFailures` with a plain-language reason, and its name is
kept per profile (`plugins.pending_activation.<profile>`) so the next deploy
tries again. A name is dropped once it succeeds, its plugin is no longer
deployed, or the player switches it on or off in Load order.
Reference: `vortex/src/renderer/src/extensions/gamebryo_plugin_management`.

### hearth-saves

Reads Bethesda save headers and says which of a save's plugins are missing or
turned off. It never panics on corrupt input: a bad file is one unreadable
row. The Windows app sends a confirmed delete through the Shell's
`ITransferSource::RecycleItem` method. This crate only
returns the paths. The save and its co-save must be regular files inside the
saves folder; a link is never followed, so a co-save link that points at
another save can't take that save with it.

```rust
pub enum SaveKind { SkyrimLe, SkyrimSe, Fallout4, Fallout3, FalloutNv, Oblivion, Starfield, OblivionRemastered }
pub fn inspect(kind: SaveKind, file_name: &str, bytes: &[u8]) -> SaveSummary;
pub fn list_saves(kind: SaveKind, dir: &Path) -> Vec<ListedSave>;
pub struct SaveCache; impl SaveCache { pub fn list(&mut self, kind: SaveKind, dir: &Path) -> Vec<ListedSave>; }
pub fn compare_plugins(save_plugins: &[String], known: &[KnownPlugin]) -> Vec<PluginGap>;
pub fn gap_sentence(count: usize) -> Option<String>; // "This save needs N mods you don't have enabled"
pub fn plugin_report(save_plugins: Option<&[String]>, known: &[KnownPlugin]) -> (Vec<PluginGap>, Option<String>);
pub fn recycle_save(saves_dir: &Path, save: &Path, kind: SaveKind, confirm: bool, delete: impl Fn(&Path) -> io::Result<()>) -> Result<(), SaveError>;
```

Skyrim `.ess` follows UESP's `TESV_SAVEGAME` layout (`char[13]`, header size
at `0x0D`). A 13-byte magic with a trailing NUL is accepted only when that
header size still matches. SE/VR/Enderal may be zlib or LZ4 after the
screenshot. Fallout 4 `.fos` is the same shape (`FO4_SAVEGAME`). Fallout 3
and New Vegas use the pipe-delimited `FO3SAVEGAME` header. Oblivion classic
is `TES4SAVEGAME`. Starfield `.sfs` is the `BCPS` / `SFS_SAVEGAME` header
from Wrye Bash and StarfieldSaveTool; the current header has no screenshot.
Oblivion Remastered saves are GVAS, so the readable fields come from the
file name. Plugin name lengths are byte counts, as in Wrye Bash
`save_headers.py` and MO2 `gamebryosavegame.cpp`. Screenshot dimensions are
capped before any buffer is allocated.

`SaveSummary::plugins` is `None` when the plugin table can't be read (a
broken screenshot, a table cut short, an unknown compression). That is not
the same as a save that needs no plugins: `plugin_report` then returns no
gaps and a sentence saying the check didn't run. Tables are read by their
counts, so a short table is `None`, never a shorter list. Light masters
(Skyrim SE form 78+, Fallout 4 form 68+) and Starfield's light (`u16` count)
and medium (`u32` count) masters from form 122, as in Wrye Bash's
`StarfieldSaveHeader`, join the same flat list. Compressed bodies are
decoded only as far as the plugin tables, like Wrye Bash's light header
reads: Skyrim SE zlib/LZ4 up to 4 MiB of table, Starfield `BCPS` chunk by
chunk until the table reads in full. A save is read in two steps: the first
2 MiB, which holds the plugin tables of most saves, and only when the tables
run past that, on to 16 MiB in all. So a larger save still lists its
plugins. `SaveCache`, which the app keeps for the Saves tab, reads a save
again only when its size or write time changes, reads up to four saves side
by side, and forgets saves that left the folder.

### hearth-collections

One-click install of Nexus Mods collections. Pure logic, no network or disk
writes except reading the extracted collection archive: the app drives
downloads/installs/deploys from the plan this crate produces.

```rust
pub fn parse_manifest(collection_json: &[u8]) -> Result<Manifest, CollectionError>; // collection.json
pub struct InstallPlan { pub phases: Vec<Phase> /* ascending; optional mods last */, pub mod_order: Vec<ModKey>,
                         pub plugin_order: Option<Vec<String>>, pub plugin_rules: Vec<PluginRule> }
pub fn plan(manifest: &Manifest, include_optional: &HashSet<ModKey>) -> Result<InstallPlan, CollectionError>;
pub struct Phase { pub index: u32, pub mods: Vec<PlannedMod> }
pub struct PlannedMod { pub key: ModKey, pub name: String, pub source: Source /* nexus{mod_id,file_id,md5,size} | bundle{path} | browse{url,instructions} | direct{url} | manual{..} */,
                        pub fomod_choices: Option<FomodChoices> /* by step/group/option NAME */, pub optional: bool,
                        pub hashes: Vec<FileHash>, pub instructions: Option<String> }
pub fn match_existing(plan: &InstallPlan, installed: &[InstalledModInfo]) -> Vec<(ModKey, ModId)>; // md5 / nexus file id / logicalFilename
pub fn order_mods(manifest: &Manifest, keys: &[ModKey]) -> Result<Vec<ModKey>, CollectionError>;  // from modRules before/after; cycles reported, not fatal
```
Flow (app): GraphQL `collectionRevision` → revision download link (premium:
direct; free: user clicks per mod on the site, each arriving as an `nxm://`
link matched to the plan by mod/file id) → extract archive → `parse_manifest` →
`plan` → per phase: download, install (FOMOD choices applied without UI;
`bundle` mods come from the archive's `bundled/` folder), deploy → apply mod
order and plugin order/rules. A Nexus download passes the version the
collection lists, so it needs two requests (download link and mod details)
instead of three; mod details stay because only they name the category. When
Nexus Mods' request limit holds a premium download back, the item waits and
the card says when downloads continue (`limitedUntil`). After three waits for
one mod the collection pauses with a message, and Resume picks up every mod
that hasn't installed. An archive whose layout needs the player to pick
the mod folder keeps its install session on the item, which waits with
**Choose folder** (`collection_root_choice`, `collection_install_with_root`)
and blocks its phase until the player installs or skips it. Closing the picker
keeps the item waiting. Skipping the item, or cancelling, pausing or failing
the collection, ends the session and removes its extraction folder. Reference: `vortex/src/renderer/src/extensions/collections/`.

**Installed collections** (`app/src-tauri/src/collections/installed.rs`). The
store keeps two records. `mod_collection_memberships` has one row per mod: the
collection revision that installed it and the version it tested.
`collection_mods` (`mod_id`, `slug`, `name`, `revision`) has every mod a
finished install used. The ordering step writes it, including mods that were
already installed and that another collection, or nothing, owns.

```rust
#[tauri::command] fn list_installed_collections() -> Vec<InstalledCollectionView>;
// key (slug, or "name:<name>" without one), name, revision, latestRevision, updateAvailable,
// onNexus, modIds, enabled (current profile), missing, remove, keep[{modId, name, reason}]
#[tauri::command] async fn collection_remove(key: String) -> RemoveModsResult;
```

`list_installed_collections` groups both tables by key for the active game. It
makes no network requests. `missing` counts entries of the collection's last
finished install session that aren't installed now. It is `None` once that
session has been pruned. `latestRevision` comes from the
`collection_latest_revisions` setting. The regular mod update check fills that
setting, when Hearth opens (see Automatic Nexus checks) and from **Check for updates**,
with one `collectionRevision` request per Nexus collection. Collections opened
from a file (`local-*` slugs) are skipped.

Each installed collection card shows the game's full name before its revision
and counts. **View mods** keeps that name in the Mods header. The interface
keeps the game ID with the list so changing games hides the previous cards
until the new list arrives.

`collection_remove` uninstalls `remove` through `remove_mod_batch`, so the
deploy engine updates the game folder. It keeps a mod that another collection
uses (from either table, or from a surviving session for installs older than
`collection_mods`). It also keeps a mod the collection only reused ("Installed
separately"). A kept mod that this collection installed gets the other
collection's membership. The collection's `collection_mods` rows are dropped
only when every removal succeeded. Removal is refused while the collection is
installing. **Update** previews the newer revision and installs it through
`collection_install`. That installs added or changed mods and reuses
unchanged ones. Mods the new revision dropped stay installed.

### Authoring (prior art)

Vortex's collections extension (the in-tree `extensions/collections` installer,
and the creator that ships as `Nexus-Mods/extension-collections`) writes one
`collection.json` at the archive root plus a top-level `bundled/` directory.
`collectionInstall.ts` requires that manifest and treats `bundled/` as files
that ship with the collection rather than as another mod. A collection archive
is a zip or 7z that 7-Zip can read. The manifest Hearth already parses is the
same document: `info` (name, author, description, `domainName`), `mods` (Nexus
`modId`/`fileId` or `source.type: "bundle"` with `fileExpression`, `optional`,
FOMOD `choices`, install notes), `modRules` (`before`/`after` on a logical file
name, Nexus repo id, md5, or file expression), and `plugins` (`name` plus
`enabled`) in load order.

Hearth's creator follows that layout. It exports a zip (not an upload) with a
deflated `collection.json` and `bundled/<fileExpression>` for mods that have
no Nexus file id. Bundles are the archives those mods were installed from,
already compressed, so they are stored as they are: deflating them again
took minutes for large ones and saved almost nothing. The picture stays beside the local revision history, not inside
the archive, so Vortex does not deploy it as a collection file. Saving again
bumps a local revision and keeps each zip. Uploading still needs Nexus's
Collections upload API and an approved application, so Hearth stops at "Save
collection file" and points at the website upload.

The author field starts blank and revisions retain only the author the user
chooses to enter. The manifest omits absent optional fields. Order rules use
exact Nexus file IDs and shared source and rule tags for bundled files. Bundle
names are unique on case-insensitive filesystems. Rules span optional entries
to the preceding required mod so skipping optional mods preserves the order.
The manifest records plugin sequence and enabled flags. Hearth runs LOOT and
then applies the enabled flags when importing. The synthetic export was
checked against Vortex's generated validator and reference matcher. A live
Vortex import and deployment, including plugin sequence, remains unverified.

### hearth-assistant

```rust
pub enum Preset { Anthropic, OpenAi, OpenCode, Ollama, OllamaCloud, Gemini, OpenRouter, LmStudio, Custom }
pub enum Wire { Messages, Responses, ChatCompletions }
impl Client {  // implements Provider
  pub fn new(preset: Preset, base: Option<&str>, key: Option<&str>) -> Result<Self, AssistantError>;
  pub async fn models(&self) -> Result<Vec<ModelOption>, AssistantError>;
}
pub fn system_prompt(game: Option<&str>) -> String;
pub fn skills() -> &'static [Skill];     // skills/<name>/SKILL.md, built in
pub fn tools() -> &'static [ToolSpec];   // sorted by name; `confirm` marks the ones that ask the player
pub async fn run_turn(client: &dyn Provider, model: &str, system: &str, messages: &mut Vec<Message>, tool_rounds: &mut u32,
                      host: &(dyn Fn(String, Value) -> ToolFuture + Send + Sync),
                      on_event: &mut (dyn FnMut(StreamPiece) + Send)) -> Result<RunOutcome, AssistantError>;
```
This crate knows the AI services and nothing about Hearth's data. The app runs
the tools and decides what a model gets to see.

`preset.rs` holds each service's address, and the check that keeps a key for one
company from being sent to another. A service speaks one of three formats, each
in its own module: Anthropic Messages, OpenAI Responses, or OpenAI Chat
Completions, which nearly everything else copies. `Client` follows no redirects,
uses no proxy for services on this PC, and accepts plain `http` only for this PC.
It retries a busy service twice and waits out a rate limit of up to a minute, but
only while nothing of the answer has been shown.

The tool loop runs read-only tools right away. When the model calls a tool marked
`confirm`, `run_turn` returns `NeedsConfirm` with the calls still open. After 20
rounds of tools it stops until the player writes again. Signatures and
encrypted reasoning go back to the model that wrote them, unchanged. `detach`
drops them when the model, the instructions or the tools change, so a chat can
move from one service to another.

**Skills** are guides the model opens when it needs them, written like other
agent skills: a `SKILL.md` with a name and a description in its front matter.
Only those two go into every request, and `read_skill` returns the rest.
`game-setup` covers games Hearth doesn't support, `fix-a-problem` covers crashes
and mods that do nothing. Tests check that a skill names only tools that exist and
that the setup guide covers every layout.

The instructions, tools and skills are the same bytes for every request about a
game, so services can cache them. What changes (the mod list, warnings, the time)
belongs in a tool result or the first message.

## App (`app/src-tauri`)

Owns `Store`, `NexusClient`, `DownloadManager`, and a job queue. Tauri commands
are thin; events: `progress`, `download`, `mods-changed`, `nxm`. Single-instance
plugin forwards `nxm://` argv to the running app. A link that arrives from
outside Hearth installs by itself only when its `user_id` is the signed-in
Nexus account's, the check Vortex makes. A link made for another account is
refused. One without a `user_id`, or while Hearth can't tell the account,
only downloads, and the player installs it from Downloads. Links the Browse
view captures come from nexusmods.com pages and install as before, unless
they name another account. Links leave Hearth for the system browser over
https only: an http link opens as its https address, and other schemes are
refused. The asset protocol has no static scope; an install allows its own
work folder for FOMOD option images and forbids it again at cleanup. A repeated manual install returns a duplicate session for the player to
replace, copy or cancel. Collection updates match their own bundled archives
and reuse identical staged files. Health results belong to one game and
shared warnings carry all affected mod IDs. Deploy runs automatically
(debounced) after enable/disable/reorder.

### Ask Hearth

Off until the player connects a service with their own key, or an app on their PC
such as Ollama. `assistant/connection.rs` keeps the choice in the
`assistant.connection` setting and each key in the keyring as
`<service>-api-key`. Nothing is sent before the player connects a service, and no
question before they press **Send**. Settings from Hearth 0.2.13 don't turn it
on, but a key saved back then is offered again.

**What the model can do** is the list in `hearth-assistant/src/tools.rs`. Tools
that look run by themselves. Anything that changes something, or needs a file or
folder from the player, goes through `Host::prepare`. That checks it and turns it
into a card plus an `Action`, both filled in from Hearth's own data. A change that
can't work goes back to the model as an error and never becomes a card. Saying yes
runs the saved `Action`, so nothing the model writes afterwards can change what
the player agreed to. Every change uses the same code as the matching button in
the interface. No tool runs programs, writes files, deletes mods or touches
saves.

A card counts only for the game, folder, profile and `assistant.scope` revision it
was made for. `expire_approvals` changes that revision when another game or profile
is opened, a profile is created or deleted, or a game's folder or setup changes.
The answer to a card is on disk before anything happens, so a crash can't lead to
doing it twice. **Stop** ends the model's turn, but a change that already started
finishes.

**What leaves the PC** goes through `assistant/privacy.rs`. It hides folders, the
account and PC name, email addresses, web addresses and saved keys, with the same
rules as problem reports. Links to Nexus Mods keep the game and the mod id. The
model never sees where anything is: games and mods it may look into have handles
(`game-1`, `mod-1`, or `open` for the open game). What was said to a model on this PC
isn't sent to a service somewhere else. The chat starts over for that service,
and the player is told.

There are no tools that read Nexus Mods for the model. Its terms don't allow
automated analysis of the site to generate information with AI. The model can
write a search button instead, which opens the Browse tab for the player.

Each game has its own chat in `assistant/<game>.json` under Hearth's data folder
(`_no-game.json` before the first game). **New chat** deletes it.

### Games set up with Ask Hearth

`assistant/setup.rs` finds the game, looks at its folder and at a mod the player
picks, and turns the model's suggestion into a card. The mod is unpacked into
`temp/assistant`, never installed, and removed with the chat or at the next start.
Before the player sees a card, Hearth builds the game definition with
`custom_game`, plans an install of that mod with the normal installer, and refuses
the setup if the mod needs another loader or nothing in it lands where the game
looks. `find_page` looks up the game's Nexus Mods page, only while automatic checks
are on and through the background client.

`custom_games.rs` stores approved setups in the `custom_games` setting.
`AppCtx::games` is the built-in list plus these. They show as **Experimental**. A
download link from a page Hearth doesn't know is matched to a setup without a page
by the game's name (`claim_page`), and remembered. One folder never belongs to two
games when one of them is a custom one (`folder_conflict`), because each would take
the other's mod files for changes to the game. When Hearth later supports a game
that was set up here, the setup keeps working. It is never converted, because its
mods were installed under other rules.

**Remove from Hearth** on the Games page (`remove_custom_game`) works once the game
has no mods and no deployed files, and leaves the game folder alone.

### Automatic Nexus checks

The `nexus_automatic_checks` setting (Settings, **Check for mod updates
automatically**; `automaticChecks` in the app state) covers every request
Hearth makes without being asked. It is on unless the player turns it off.
While it's on, the mod update check runs once when Hearth opens, if six hours
have passed since the last check of either kind; there is no timer while
Hearth stays open. The category backfill runs as described under Mod
categories. Both use the background client and stop quietly at the request
limit. While it's off, Hearth contacts Nexus Mods only for things the player
does: **Check for updates**, downloads, installs and collections.

### Mod update results

**Update** and **Update all** share one queue in `mod_updates.rs`.
`mod-update-progress` reports the game, mod, position, stage and active download
ID. The queue waits for the installer, including any choices the player needs
to make. A completed transfer alone never counts as an update. The replacement
reports the installed version and enabled state after committing the change.
Paused transfers can resume in Downloads. Failed updates restart from Mods so
the new download has an installer waiting for it. When a retry installs the
same Nexus file for the same game, Downloads groups earlier unsuccessful
attempts under Finished and identifies the later success.

`mod-update-finished` sends one summary for the whole run. Each item records
success, a failed download or installation, cancellation, or a skipped update
if the queue stopped early. When Nexus Mods' request limit holds a download
back, the queue waits (stage `limited`, with `resumesAt`) and asks again, up
to three times per mod. **Stop** (`stop_mod_updates`) ends the run during the
wait. A mod still held back after its waits fails and stops the run, so the
remaining updates stay available. Downloads the queue starts pass the version
the update check found, which saves the file-list request. `mod-updates-changed` still refreshes available
offers. The `mod_update_history` setting keeps the last ten completed runs
across games, with mod names, IDs, versions and outcomes. Detailed error text
is only sent to the open window. `mod_update_activity` restores this history
and current progress when the interface loads.

### Mod categories

`ensure_categories` backfills local mods to Uncategorized and leaves Nexus
mods with no category pending. The app caches the Nexus category list per game
for 24 hours and matches by Nexus ID, preserving user renames and rows that
disappear from the remote list. The backfill in `categories.rs` starts after
two seconds, runs every 15 minutes and also runs when the user connects Nexus,
but only while automatic checks are on, and through the background client.
A Nexus mod installed before Hearth had the game's category list still gets
its category whatever that setting: fetching the list is part of the install
(one request per game, one fetch at a time), and the mod is filed under the
category its details named, with no further lookup.
It reserves 20 requests against the tighter known quota and budgets one
request when both quotas are unknown. It rotates past record-level failures
and updates only rows that are still pending, so an assignment made during a
lookup survives. Install resolves the cached category before taking the store
lock for insertion because the mutex is non-reentrant.

### Embedded Nexus Mods browser

The Browse view hosts nexusmods.com in a native child webview (Tauri
`Window::add_child`, `unstable` feature) laid over a placeholder the UI
measures (`browser_show/set_bounds/hide/navigate/go`). The child webview's
`on_navigation` hook intercepts `nxm://` URLs (Mod Manager Download, collection
download buttons) and cancels the navigation, so downloads and collection
previews start in-app without any system protocol handler. Remote pages get no
IPC: capabilities target only the `main` webview. The interface calls the
dialog plugin's `open` and `save` directly, so the capability must grant
`dialog:allow-open` and `dialog:allow-save`; a test reads the imports and the
capability file to keep them in step. During a free-account
collection install the app navigates this browser to each pending mod's files
page and emits `browser-guide` so the UI shows "download N of M"; the captured
`nxm://` link is matched to the pending item by mod/file id. Native views draw
above HTML, so the UI hides the browser while a modal is open.

### Setup health scans

Automatic checks share one plugin inventory per scan. The desktop app
serializes scans, records the active profile and completion time, and exposes
progress and failure through `health_status`. A failed scan or IPC request
must never produce a healthy status. `rescan_health` also holds the deploy
lock and checks recorded destinations with `Manifest::audit`. It compares
identity, size and write time against the engine checkpoint without editing
files or following redirected parents. This is not a content hash. A purge
intentionally leaves no deployed files to verify.

Collection checks use the last known revision and the versions recorded
by the collection. Version differences are informational. A missing master
can offer Enable only for one unambiguous disabled provider. Before Play
and during full checks, `hearth_saves::latest` reads the most recently
modified regular save in the active profile for supported formats. The player
can review missing plugins or continue without changing the save.

### hearth-health

Plain-language health checks, run by the app after every install and every
deploy. Pure analysis: reads files, never modifies anything. Every issue says
what is wrong, why it matters, and (when possible) offers a one-click fix.

```rust
pub enum Severity { Info, Warning, Error }
pub struct Issue {
    pub code: String,            // stable id, e.g. "missing-master", "skse-version-mismatch"
    pub severity: Severity,
    pub title: String,           // short, user-facing: "SkyUI needs SKSE"
    pub detail: String,          // one or two sentences, no jargon without explanation
    pub mod_id: Option<ModId>,
    pub plugin: Option<String>,
    pub fix: Option<Fix>,
}
pub enum Fix { EnablePlugin { name: String }, EnableMod { mod_id: ModId }, SortPlugins, Redeploy,
               OpenNexusMod { domain: String, mod_id: u64, name: String }, OpenUrl { url: String } }

pub struct ModCheck<'a> { pub game: &'a GameDef, pub store: GameStore, pub my_games: Option<&'a Path>,
                          pub external_mods: Option<&'a Path>,
                          pub game_root: &'a Path, pub mod_id: ModId, pub mod_name: &'a str,
                          pub staging_dir: &'a Path, pub target: DeployTarget,
                          pub archive_md5: Option<&'a str>, pub expected_md5: Option<&'a str>,
                          pub available_plugins: &'a [String] /* every plugin in Data + enabled mods */ }
pub fn check_mod(input: &ModCheck) -> Vec<Issue>;

pub struct PluginState { pub name: String, pub active: bool, pub is_master: bool, pub is_light: bool, pub is_medium: bool,
                         pub masters: Vec<String>, pub missing_masters: Vec<String> }
pub struct SetupCheck<'a> { pub game: &'a GameDef, pub game_root: &'a Path, pub mod_dir: &'a Path, pub plugins: &'a [PluginState] }
pub fn check_setup(input: &SetupCheck) -> Vec<Issue>;
```
All types `Serialize` (camelCase not required; the app maps to DTOs).

### Fallout 3 and Game of the Year Edition

[Vortex's Fallout 3 extension](https://github.com/Nexus-Mods/Vortex/tree/master/extensions/games/game-fallout3)
looks for both Steam releases and defaults to the English subfolder on Epic and
Xbox. [LOOT](https://loot.github.io/docs/loot/stable/usage/initialisation.html)
also handles side-by-side localizations, and
[MO2](https://github.com/ModOrganizer2/modorganizer-game_bethesda/tree/master/src/games/fallout3)
models Fallout 3 as a Gamebryo game with profile-local activation. The
[Nexus Mods App](https://github.com/Nexus-Mods/NexusMods.App) has no Fallout 3
implementation to reuse. [An issue in Limo](https://github.com/limo-app/limo/issues/109)
documents what happens if a manager writes only the text list for a game that
orders plugins by file date. Hearth prefers English where the store installs
several copies, falls back to another valid localization, and uses libloadorder
to apply timestamps and the active-only `plugins.txt`. The game supports
`.esp` and `.esm`. Both releases use Nexus domain `fallout3`.

### Oblivion (classic)

[Vortex](https://github.com/Nexus-Mods/Vortex/tree/master/extensions/games/game-oblivion)
discovers Steam, GOG and Xbox, defaults to the English Xbox subfolder, and
can start its executable directly. [MO2's Oblivion instructions](https://github.com/ModOrganizer2/modorganizer/wiki/Running-Oblivion-OBSE-with-MO2)
need extra setup for its virtual filesystem. With deployed files, Hearth can
follow [xOBSE's instructions](https://github.com/llde/xOBSE) and use Oblivion
itself with the Steam loader, or `obse_loader.exe` for the standalone loader.
Hearth uses libloadorder for timestamps, `Plugins.txt`, and the portable INI
setting. As with Fallout 3, a text-only order is [insufficient](https://github.com/limo-app/limo/issues/109).
[SkyBSA's research](https://github.com/DavidJCobb/oblivion-SkyBSA) documents
why some loose texture replacements still need the framework. The Nexus Mods
App has no classic Oblivion implementation.

### Oblivion Remastered

The remaster runs Gamebryo gameplay alongside Unreal Engine 5. Hearth uses
Nexus domain `oblivionremastered`, Steam app ID `2623190`, and Xbox package
identity `BethesdaSoftworks.ProjectAltar` (Xbox store product `9NQR437K7PQH`).
For an Xbox app install, Hearth manages the content inside the outer
`XboxGames/<game>/Content` folder and prefers `gamelaunchhelper.exe`.
Steam can use the root `OblivionRemastered.exe`, the Win64 shipping
executable, or OBSE64 from the shipping executable's directory. Xbox uses
WinGDK and [OBSE64 upstream supports Steam](https://github.com/ianpatt/obse64).
See [Vortex's store definitions](https://github.com/Nexus-Mods/game-oblivionremastered/blob/main/src/common.ts),
[Steam](https://store.steampowered.com/app/2623190/), and
[the Xbox store](https://www.xbox.com/en-gb/games/store/the-elder-scrolls-iv-oblivion-remastered/9nqr437k7pqh).

Both PC releases load ESPs, ESMs and BSAs from
`OblivionRemastered/Content/Dev/ObvData/Data`. The game reads active plugin
names one per line from that directory's `Plugins.txt`. File order governs
loading, including for master-flagged plugins. Hearth keeps `Oblivion.esm`
first and active. The bundled libloadorder reads and writes the active list
in Windows-1252 and keeps a companion `loadorder.txt` with disabled entries.
Deploy activates newly installed plugins and purge removes references to
removed plugins. LOOT sorts by dependencies and draws metadata from the
shared `loot/oblivion` masterlist. See [LOOT's runtime tests](https://github.com/loot/loot/issues/2084),
[libloadorder's path and format handling](https://github.com/Ortham/libloadorder/blob/18.8.2/src/game_settings.rs),
and [LOOT's masterlist selection](https://github.com/loot/loot/blob/master/src/gui/state/game/game_settings.cpp).

[Vortex](https://github.com/Nexus-Mods/game-oblivionremastered/blob/main/README.md)
uses dedicated installers. Its README describes the global `mods.txt`,
while [the current extension](https://github.com/Nexus-Mods/game-oblivionremastered/blob/main/src/modsFile.ts)
edits UE4SS's global `Mods/mods.json`.
[MO2](https://github.com/ModOrganizer2/modorganizer-basic_games/wiki/Game:-Elder-Scrolls-IV:-Oblivion-Remastered)
virtualizes game files and offers separate plugin, pak, and UE4SS controls.
Its UE4SS guide describes extra loader setup for a virtual install. The
[Nexus Mods App](https://github.com/Nexus-Mods/NexusMods.App) has no remaster
implementation. Hearth splits mixed archives file by file and deploys
them physically. Unreal `.pak`, `.ucas`, and `.utoc` containers stay together
in `OblivionRemastered/Content/Paks/~mods`, with an explicit `LogicMods`
folder reserved for UE4SS Blueprints. UE4SS loads Lua and native modules
from `Binaries/<Win64|WinGDK>/ue4ss/Mods`. Hearth deploys a per-mod
`enabled.txt` where a packaged module has an entry point, and the UE4SS
distribution supplies its own bundled mod defaults. OBSE64 plugins use
`Binaries/Win64/OBSE/Plugins`. Hearth warns when a mod needs an absent
loader or when a non-stock pak sits outside the mod folders. See
[UE4SS's game-specific instructions](https://www.nexusmods.com/oblivionremastered/mods/32?tab=docs),
[UE4SS activation](https://github.com/UE4SS-RE/RE-UE4SS/blob/main/UE4SS/src/UE4SSProgram.cpp),
and [OBSE64's plugin discovery](https://github.com/ianpatt/obse64/blob/master/obse64/PluginManager.cpp).

[MagicLoader's guide](https://www.nexusmods.com/oblivionremastered/articles/266)
places mod JSON under `Data/MagicLoader`. Hearth recognizes that folder and
loose JSON with fields from [MagicLoader's schema](https://www.nexusmods.com/oblivionremastered/articles/270).
For the tool itself, use
[MagicLoader's launch instructions](https://www.nexusmods.com/oblivionremastered/articles/261).

### Starfield

[Vortex's Starfield extension](https://github.com/Nexus-Mods/game-starfield)
can link the Documents and game Data folders, and documents
[OneDrive problems with folder junctions](https://modding.wiki/en/vortex/users/starfield-folder-junction-issues).
[MO2](https://github.com/ModOrganizer2/modorganizer/releases/tag/v2.5.2)
virtualizes the two paths and recognizes small and medium masters since the
Creations update. The Nexus Mods App has no Starfield implementation.
[LOOT's Blueprint issue](https://github.com/loot/loot/issues/2198) records
that the game removes Blueprint entries from `plugins.txt`. Hearth deploys
into game Data, keeps the extra search path known to libloadorder, and warns
when loose assets need an INI setting. Libloadorder handles activation and
official Creations, and Hearth shows medium masters separately and leaves
Blueprint activation to the game. Since the Creations update the game supports
`plugins.txt` on its own. [SFSE](https://sfse.silverlock.org/) is Steam-only.

### Skyrim Legendary Edition

[Vortex](https://github.com/Nexus-Mods/Vortex/tree/master/extensions/games/game-skyrim)
uses the original Skyrim install and 32-bit SKSE. Legendary Edition is the
Steam game with its DLC, using the same executable and Skyrim Nexus domain.
[MO2](https://github.com/ModOrganizer2/modorganizer/releases?after=v2.4.2)
stopped creating `loadorder.txt` in its virtual profiles. For on-disk use,
[BOSS's format notes](https://github.com/boss-developers/boss/blob/master/Docs/BOSS%20API%20Readme.html)
describe keeping `loadorder.txt` and the active list in sync. [LOOT's
changelog](https://github.com/loot/loot/blob/master/docs/app/changelog.rst)
records a failure on Windows-1252 `loadorder.txt`. Hearth uses libloadorder
to read and write both files and selects this game's LOOT masterlist. The
Nexus Mods App's Skyrim implementation targets Special Edition. A classic
SKSE or SkyUI archive stays on the original Skyrim Nexus domain.

### Enderal Special Edition

[The Vortex extension](https://www.nexusmods.com/site/mods/218) covers the
standalone Steam game and a conversion installed over Skyrim SE. Hearth
supports standalone installs with independent plugin lists.
[MO2's GOG support issue](https://github.com/ModOrganizer2/modorganizer/issues/1878)
documents the separate `Enderal Special Edition GOG` settings folder.
[MO2's game plugin](https://github.com/ModOrganizer2/modorganizer-game_bethesda/tree/master/src/games/enderalse)
keeps the Enderal and SkyUI plugins active and exposes the bundled SKSE and
Enderal launchers. Hearth follows those choices and uses the [Enderal LOOT
masterlist](https://github.com/loot/enderal) with the Skyrim SE parser.
The Nexus Mods App has no Enderal implementation. A missing or incompatible
SKSE copy points users to the standalone Enderal distribution for repair.

### Baldur's Gate 3

[Vortex](https://github.com/Nexus-Mods/Vortex/tree/master/extensions/games/game-baldursgate3)
uses LSLib to inspect packages and supports the Patch 7 and Patch 8 variations
of `modsettings.lsx`. The [Nexus Mods App](https://github.com/Nexus-Mods/NexusMods.App/blob/main/docs/developers/games/0003-BaldursGate3.md)
reads the package index itself and reports dependencies from `meta.lsx`.
[BG3 Mod Manager](https://github.com/LaughingLeader/BG3ModManager) exports
to the Public profile and uses LSLib as well. Its
[load-order reset issue](https://github.com/LaughingLeader/BG3ModManager/issues/355)
shows how invalid UUIDs can clear the game's mod list. Hearth reads bounded
metadata from local PAKs, uses UUIDs as the load-order keys, and edits the
existing profile document so the campaign and externally installed entries
survive. PAKs go directly in LocalAppData's flat `Mods` directory, and
[Norbyte's extender](https://github.com/Norbyte/bg3se) goes in the game's
`bin` directory. The native package reader follows the file format documented
by [LSLib](https://github.com/Norbyte/lslib), which is MIT licensed. The Nexus
Mods App and Vortex are GPL-3.0. Hearth uses its own implementation.

The app deploys Mods and the game directory through separate manifests and
uses the package UUIDs to track which entries it enabled. `hearth-bg3` owns
the load-order contract. `Inventory::scan` reads local packages,
`LoadOrder::read` opens the Public profile, `set_active` and `set_order` edit
it, `sync` reconciles deployed UUIDs, and `save` replaces the profile file
atomically. An updated package keeps its UUID and position; `sync` copies its
current `Version64`, and its MD5 when `meta.lsx` has one, into the existing
entry, and the app runs `sync` on every deploy while it manages any package.
A package without module metadata can provide assets and appears
as always loaded. An unreadable or duplicate package gets a health issue.

### Stardew Valley

[Vortex](https://github.com/Nexus-Mods/Vortex/tree/master/extensions/games/game-stardewvalley)
installs SMAPI separately and locates mod folder roots by `manifest.json`.
The [Nexus Mods App](https://github.com/Nexus-Mods/NexusMods.App/blob/main/docs/developers/games/0001-StardewValley.md)
also checks manifests and explains the different Xbox setup. The
[SMAPI release notes](https://github.com/Pathoschild/SMAPI/blob/develop/docs/release-notes-archived.md)
describe bugs in older versions involving content pack dependencies and
duplicate bundled mods. Hearth flattens packaging wrappers while keeping
each manifest with its files, checks required dependencies and content-pack
frameworks, and launches the installed SMAPI when available. Users follow
the [SMAPI installer instructions](https://stardewvalleywiki.com/Modding:Installing_SMAPI_on_Windows)
for their store so SMAPI can configure the game and its bundled files.

### The Witcher 3

[MO2's basic game plugin](https://github.com/ModOrganizer2/modorganizer-basic_games/blob/master/games/game_witcher3.py)
maps mods to the Mods folder. [Vortex](https://github.com/Nexus-Mods/Vortex/tree/master/extensions/games/game-witcher3)
also handles paired Mods and DLC trees, supports DirectX 12-only releases, and
manages `mods.settings`. Its [troubleshooting guide](https://github.com/Nexus-Mods/Vortex/wiki/MODDINGWIKI-Users-GameGuides-Modding-The-Witcher-3-with-Vortex)
describes script merge and priority problems for manual mods. The Nexus Mods
App has no Witcher 3 implementation. Hearth keeps the names of folders under
`mods` and `dlc`, detects both game executables, and identifies potential
script conflicts so the user can resolve them with Script Merger. The game
or a separate tool manages script merges and explicit in-game priorities.

### The Sims 4

[EA's modding guide](https://help.ea.com/en/articles/the-sims/the-sims-4/how-to-install-mods-the-sims-4/)
places mods in the user’s Electronic Arts folder and enables them in Game
Options. [Vortex](https://github.com/Nexus-Mods/Vortex/tree/master/extensions/games/game-sims4)
accounts for localized folders and writes a dedicated `Resource.cfg` section.
Its [script depth issue](https://github.com/Nexus-Mods/Vortex/issues/4928)
shows why resource rules for packages cannot make deeper script files work.
[MO2's Sims plugin](https://github.com/ModOrganizer2/modorganizer-basic_games/blob/master/games/game_sims4.py)
limits scripts to one folder and packages to five under the default rules.
The Nexus Mods App has no Sims 4 implementation. Hearth uses the Windows
Documents known folder, deploys to Mods with a separate manifest, and shortens
overly deep paths. It checks the actual `Resource.cfg` and warns if game options
disable mods or scripts. It preserves the user's settings. Tray files, such as
lots and households, have their own game directory and are outside this support.

### Cyberpunk 2077 (`red_engine`)

`mod_dir` is `""`, so `DeployTarget::ModDir` means the game root. The installer
maps each mod type to its folder: loose `.archive`/`.xl` → `archive/pc/mod`,
CET (`init.lua`) → `bin/x64/plugins/cyber_engine_tweaks/mods/<mod>`, redscript
→ `r6/scripts/<mod>`, RED4ext DLLs → `red4ext/plugins/<mod>`, TweakXL →
`r6/tweaks/<mod>`, ASI → `bin/x64/plugins`; already-rooted layouts and REDmod
(`mods/<name>/info.json`) are kept. Anything ambiguous goes to the manual
folder picker, never a guess. `hearth-health` warns when a mod needs CET,
redscript, RED4ext, ArchiveXL or TweakXL; `ModCheck::other_enabled_staging`
counts frameworks installed in Hearth but not yet deployed.

#### Archive load order (prior art)

Cyberpunk loads `.archive` files from `archive/pc/mod`. When two archives
change the same resource, the one that loads first wins. With no
`modlist.txt`, that order is the file name in ASCII (`!` before letters,
`M` before `m`). Since patch 2.0 the game reads `archive/pc/mod/modlist.txt`
(one archive name per line) and loads those files first, in the listed
order. Sources: the [load-order guide](https://wiki.redmodding.org/cyberpunk-2077-modding/for-mod-users/users-modding-cyberpunk-2077/load-order)
(updated 10 Nov 2026) and Vortex's
[`load_order.archive.ts`](https://github.com/E1337Kat/cyberpunk2077_ext_redux/blob/main/src/load_order.archive.ts).

REDmods (`mods/<name>/`, enabled with the REDmod `-mod` list) load strictly
after every legacy archive, ASCII by folder name, so an archive always beats
a REDmod on the same resource
([REDmod usage](https://wiki.redmodding.org/cyberpunk-2077-modding/for-mod-users/users-modding-cyberpunk-2077/redmod/usage)).
ArchiveXL `.xl` files merge resources at runtime; they do not replace
`modlist.txt`, and a full file inside an `.archive` still follows archive
order ([ArchiveXL](https://github.com/psiberx/cp2077-archive-xl)). TweakXL's
`r6/tweaks` folder is last-file-wins and is not this page.

What the other tools do:

- The wiki tells people to rename archives (`!`, `0-`, …) and to delete
  `modlist.txt`, and says to let the mod manager handle order instead.
- Current Vortex (E1337Kat/cyberpunk2077_ext_redux) writes `modlist.txt`
  with Windows line endings and no trailing newline. The top of the list
  loads first and wins. A new archive is inserted at its alphabetical slot
  (`slotFor`), not stuck on the end. The file is removed when the order is
  already ASCII. Older Vortex builds only ordered REDmods.
- MO2's basic_games plugin also writes `modlist.txt`, but it reverses the
  list by default (`reverse_archive_load_order`, on since v2.5.3) so the
  bottom of the MO2 priority list wins, matching MO2's file conflicts.
  Several archives from one mod stay alphabetical. MO2 also passes a REDmod
  `-modlist`.
- The Nexus Mods App only orders REDmods (top wins) and states that archive
  mods overwrite REDmods. It does not write `modlist.txt`.

They disagree on three edges. The wiki discourages `modlist.txt`; Vortex and
MO2 rely on it. MO2's default winner is the last entry, Vortex's and the
game's is the first. Some modding guides say the later load wins; the game
and the wiki say the first does. A partial modlist's unlisted files are
inserted at alphabetical slots (Vortex), and a saved custom order is written
back as the full list.

Hearth follows the current Vortex rules, not MO2's reversal and not the
wiki's rename advice. Renaming would fight hardlinks and updates. The Load
order page lists deployed `archive/pc/mod/*.archive` files, grouped by the
mod that shipped them, top to bottom in the order the game loads them. The
first one wins. Dragging saves that order for the profile. Hearth writes
`modlist.txt` through deployment only when the saved order is not already
ASCII, and the next deploy drops the file when the order goes back. A
`modlist.txt` the user created or edited is kept like any other external
edit: deployment will not overwrite a file whose bytes changed, and purge
will not delete it. With no saved order, an on-disk `modlist.txt` is shown
but not rewritten. REDmod `-modlist` is out of scope; those mods still load
after every archive. Archives Hearth did not deploy stay in the list, labeled
as not from a Hearth mod. An archive that cannot be parsed is still listed,
without conflict counts.

Resource conflicts come from the archive file table (NameHash64), not from
paths. The header is `RDAR`, a version, and an index position; each file
record starts with the hash
([file formats](https://wiki.redmodding.org/cyberpunk-2077-modding/for-mod-creators-theory/files-and-what-they-do/file-formats),
[WolvenKit ArchiveWriter / ArchiveReader at 8.6](https://github.com/WolvenKit/WolvenKit/blob/8.6/WolvenKit.RED4.Archive/IO/ArchiveWriter.cs)).
The earlier archive wins a shared hash. The page says "overrides N files
from {mod}". The setup check warns once per pair of enabled mods.

Nexus `collection.json` has no archive load-order field. `plugins` is
Bethesda, and `modRules` are deploy priority (the last file on a path wins),
which is the opposite of in-archive order. Vortex's separate archive load
order is not that manifest. Hearth reads an optional `archiveLoadOrder`
array of archive file names when a manifest has one, and ignores the field
when it is absent so a collection cannot wipe an order the user set.

### Kingdom Come: Deliverance II (`kingdom_come`)

Retail mods live in `Mods/<modid>/` under the install. Each mod has
`mod.manifest` (`<modid>`, `<name>`, `<version>`) and usually `Data/*.pak`.
A pak is a zip (the official notes say stored, 0 compression) whose entry
paths mirror the game's data. Optional files are `mod.cfg`,
`Localization/`, and `Engine/`. The retail loader ignores other loose files
in the mod folder. With no `mod_order.txt`, Steam Workshop mods load first,
then folders under `Mods/` in alphabetical order. When the file exists it is
a whitelist: one id per line, `#` comments ignored, and anything not listed
does not load. The last listed mod wins a shared path. Sources: Warhorse's
modding notes as snapshotted in
[muyuanjin/kcd2-mod-docs](https://github.com/muyuanjin/kcd2-mod-docs)
(KM-A-56 and KM-A-3) and Vortex's KCD2 extension
([ChemGuy1611/ChemBoy1-Vortex-Games `game-kingdomcomedeliverance2`](https://github.com/ChemGuy1611/ChemBoy1-Vortex-Games/tree/main/game-kingdomcomedeliverance2),
extension 1.1.4).

Store ids Hearth detects: Steam app `1771300`, GOG product `1248083010`,
Epic catalog `278984b84235407d922da634b9d7d247`. The executable folder
depends on the store (`Bin/Win64MasterMasterSteamPGO`, `EpicPGO`, or
`GogPGO`, each with `KingdomCome.exe`). The Game Pass package
`DeepSilver.77536C3FE941` starts through `gamelaunchhelper.exe` and reads
mods from `Documents\kingdomcome_mods`. Hearth deploys into the install's
`Mods` folder and warns when the only executable it finds is the Game Pass
helper. Saves under `Saved Games\kingdomcome2` are out of scope.

`mod_dir` stays `Mods` so the games list can show it, but every install plan
uses `DeployTarget::GameRoot` with paths already prefixed by `Mods/`. A
`ModDir` plan would nest a second `Mods` folder. `user.cfg` is the game-root
file next to `system.cfg`, in the same plan. FOMOD selections go through the
same recognizer (`kingdom_come::plan_fomod`). Vortex's KCD2 mod path is
`<game>/Mods`, so a destination is usually `<folder>/...`; a leading `Mods/`
is accepted too. Manifests Hearth generates for FOMOD output are written to a
scratch folder. A shipped manifest whose `<modid>` needs normalizing is
rewritten in the install's extracted copy; the archive is not changed. A selection with loose
binaries is refused (`UnsupportedFomodLayout`).

Game Pass discovery needs the package identity from `appxmanifest.xml` (at
the package root or in `Content`). Every Game Pass title ships
`gamelaunchhelper.exe`, so without a manifest that file proves nothing.

What the other tools do:

- Vortex (ChemBoy1) installs a folder that contains `mod.manifest` as
  `Mods/<modid>/`, and generates a basic manifest when it sees `data`,
  `localization`, `engine`, or `mod.cfg` and no readable manifest. It
  overwrites a manifest it cannot parse. Its cfg installer copies `*.cfg`
  onto the game root; the last deploy wins and lines are not merged. Load
  order writes `Mods/mod_order.txt` with `\n`, no trailing newline, `id` for
  enabled and `#id` for disabled. New local and Workshop ids are appended,
  so they load later and win. Workshop manifests are read from
  `steamapps/workshop/content/1771300/<id>/mod.manifest`.
- No MO2 plugin for this game showed up. The Kingdom Come: Deliverance
  (the first game) plugin in `modorganizer-basic_games` uses a different
  layout (`bin/Win64/KingdomCome.exe`, Steam `379430`) and is not a source
  for this support. The Nexus Mods App has no KCD2 installer.
- Community notes disagree with the official "letters and underscore only"
  line and with Vortex's author notes that reject digits. A 2026
  r/kingdomcome write-up says `mod_order.txt` lines are lowercase letters,
  digits, and underscore, and that `<modid>` is used when both `<modid>` and
  `<name>` exist. Some guides say to delete `mod_order.txt` so everything
  loads alphabetically; keeping a manager-written whitelist hides Workshop
  mods that are not in the file. Guides also disagree on launch options:
  many Nexus pages ask for `-devmode +exec user.cfg`, while
  [KCD2-CFG-ECT](https://github.com/smo0ths/KCD2-CFG-ECT) treats `+exec user.cfg`
  as the switch that loads the file and `-devmode` as the console.

Hearth follows the retail whitelist and Vortex's "append new ids" rule, and
it lines that up with Hearth's own file priority (higher priority wins, and
the last line wins). It writes `Mods/mod_order.txt` through deployment
whenever a managed mod has an id. The file lists Workshop ids Hearth could
scan, then local folders it did not deploy, then managed mods from low
priority to high. A saved drag order keeps its sequence; new ids are
appended. Ids already in an existing file stay, including ones Hearth did
not scan, so the whitelist does not drop them. Disabled mods are left out.
Hearth does not write `#id` lines. An empty list omits the file so a deploy
removes one Hearth still owns, and purge restores the previous bytes.

Digits stay in mod ids (`mod2` and `mod1` must not collapse). A loose
`Data/*.pak` is wrapped into `Mods/<id>/` with a generated manifest, because
Vortex and the mod pages do that. A manifest that is present but has no
`<modid>` or `<name>` is not overwritten; the folder name is the fallback
and health says the file is broken. Dlls and a `bin/` tree outside `Data`
are a manual folder pick, not Vortex's copy-to-root guess. `user.cfg` is
deployed to the game root and is not also copied into the mod. Two of them
in one archive are a manual pick. Two enabled mods that each ship one are a
health warning: the higher-priority file replaces the whole file. Health
also names duplicate mod ids and paks that share an internal path (the mod
later in `mod_order.txt` wins). A `Localization/*.pak` only competes with
the same language's pak, so its paths are keyed by the pak's name too. It tells the player to add
`-devmode +exec user.cfg` when a mod page asks, and it does not edit store
launch options.

### Additional Windows game layouts

Monster Hunter: World, Red Dead Redemption 2 and Mount & Blade II: Bannerlord
use `GameFamily::Generic` and their own IDs. Each is marked Beta in
the Windows catalog. Linux keeps its existing Steam allowlist. See the
[game guide](docs/game-support.md) for supported archives and references.

`hearth-install::packages` routes automatic installs, folder picks and resolved
FOMOD plans through the same game rules. It strips up to 16 common wrappers
and checks paths, case-insensitive collisions and file/directory clashes.
An unknown layout needs a folder choice. A rejected wizard result returns
`UnsupportedFomodLayout`. Every accepted destination is relative to GameRoot.
Only the deploy engine publishes or removes those files.

`hearth-install::extras` names files that only describe a package, such as
readmes, web links, preview pictures and Fluffy Mod Manager's `modinfo.ini`.
These three games and Community definitions leave them out when they lie
outside the mod's own folders. A picture beside a loose script or DLL may be
part of that mod: Red Dead Redemption 2 installs it there, and a Community
definition asks for a folder choice.

`hearth-core::dependencies` orders required edges and keeps input priority
among available modules. `hearth-core::bannerlord` uses the workspace's
quick-xml parser with a 512 KiB limit per manifest, 48 levels, 256 dependencies
per module and 512 modules per launch. The app command `bannerlord_order`
reads the five base manifests and compares enabled staged modules against
the deployed ones. `hearth-games::bannerlord::lineup` puts those modules after
the ones Bannerlord's own launcher has turned on. It reads the launcher's
LauncherData.xml with an 8 MiB limit and finds the modules in the Modules
folder, then in the Steam Workshop folder of the same library. A module the
launcher hasn't listed starts only if the game turns it on by default, and
Native always starts. A module without its requirements stays out, unless an
enabled Hearth mod needs it: then the launch stops with `ModuleError::TurnedOff`
or `Missing`, and Health shows the same message. The returned `Lineup` holds the
module IDs, their display names and notes that name everything added from
outside Hearth or left off. `launch_game` accepts an expected game ID and optional
module order. It recalculates the Bannerlord order under the deploy lock and
requires an exact match before passing the calculated order as a single
argument to Bannerlord.exe. No launcher settings are written.
After purge, Play and health checks omit managed modules until deployment
restores them. The launcher's own modules and Workshop choices still apply.

`GameSupport` adds `community` and `beta` to `full` and `basic`. Players see
**Beta** because **Experimental** already marks games set up with Ask Hearth.
The reviewed [JSON catalog](crates/hearth-games/src/community.json) builds
Community definitions using built-in presets. Entries provide a Steam ID,
Nexus domain, name, executable and preset. Unreal presets can also specify a
validated relative project folder. Detection checks the executable and the
project’s Content/Paks directory. Steam launches go through the store.
If either game is a Community definition, the app rejects a second game
using the same installation root, including manually selected folders.
The `pak_root` flag selects Content/Paks directly instead of its `~mods`
subfolder. With `io_store`, the planner accepts standalone PAK files and
matching PAK/UCAS/UTOC sets. It groups by source folder and stem before
flattening, then applies the normal destination collision checks. UE4SS
markers resolve in the configured binary directory.
Unity games with two loaders use the archive folder to route DLLs. Missing
or conflicting loader folders cannot produce an automatic plan.
The app does not evaluate extension code or import runtime instructions. `hearth-health` checks the selected
framework markers. Community installers route manual choices and FOMOD files
through the same rule engine as ordinary archives.

Optional Epic, GOG and Xbox IDs come from the linked layout sources in
[Community games](docs/community-games.md). A shared Xbox launcher requires
the matching package identity. The Community WinGDK redirect runs before
deployment conflict resolution. Explicit Unity and RE Framework trees retain
their subdirectories. The installer refuses mixed loaders and unsupported
companions. LogicMods use the project's Paks folder on combined Unreal presets.

Community deployment verifies that every IoStore group of winners belongs
to one mod. Profile switches for priority filenames and UE4SS activation
default off for new profiles. Copies inherit both switches, but each profile
keeps its own compatibility result. Deleting a profile clears its switches
and result. Priority prefixes affect only ~mods and run after conflict
resolution. Activation uses independent temporary sources and journaled
generated files. Existing packaged and manual markers take precedence.

The setup scan reads version resources without executing loaders. It keeps
one local compatibility snapshot per game and profile. It compares enabled
mod IDs, versions, install times, priorities, loader markers and versions,
deployment options, purge state and readable executable version. Only the
summary is serialized for Setup health and Ask Hearth. Safe mode uses the
existing disabled-mod snapshot and deployment path.

### Monster Hunter Wilds (`re_engine`)

Wilds is an RE Engine game. `re_engine` is not CDPR's `red_engine`. The
retail game is `MonsterHunterWilds.exe` at the install root. Hearth detects
Steam app `2246340` and the Steam benchmark `3424520`, which uses the same
executable. A manually selected folder is accepted when it contains
`MonsterHunterWilds.exe`. Steam artwork uses `2246340`.

REFramework (`dinput8.dll` in the game folder) loads scripts from
`reframework/autorun`, plugins from `reframework/plugins`, and loose files
from `natives/` (the Steam segment in Loose File Loader is `natives/STM`).
Paks with any filename can be listed from `pak_mods/`. A file whose name is
already `re_chunk_000.pak.sub_000.pak.patch_<digits>.pak` is the form the
engine loads beside Capcom's chunks. Sources: the
[REFramework Nexus page](https://www.nexusmods.com/monsterhunterwilds/mods/93)
(mods/93, praydog; Vortex's `REF_PAGE_NO`),
[REFramework](https://github.com/praydog/REFramework),
[PR 1548](https://github.com/praydog/REFramework/pull/1548) (`pak_mods/`),
and [issue 1782](https://github.com/praydog/REFramework/issues/1782)
(2026-06-25: some builds list `pak_mods` paks and do not apply them).
Issue 1704 notes that too many paks in that folder can crash. Patch numbers
move with title updates (008, 009, 010, 016 have all been current). Hearth
does not renumber paks and does not delete official `re_chunk` files.

Vortex's Wilds extension (ChemBoy1 1.0.3, 2026-11-23,
[`game-monsterhunterwilds/index.js`](https://github.com/ChemGuy1611/ChemBoy1-Vortex-Games/blob/main/game-monsterhunterwilds/index.js))
disagrees with those paths. Installers, in order: Fluffy (`modmanager.exe`)
and REFramework (`dinput8.dll`) copy the directory that contains the marker
into the game folder; loose `.lua` whose listing has no `reframework` or
`autorun` entry is copied to `reframework/autorun`; root graphics dlls
(`nvngx_dlss.dll`, `dstoragecore.dll`, `dstorage.dll`,
`amd_fidelityfx_dx12.dll`, `amd_ags_x64.dll`) and `.exe` files go to the
game root; `.prt` presets go to `Games/MonsterHunterWilds/Presets`. The pak
installer is commented out. With `reZip` true, every other archive is
re-zipped into Fluffy's `Games/MonsterHunterWilds/Mods`, and Vortex tells
the player to enable it in Fluffy. Fluffy's Nexus page in that extension is
site/mods/818. The extension itself is site/mods/1149. Hearth does not run
Fluffy, does not write Fluffy's Mods or Presets folders, and does not
download REFramework or Fluffy.

Hearth deploys to the game folder REFramework reads, all as game-root paths:

- `dinput8.dll` at the game root, including when the zip wraps it in a folder.
- a `reframework/` tree, kept from that folder down, including runtime
  resources under `data/`.
- a `natives/` tree, including Fluffy's `modinfo.ini` layout. Package
  metadata, readmes, previews, and presets outside the payload are skipped.
- any other `.pak` to `pak_mods/<filename>`, so it cannot overwrite
  `re_chunk_000.pak`. A patch-shaped name stays at the game root under the
  name the mod shipped.
- the graphics dlls above, at the game root.

Loose `.lua` that is not already under `reframework/` uses Vortex's shared
directory rule and then `reframework/autorun`. Two files that would land on
the same path are a manual folder pick, as are `modmanager.exe`, a lone
unknown dll, a pak beside a config file, and an archive that is only
`modinfo.ini` or a `.prt`. FOMOD (`ModuleConfig.xml`) still opens the FOMOD
installer. Wilds, Elden Ring, and Hogwarts classify the wizard's selected
destination paths through the same routing used for simple archives.
There is no Wilds load-order file. Pak order is the
engine's patch number, and inventing one would collide with a title update.

Health warns when a mod (or the game folder) has `natives/`,
`reframework/autorun`, `reframework/plugins`, or `pak_mods/*.pak` and
`dinput8.dll` is absent, and links REFramework at mods/93. Another enabled
mod that ships `dinput8.dll` clears the per-mod warning. Loose `natives/`
files get an info that they depend on Loose File Loader, which has shown a
black screen (REFramework issues
[1545](https://github.com/praydog/REFramework/issues/1545) and
[1272](https://github.com/praydog/REFramework/issues/1272)); Hearth does not
parse `re2_fw_config.txt`. Pak mods get an info about the `pak_mods` hook
and issue 1782. A mod that ships a patch-shaped pak warns that the number
has to match the current title update. Paks are not opened; an unreadable
pak does not fail the check. Official chunk files are not flagged.
[PakNatives](https://www.nexusmods.com/monsterhunterwilds/mods/2061)
(mods/2061) is the community tool that builds a patch pak from `natives/`
at launch and tells the player to turn Loose File Loader off. Its config
is `pakNativesConfig.ini`. Hearth does not write that file.

Mod Organizer 2's `basic_games` plugin has no merged Wilds support. Pull
request [212](https://github.com/ModOrganizer2/modorganizer-basic_games/pull/212)
(March 2026) described `.pak`, `natives/`, and `reframework/` installs plus
renaming paks to safe patch names at launch; the author closed it by
deleting the branch. A later personal plugin is
[Nexus site/mods/1783](https://www.nexusmods.com/site/mods/1783). The Nexus
Mods App repository was archived on 20 February 2026 and has no Wilds
support (Monster Hunter World is still an open request,
[NexusMods.App issue 47](https://github.com/Nexus-Mods/NexusMods.App/issues/47)).

### Elden Ring (`elden_ring`)

Elden Ring's mod files are not a plugin list. Mod Engine 2
([soulsmods/ModEngine2](https://github.com/soulsmods/ModEngine2), archived
19 July 2024) reads `Game/modengine2/config_eldenring.toml`. It pushes
`extension.mod_loader.mods` into `hooked_file_roots` in array order, and
`find_override_file` returns the first root that contains the file, so the
first enabled entry wins
([archive_file_overrides.cpp](https://github.com/soulsmods/ModEngine2/blob/main/src/modengine/ext/mod_loader/archive_file_overrides.cpp)).
`loose_params` stays false. The config shipped with Mod Engine 2 says that
loader is not supported, and Hearth does not shell out to Smithbox to merge
`regulation.bin`.

The community Vortex extension
[Senjay-id/eldenring-vortex-extension](https://github.com/Senjay-id/eldenring-vortex-extension)
(tree `47631fca`, `src/common.ts`; its package.json declares GPLv3) is the layout reference. It is not a file
in the official Nexus-Mods/Vortex repository. Steam app id is `1245620`.
There is no separate Epic, GOG, or Xbox id for the PC retail game. The
extension's content folders are `action`, `asset`, `chr`, `cutscene`,
`event`, `expression`, `facegen`, `font`, `map`, `material`, `menu`,
`movie`, `msg`, `mtd`, `other`, `param`, `parts`, `sce_sys`, `script`,
`sfx`, `shader`, `sound`, and `sd`, plus the loose files `regulation.bin`,
`eboot.bin`, `eboot.elf`, `sce_discmap.plt`, and `sce_discmap_patch.plt`.
Hearth disagrees with that extension where the two installers would break
each other:

- Seamless Co-op (Nexus
  [mods/510](https://www.nexusmods.com/eldenring/mods/510), author Yui) stays
  extracted in `Game/`. The current release includes `ersc_launcher.exe`,
  `SeamlessCoop/ersc_settings.ini`, and `SeamlessCoop/ersc.dll`.
  Vortex can land Seamless at the install root
  instead of `Game/`. Hearth does not move those files into Mod Engine 2's
  `mod/` folder and does not copy `ersc.dll` away from `SeamlessCoop`. When
  both are installed, the generated config adds `../SeamlessCoop/ersc.dll`
  to `external_dlls` once and keeps every other DLL the player already listed.
- Mod Engine 2 itself is installed to `Game/modengine2/`. A single wrapper
  folder that directly contains `modengine2_launcher.exe` or
  `launchmod_eldenring.bat` is stripped. The config file shipped in that zip
  is skipped so it cannot replace the file Hearth writes. The official release's
  `modengine2/bin` and `modengine2/crashpad` subdirectories stay beside the
  launcher. Hearth does not download Mod Engine 2.
  The missing-loader fix opens
  [the GitHub releases page](https://github.com/soulsmods/ModEngine2/releases).
  Mod Engine 2 is not a Nexus mod id.
- `regulation.bin` and `parts/` (any content folder, case-insensitive) go to
  `Game/modengine2/mod/<mod id>/`. The content-folder name is canonicalized
  (`Parts` becomes `parts`) and `regulation.bin` is lowercased. The rest of
  the author's path is preserved. Hearth never deploys over
  `Game/regulation.bin` and never deploys or replaces
  `start_protected_game.exe`. An archive that contains
  `start_protected_game.exe` is left for the player to sort out.
- A DLL that is not Seamless and not `dinput8.dll` is placed beside the Mod
  Engine 2 launcher and listed in `external_dlls`, unless it is under a
  `mods/` folder. Vortex sends DLL-only mods to `game/mods`. Elden Mod Loader
  (Nexus [mods/117](https://www.nexusmods.com/eldenring/mods/117)) is a
  different loader: `Game/dinput8.dll` loads DLLs from `Game/mods/`. It does
  not merge `regulation.bin`. An archive that contains both `dinput8.dll` and
  the Mod Engine 2 launcher is not installed automatically. When both are
  already on disk, health warns that Elden Mod Loader is not used while Mod
  Engine 2 launches.
- Game DLLs that ship with the retail install (`amd_ags_x64.dll`,
  `bink2w64.dll`, `eossdk-win64-shipping.dll`, `oo2core_6_win64.dll`,
  `steam_api64.dll`) are not replaced. Inside a Mod Engine 2 package they
  stay next to the launcher and are not added to `external_dlls`.

On Windows, launching prefers `Game/modengine2/modengine2_launcher.exe` with
`-t er -c config_eldenring.toml --game-path <Game/eldenring.exe>` when that
launcher exists and the config or the mod folder has a file. Next in order
is a Seamless Co-op launcher with its matching DLL, including the legacy
`launch_elden_ring_seamlesscoop.exe` and `elden_ring_seamless_coop.dll` pair.
A recognized modded install without a usable launcher starts
`Game/eldenring.exe` directly. A vanilla install starts `start_protected_game.exe`.
Hearth leaves the launchers and Steam settings intact. On Linux, **Play
through Steam** opens the app's Steam URI. Use Steam launch options for
modded play under Proton and keep official matchmaking off when mods are
deployed. Engine DLLs that sit beside the Mod Engine 2 launcher are not
treated as installed mods.

Profile priority is higher-wins, so Hearth writes mod folders
`mod/<id>` with the highest priority first. That is the opposite of Kingdom
Come's last-line-wins file. A dragged order is stored at
`elden_ring.mod_order.<profile>`. Mods that are not in that list yet are
inserted at the front. The engine default `path = "mod"` is not a mod id.
Disabling or bulk-removing a mod removes its asset and external DLL entries.
A Mod Engine 2 install that contains only the launcher does not rewrite an
existing config. The deployment manifest backs up the original TOML and
purge restores it byte for byte.

Health uses a prominent error, not a warning, when modified files are
installed: official online play with Easy Anti-Cheat, starting
`start_protected_game.exe`, or copying a Seamless save back to a vanilla
`.sl2` can ban the account. Seamless's own launcher stays off the official
servers; Hearth still says that launching the protected game with those
files installed can ban you. The fix links Nexus
[mods/90](https://www.nexusmods.com/eldenring/mods/90), TechieW's
"Anti-cheat toggler and offline launcher". That mod does not make official
online play with mods safe. The same code is reported for the setup and for
each mod that deploys the files, so it stays visible. A config file alone,
or Mod Engine 2's own DLLs with an empty mod folder, does not raise it.
Asset and external DLL mods warn when `modengine2_launcher.exe` is missing.
A Seamless launcher with a missing DLL warns and links mods/510. File conflicts name
the mod records (`Cleavers overrides 1 file from Merchant`) and tell the
player to drag the loser above the winner. Hearth compares paths inside
each mod folder. It does not open `regulation.bin`.

Mod Organizer 2's `basic_games` plugin does not list Elden Ring. The Nexus
Mods App repository was archived on 20 February 2026 and has no Elden Ring
support.

### Hogwarts Legacy (`hogwarts_legacy`)

The retail executable Vortex requires is `HogwartsLegacy.exe` at the install
root (Steam app 990080, Epic catalog item
`fa4240e57a3c46b39f169041b7811293`). Hearth does not invent a GOG product id
or an Xbox package id. The engine is Unreal 4.27.2. Prior art is the official
Vortex extension
[Nexus-Mods/game-hogwartslegacy](https://github.com/Nexus-Mods/game-hogwartslegacy):
`src/common.ts`, `src/index.ts`, `src/modtypes/hogwarts-PAK-modtype.ts`, and
`src/installers/hogwarts-installer-bp-lua.ts`. The extension's
Nexus page is site/mods/520. The developer article is Nexus
[articles/132](https://www.nexusmods.com/hogwartslegacy/articles/132).
Mod Organizer 2's `basic_games` does not ship a Hogwarts plugin. The Nexus
Mods App repository was archived on 20 February 2026; Hearth does not claim
Hogwarts support there.

Asset archives deploy under `Phoenix/Content/Paks/~mods/<id>/`. Unreal does
not read a Hearth order file. Vortex makes the later mod win by prefixing the
folder (`AAA-`, `AAB-`, …, index 25 is `ABA`). Hearth keeps the stable folder
in the install plan, decides file conflicts there, then rewrites that one
path segment at deploy. `prefix_pak_folders` checks the rewritten plan for
collisions again, so a mod whose folder is already named like a prefixed one
stops the deploy instead of silently replacing the other mod's file. A dragged order is stored at
`hogwarts_legacy.mod_order.<profile>`, low priority first, and mods that are
not listed yet are appended so a new install wins. Disabling or bulk-removing
a pak compacts the remaining prefixes in the same deploy. LogicMods files
keep their filenames and do not appear in pak load order.

A `.lua` file, a logic marker (`ue4sslogicmod.info`, `.ue4sslogicmod`,
`.logicmod`), or a `LogicMods` path sends every pak in that archive to
`Phoenix/Content/Paks/LogicMods/<basename>`. That matches Vortex's blueprint
installer. Lua whose path contains `scripts` goes to
`Phoenix/Binaries/Win64/Mods/<folder>/`. An archive that already contains a
`ue4ss/` segment keeps `Phoenix/Binaries/Win64/ue4ss/<rest>`. Hearth does not
relocate the 2023 `Win64/Mods` layout into `ue4ss/`, or the reverse. The live
injector `dwmapi.dll` always lands in `Phoenix/Binaries/Win64`. RE-UE4SS is
Nexus [mods/942](https://www.nexusmods.com/hogwartslegacy/mods/942) (Narknon).
Hearth does not download it. Asset paks in `~mods` do not warn about a
missing injector. LogicMods and lua mods do.

`Mods.txt` is written at `Phoenix/Binaries/Win64/Mods/Mods.txt` only while an
enabled mod contributes a lua folder, and also beside `ue4ss/Mods` when a lua
mod landed there. Built-in lines such as `CheatManagerEnablerMod` stay.
`Shared` is not added as a user mod. `Keybinds` stays last. The header says
the file does not decide which pak wins. A non-framework `mods.txt` is not
deployed over that file. When the lua mods are gone, Hearth stops generating
the file so the framework's own copy can return. Purge restores any original
player-owned `Mods.txt` byte for byte. `enabled.txt` is skipped.

A `.bk2` under a `Movies` folder deploys to `Phoenix/Content/Movies/<rest>`.
A loose `.bk2` is a manual install: Vortex searches the game's movie tree,
and analyze() has no game root. `HogwartsLegacy.exe`,
`EOSSDK-Win64-Shipping.dll`, `steam_api64.dll`, unknown executables, and
unknown root DLLs are manual installs.

Health names the later mod (`Robes overrides 1 file from Lanterns`) and tells
the player to drag the loser below the winner. It compares relative paths
inside each `~mods` folder and does not open the paks.

## Profile INI files and saves

Bethesda games (and Oblivion Remastered) can keep a copy of their INI files
per profile. The toggle is off until the user turns on "Use separate game
settings for this profile". Hearth has no virtual filesystem, so the swap is
a real copy. The first time it runs, the live files are backed up under
`game-settings/<game>/originals` and that backup is never overwritten.
Whenever a profile takes over while no profile owns the live files, those
files are the shared settings, so Hearth also copies them to
`game-settings/<game>/shared`. Edits made to the shared settings since the
first enable, by the player or the game, are what comes back later.
Profile copies live in `game-settings/<game>/profiles/<id>`. Switching
profile or pressing Play writes the files that are live now back to the
profile that owns them, then installs the destination profile. Turning the
toggle off, or switching to a profile without it, does that save-back and
then restores the latest shared copy (the originals until there is one). A
profile that turns the toggle on while another profile owns the live files
starts from that copy too. Each replacement syncs a temp file in the same
directory and renames it over the destination. `state.json` records the
current phase so an interrupted swap can replay it. Hearth keeps any live INI
that matches neither the incoming file, the saved outgoing copy, nor a backup
of the shared files under `game-settings/<game>/kept` before replacing it. On
Windows Hearth checks that the game and its script extender have closed
before changing the INIs.

"Keep this profile's saves in their own folder" writes `SLocalSavePath` to
an absolute path with a trailing backslash,
`saves/<game>/<profile>/` under Hearth's data directory. The key is written
into every INI that can win for that game, including `SkyrimCustom.ini` (and
the Fallout, Enderal, and Starfield equivalents), because a Custom.ini
overrides the main INI. Hearth records each affected file before applying
the override. It restores that file when the override comes off and keeps
unrelated edits made while the override was in use. It removes an unchanged
override file that it created. Oblivion Remastered has no such key, so the
toggle is hidden. Starfield from the Xbox app keeps its saves in the app's
own storage (`Packages\…\SystemAppData\wgs`), which the key can't move, so
the toggle is hidden for that install too; an override that an earlier build
wrote there comes off at the next profile switch or Play, and the Saves tab
lists the normal folder. The desktop harness sets `HEARTH_DOCUMENTS_DIR` on every
launch and restart and skips store install discovery.

Oblivion Remastered keeps its INIs in `Documents\My Games\Oblivion
Remastered\Saved\Config\Windows` (`WinGDK` for the Xbox app) and its saves in
`Saved\SaveGames` beside them, like
[Vortex's game settings support](https://github.com/Nexus-Mods/Vortex/blob/master/extensions/local-gamesettings/src/util/gameSupport.ts).
Builds up to 0.2.19 used `Saved` inside the install instead, which the game
never reads. A `state.json` recorded with that layout is migrated rather than
refused: Hearth sets the backup of the install folder aside under
`game-settings/oblivionremastered/install-folder-layout-*`, drops the
"file was absent" markers that described it, keeps profile copies with
contents, and marks no profile as live. The next profile switch or Play backs
up the real Documents files and installs the profile's copies. Files left in
the install folder stay where they are.

Starfield also reads a `Starfield.ini` in the game folder, so the swap includes
it (shown as "Starfield.ini (game folder)"). This is the one INI outside
Documents and an exception to game folders changing only through the deploy
engine. To keep that exception small, the save folder setting goes only into
the Documents files (`StarfieldCustom.ini` wins, and Hearth creates it when
missing). The key that builds up to 0.2.19 also wrote into the game-folder
file is taken back the next time the settings are touched, only where it
still has Hearth's value. The app passes in the deploy manifest
(`Manifest::owns`), and the editor and the swap refuse to change the
game-folder file while a deployed mod owns it.

Below the Documents game folder, INI names, `Saves` and a relative
`SLocalSavePath` resolve with `hearth_core::paths::game_path`, so under Proton
an existing `skyrimcustom.ini` is edited instead of a second file being
created. The recorded layout keeps the catalog spelling.

Copying a profile copies its two INI and save settings flags and its stored
INIs, including live edits if the source owns the live files. Hearth strips
its save path override from the copied INIs. A copy with local saves enabled
starts with a new empty save folder, and selecting it writes its own
`SLocalSavePath`. Deleting a profile switches to the next profile's INIs
or the shared settings if the deleted profile owns the live files. Hearth
then removes that profile's INI copies and save path bookkeeping. Any saves
and co-saves under `saves/<game>/<id>` stay there. Profile IDs are never reused.

The Saves tab reads metadata and plugin requirements through `hearth-saves`.
When a save's plugin list can't be read, the row says so instead of showing
no missing mods. Oblivion Remastered metadata comes from the save filename,
and its plugin list is never read, so its rows always carry that sentence. Back up copies a
save and its co-save into `backups/<game>/saves`. Deleting an individual save
uses the Recycle Bin on Windows and the system trash elsewhere. The save goes
first; if it can't move, nothing has moved and the delete fails. If only the
co-save can't move, the save is already gone, so the Saves tab drops the row
and names the co-save that stayed in the saves folder.

**Mod Organizer 2.** Local INIs are on by default for a new profile. The
profile directory holds the authoritative ini files, and USVFS redirects
`Documents\My Games\…\*.ini` at those copies, so MO2 does not copy them on
each launch. Local saves are off by default. Turning them on writes
`[General] SLocalSavePath=__MO_Saves\` and maps that dummy directory, through
USVFS, onto `profiles/<name>/saves`. The previous `SLocalSavePath` is stored
in the profile's `savepath.ini` and restored when local saves are turned off
(`modorganizer-game_gamebryo` `gamebryolocalsavegames.cpp`, commit
`6645c40`).

**Vortex.** A new profile can enable profile-specific game settings and
profile-specific saves. The save folder is a subdirectory of the normal
Saves directory. Deploy writes `SLocalSavePath=Saves\<profile id>\` into the
game INI (TanninOne, Vortex issues 3238 and 3459). `SkyrimCustom.ini` and
`Fallout4Custom.ini` override the main INI, so a key left only in the main
file is ignored. The change is applied on deploy, not the moment the
checkbox changes (Vortex wiki, "Managing Save Games"). Profile INI copies
live with the profile and are written into Documents while that profile is
active. In-game edits are not reliably copied back into the profile file
(Vortex issue 5226). Hearth therefore saves the live files back on profile
switch and on Play, and it writes `SLocalSavePath` into the Custom.ini as
well as the main ini.

## How the app runs things

- **Installs** extract next to the staging folder (same volume, so staging is
  a hardlink pass), then: simple → staged; FOMOD → wizard (or, for
  collections, the author's choices mapped by name); unclear → folder picker.
  When the mod name was only guessed from the file name, FOMOD info wins.
- **Downloads** (`app/src-tauri/src/downloads.rs`) record the game they're
  for when they start. Skyrim VR and Fallout 4 VR share their flat editions'
  Nexus domains, so the domain alone doesn't decide. A collection's files go
  to the collection's game. Otherwise the active game wins if it uses the
  domain, then the only set-up game that does. If several are set up and none
  is active, the first in the supported-games list is recorded as a guess,
  which either edition may install. Installing a download into any other game
  is refused with a message naming the right one, and each Downloads row shows
  its game. Collection previews pick their game the same way. Automatic
  installs remember the active profile and wait for a manual install if it
  changed. A finished download records its archive's identity, size and
  write time (`hearth_deploy::file_stamp`). "Clear installed" deletes an
  archive only while that stamp still matches. Large archives from older
  records that have no stamp can't be confirmed under the downloads lock, so
  Clear keeps both the file and its entry and says how many it kept. Remove
  on such an entry hashes the file on a worker thread. It deletes the file
  only if the recorded MD5 matches and the file didn't change during the
  check. Otherwise it removes the entry, leaves the file, and tells the
  player where it is. Before a collection reuses a finished
  download, Hearth checks its size and hashes it again on a worker thread.
  Downloads a closed session left unfinished are marked interrupted at
  startup. They can't continue (links expire), so Retry starts a new job. When
  Retry, Remove or Clear forgets such a record and no job of this session owns
  it, its `.hearth-<16 alphanumerics>.part` file is deleted, but only when no
  other record names it, the name matches, and it sits directly in the game's
  download folder with no link or junction in the way.
  If it changed, Hearth downloads it again.
- **Health**: per-mod checks run after each install; after every deploy the
  setup check runs and per-mod checks re-run for enabled mods, so framework
  warnings clear or appear as mods change. Per-mod results are stamped, so an
  install check or removal that lands while a recheck runs is not overwritten. Issues are de-duplicated per plugin
  and fixes are applied by issue id (`health_fix`).
- **Collections** (`app/src-tauri/src/collections.rs`): preview downloads and
  parses the collection archive; install walks phases (optional mods last).
  Premium downloads start automatically; free accounts are guided to each
  file's page in the Browse tab and the resulting `nxm://` link is claimed by
  the waiting item. Each phase deploys before the next; finally the author's
  mod order is applied (after the user's own mods), LOOT sorts, and the
  author's plugin on/off choices are applied. For Cyberpunk, an optional
  `archiveLoadOrder` on the manifest is saved before that deploy so
  `modlist.txt` is written with it; collections that omit the field leave
  the current archive order alone. `plugins` and `modRules` are not archive
  order. Atomic checkpoints under app
  data restore interrupted installs as paused. On resume, the driver checks
  staging, reuses completed downloads and rebuilds the extracted collection
  archive when needed. Cancelling a session signals bundled and downloaded mod
  extraction, including the RAR helper. It also stops container downloads
  and extraction during resume. Hearth checks the signal before publishing
  a rebuilt cache, selecting the resumed game, staging, or recording a mod.
  Recent terminal sessions remain available as history.
- **Secrets**: the Nexus API key (`nexus-api-key`), keys for AI services
  (`<service>-api-key`) and, once a client id is configured, the OAuth access
  and refresh tokens (`nexus-oauth`) live in
  Windows Credential Manager (`keyring`), never in the database. Logout
  first ends the session for every copy of the client, waiting for a refresh
  already in flight so it can't store tokens afterwards. It then revokes the
  refresh token when the revocation endpoint is available, and deletes both
  entries. If a deletion fails, the user is told, not shown a clean sign-out.
  `end_session` applies to API keys too and is shared by every copy of the
  client, so background scans stop. Requests caught mid-flight, including a
  delayed retry after a 401, fail with `SignedOut`, which never prompts a new
  login.
- **Account changes happen one at a time.** Sign-in commits, sign-out, a new
  API key and the startup account check all hold `NexusState::account`.
  Sign-out and a new key bump a generation counter, and a browser login that
  started under an older generation is revoked instead of committed. A login
  saves refreshed tokens only once it is the current account. Expiry and the
  cached user change only when the error or answer came from the current
  login (`same_session`, `login_expired`). Switching to an API key fails
  loudly if the old OAuth entry can't be deleted, because startup would
  prefer it. If writing a replacement API key fails, Hearth removes the
  previous saved key and reports any cleanup failure. A failed OAuth cleanup
  also clears the previous API key and reports each failure. Problem reports reduce
  every web address to its host. Closing brackets inside a URL span are
  redacted along with the rest of the path and query. Old download history is
  cleaned the same way on load.
- **Where credentials go**: the API client checks every request against the
  origin it was built with before attaching the `apikey` header or the
  `Authorization: Bearer` token. Neither is a client default header, and
  redirects are followed only within that origin. A collection's absolute
  download link is accepted only on the API origin. Downloads from the CDN use
  `hearth-download`'s client, which carries no credentials. A failed mirror is
  logged and saved by host only, because a signed CDN URL works for anyone
  until it expires. `HEARTH_NEXUS_API_BASE`, `HEARTH_ASSISTANT_API_BASE`,
  `HEARTH_KEYRING_SERVICE`, the
  OAuth issuer override and `HEARTH_E2E_FIXTURE` exist only in debug builds,
  so in a release build nothing in the environment can redirect a saved
  login. A release build started with `HEARTH_E2E_FIXTURE` set prints why and
  exits with code 2 on every platform, rather than run a test against the
  real keyring and API.

## Testing

### CI

GitHub Actions (`.github/workflows/ci.yml`) runs on every push and on pull
requests to `main`, on `windows-latest`. The check job runs `cargo clippy
--workspace --all-targets -- -D warnings`, `cargo test --workspace`, `npm ci`,
`npx svelte-check --threshold warning` and `npm run build` in `app/`, the
Vortex import tool tests (`node --test tools/vortex-import/scan.test.mjs`),
the accessibility check (`tests/a11y/run.mjs`: the preview UI in headless
Chromium with axe-core, no desktop app and no network), and
`tools/check-privacy.ps1`. A separate Linux job runs Clippy, the tests and
the WebKitGTK desktop suite.

`cargo fmt --check` is not part of the job. The tree is not currently
formatted, and CI does not reformat it. Add that step once `cargo fmt --all
-- --check` is clean.

There is no `rust-toolchain.toml`. The workspace MSRV in `Cargo.toml` is
1.93. CI installs stable Rust, which is newer, and Node 22 for the npm
lockfile. Cargo and npm are cached (the cache uses the runner's own token,
not `GITHUB_TOKEN`). The workflow has only `permissions: contents: read`,
checks out with `persist-credentials: false`, and cancels a superseded run
on the same ref. It has no secrets. The
updater signing key is never used in CI. Publishing stays a manual
`tools/release.ps1` run.

`tools/check-privacy.ps1` fails the job when a tracked file contains an email
address other than a GitHub noreply address (`@users.noreply.github.com`) or
an RFC 2606 example domain (`example.com`, `example.org`, `example.net`), or
a home folder path: Windows `C:\Users\<name>` (either slash style, including
a source-escaped backslash), Linux `/home/<name>` (also `/var/home/<name>`)
or macOS `/Users/<name>` (also Git Bash's `/c/Users/<name>`). UTF-16 text
files with a byte order mark are decoded and scanned; other files with zero
bytes are skipped as binary. The redaction tests use the fictional account
Casey Quinn with `casey.quinn@example.com`, `casey` on Linux. That account,
Proton's `steamuser`, and placeholders such as `$USER` are the allowed
names. Any other account fails the check. Release runs the same check.

The desktop suites (`tests/e2e/run.ps1`) need WebView2 and an interactive
session. They are a separate job that runs only from `workflow_dispatch`,
with `continue-on-error`, so they do not block pull requests. The job logs
whether WebView2 is installed and which Windows session it landed in.

A hosted probe on 2026-11-25 found WebView2 157.0.4341.46 and an active
console session for the runner account. The first attempt never reached the
suites: `query user` prints the session table and exits 1, and the Actions
PowerShell wrapper treats that leftover exit code as a failed step. After
that code was cleared, the second attempt compiled the dev app (about 10
minutes) and Vite came up. `Wait-Debugger` then threw after 60 seconds
because the WebView2 debug endpoint never listed the window. The Actions process is not in
that console session, so the app does not attach. Leave the suites manual.

- `cargo test --workspace`: unit and integration tests per crate.
- `powershell -File tests/e2e/run.ps1`: builds and launches the real app
  against a fake game install and a fake Nexus API
  (`tests/e2e/mock-nexus.mjs`), drives the UI state over WebView2's debug port
  and checks results on disk and on screen. `e2e-mod-updates` covers single
  and batch update results, pauses, cancellations, retries and saved history.
  Other suites cover Bethesda installs, deploy,
  load order, health and purge; Oblivion Remastered mixed archives, plugin
  lists and Steam and Xbox deployment; Kingdom Come install, mod order and
  purge; Monster Hunter Wilds natives, scripts, pak deployment and
  REFramework checks; Elden Ring Mod Engine 2 load order, Seamless Co-op,
  and the online-ban warning; Hogwarts Legacy `~mods` prefixes, LogicMods,
  UE4SS `Mods.txt`, and pak conflicts; Cyberpunk placement, archive load
  order and framework checks; collections on premium and free accounts, including a
  force-stop and restart with the same data directory; collection authoring;
  basic game support; profile INI switching, copying and deletion plus
  Skyrim save management (`e2e-saves`); OAuth login against the same fake Nexus server
  (`e2e-oauth`), which sets `HEARTH_NEXUS_CLIENT_ID` to the test id
  `hearth-e2e-client`; and Ask Hearth (`e2e-assistant`): connecting services, setting
  up a game Hearth doesn't know and installing a mod for it, approvals, Stop, and
  what is sent. The AI services are scripted (`tests/e2e/mock-ai.mjs`, served by the
  mock Nexus server). They refuse malformed chats like the real ones do, and
  `HEARTH_ASSISTANT_API_BASE` keeps every request on this PC.
  Vite stays running across desktop restarts. The runner redirects app data
  with `HEARTH_DATA_DIR`, redirects Documents with `HEARTH_DOCUMENTS_DIR`,
  skips game discovery with
  `HEARTH_SKIP_INSTALL_DISCOVERY`, points `HEARTH_NEXUS_API_BASE` at the mock,
  and stores synthetic credentials under `HEARTH_E2E_FIXTURE`. Under the
  fixture a debug build also refuses requests to public servers that have no
  test override (today the LOOT masterlist download; it logs `refused a
  network request`), and "Paste & connect" reads `clipboard.txt` in the
  fixture instead of the system clipboard. Dev builds
  expose UI state as `window.__hearth` for the driver. The runner reserves
  three consecutive ports for WebView2, mock Nexus and Vite. It starts from
  a hash of the checkout path and tries nearby blocks if needed. Set
  `HEARTH_E2E_PORT_BASE` to choose a specific block, or `HEARTH_E2E_DIR` to
  override the sandbox under
  `%LOCALAPPDATA%\hearth-build\e2e-sandbox-<base>`. Before each suite the
  runner deletes and recreates the sandbox's `e2e` folder. It writes a
  `.hearth-e2e-sandbox` marker there and refuses to delete an `e2e` folder
  without one (older unmarked sandboxes are accepted only at the default
  location). Tauri embeds the Vite URL
  in the binary, so the default Cargo target is per checkout. `CARGO_TARGET_DIR`
  overrides it, and so does `-Exe`, which must name a `debug\hearth-app.exe`:
  the runner always launches the debug build it just made. Use distinct build
  targets and sandboxes when running suites concurrently.

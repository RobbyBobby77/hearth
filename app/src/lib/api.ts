// Typed bridge to the Rust backend. Every type here mirrors a `#[serde(rename_all =
// "camelCase")]` DTO in `app/src-tauri/src/dto.rs`; keep them in sync.
//
// Outside Tauri (plain `vite` in a browser) calls fall through to an in-memory
// mock so the UI can be designed and previewed without the backend.

import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen, type UnlistenFn } from "@tauri-apps/api/event";

export type GameStore = "steam" | "gog" | "epic" | "xbox" | "manual";
export type GameFamily = "bethesda" | "oblivion_remastered" | "red_engine" | "baldurs_gate3" | "generic" | "sims4" | "kingdom_come" | "re_engine" | "elden_ring" | "hogwarts_legacy";

export interface DetectedInstall {
  path: string;
  store: GameStore;
}

export interface ProfileView {
  id: number;
  name: string;
  /** How many mods this profile turns on. */
  enabledMods: number;
  separateSettings: boolean;
  localSaves: boolean;
  localSavePath?: string | null;
}

export interface GameOverview {
  id: string;
  store: GameStore;
  modCount: number;
  enabledCount: number;
  activeProfileName: string | null;
  lastDeployedAt: number | null;
}

export interface UnrealOptions {
  orderPaks: boolean;
  activateScripts: boolean;
}

export interface Readiness {
  gameVersion: string | null;
  loaders: { name: string; found: boolean; version: string | null }[];
  canOrder: boolean;
  canActivate: boolean;
  options: UnrealOptions;
  report: boolean | null;
  changed: boolean;
}

export interface GameView {
  id: string;
  name: string;
  nexusDomain: string;
  family: GameFamily;
  support: "full" | "basic" | "community" | "beta";
  managed: boolean;
  path: string | null;
  store: GameStore | null;
  detected: DetectedInstall[];
  profiles: ProfileView[];
  activeProfile: number | null;
  modsRemoved?: boolean;
  hasScriptExtender: boolean;
  scriptExtenderName: string | null;
  stagingDir: string | null;
  /** For artwork; null when the game isn't sold on Steam. */
  steamAppId: number | null;
  managesInis: boolean;
  managesLocalSaves: boolean;
  /** Set up with Ask Hearth. It isn't one of the games Hearth is tested with. */
  custom?: boolean;
}

export interface IniFileView {
  storage: string;
  name: string;
}

/** An INI's text and the revision its next save must send back. */
export interface IniText {
  text: string;
  revision: string;
}

/** What Play starts for Bannerlord, and what the player should know about it. */
export interface ModuleLineup {
  /** Module ids in load order. `launchGame` takes these back. */
  modules: string[];
  /** The same modules by name. */
  names: string[];
  notes: string[];
}

export interface SaveGapView {
  name: string;
  kind: "missing" | "disabled";
  modId: number | null;
}

export interface SaveView {
  path: string;
  fileName: string;
  character: string | null;
  level: number | null;
  location: string | null;
  playTime: string | null;
  savedAt: number | null;
  thumbnail: string | null;
  readable: boolean;
  note: string | null;
  gaps: SaveGapView[];
  summary: string | null;
}

export interface NexusUser {
  name: string;
  userId: number;
  isPremium: boolean;
  avatar: string | null;
  profileUrl: string | null;
}

export interface AppState {
  version: string;
  games: GameView[];
  activeGame: string | null;
  nexus: NexusUser | null;
  /** True when this build can log in with Nexus Mods. False leaves the API-key flow unchanged. */
  nexusOauth: boolean;
  nxmRegistered: boolean;
  linux: boolean;
  /** Hearth may check Nexus Mods without being asked: mod updates when it opens, and missing categories. */
  automaticChecks: boolean;
}

/** How the desktop Hearth runs on looks and arranges windows (Linux only; elsewhere all off). */
export interface DesktopAppearance {
  tiling: boolean;
  nativeTitleBar: boolean;
  colorScheme: "dark" | "light" | null;
  accent: string | null;
}

export interface NexusLink {
  domain: string;
  modId: number;
  fileId: number | null;
}

export interface ModView {
  id: number;
  /** The game the mod belongs to. */
  game: string;
  name: string;
  version: string | null;
  author: string | null;
  enabled: boolean;
  priority: number;
  target: "mod_dir" | "game_root";
  installedAt: number;
  nexus: NexusLink | null;
  fileCount: number;
  sizeBytes: number;
  overwrites: number;
  overwrittenBy: number;
  categoryId: number | null;
  categoryName: string;
  /** Nexus category lookup has not finished. The name is Uncategorized until then. */
  categoryPending: boolean;
}

/** Files a mod shares with one other enabled mod, from the last deployment plan. */
export interface ModConflictGroup {
  otherId: number;
  otherName: string;
  /** This mod's copy is the one deployed (it sits lower in the list). */
  wins: boolean;
  /** Every shared file, including ones past `files`. */
  total: number;
  /** The first few shared paths, as deployed, relative to the game folder. */
  files: string[];
}

export interface CategoryView {
  id: number;
  name: string;
  kind: "nexus" | "user" | "uncategorized";
  nexusId: number | null;
  renamed: boolean;
}

export interface RemoveModsResult {
  removed: number[];
  failures: { modId: number; reason: string }[];
  deployment: DeploySummary | null;
}

/** A collection with mods installed in the active game. */
export interface InstalledCollection {
  /** The Nexus slug, or `name:<name>` for records without one. */
  key: string;
  slug: string | null;
  name: string;
  revision: number | null;
  latestRevision: number | null;
  updateAvailable: boolean;
  /** An install of this collection (an update) is running now. */
  installing: boolean;
  /** Has a page on Nexus Mods (not opened from a file). */
  onNexus: boolean;
  modIds: number[];
  /** How many of `modIds` are on in the current profile. */
  enabled: number;
  /** Entries of the last finished install that aren't installed now, if known. */
  missing: number | null;
  /** What Remove collection uninstalls, and what it keeps and why. */
  remove: number[];
  keep: { modId: number; name: string; reason: string }[];
}

export interface ArchiveOverride {
  name: string;
  count: number;
}

export interface PluginView {
  key?: string;
  name: string;
  active: boolean;
  isMaster: boolean;
  isLight: boolean;
  isMedium: boolean;
  masters: string[];
  missingMasters: string[];
  locked: boolean;
  loadIndex: string | null;
  /** Cyberpunk: the mod that shipped this archive. */
  group?: string;
  /** Cyberpunk: later mods whose files this archive wins. */
  overrides?: ArchiveOverride[];
  /** Cyberpunk: listed, but the archive table could not be read. */
  unreadable?: boolean;
}

export type DownloadState =
  | "queued"
  | "downloading"
  | "paused"
  | "completed"
  | "failed"
  | "cancelled";

export interface DownloadView {
  id: number;
  name: string;
  state: DownloadState;
  received: number;
  total: number | null;
  speed: number;
  error: string | null;
  path: string | null;
  nexus: NexusLink | null;
  installed: boolean;
  modUpdate: boolean;
  /** The game it installs into ("A or B" when Hearth had to guess). */
  game: string | null;
  /** The mod's name on Nexus Mods when known; `name` is the archive's file name. */
  modName: string | null;
  /** Left unfinished when Hearth last closed; Retry starts it over. */
  interrupted: boolean;
}

export interface ModUpdate {
  modId: number;
  game: string;
  fileId: number;
  version: string | null;
  collection: { name: string; testedVersion: string | null } | null;
}

export interface ModUpdateProgress {
  game: string;
  modId: number;
  name: string;
  index: number;
  count: number;
  stage: "starting" | "waiting" | "downloading" | "installing" | "choosing" | "limited";
  downloadId: number | null;
  /** While `limited`: the Unix time the download can start. */
  resumesAt: number | null;
}

export type ModUpdateItem = {
  modId: number;
  name: string;
  previousVersion: string | null;
  previousFileId: number;
  fileId: number;
} & (
  | { status: "updated"; version: string | null; enabled: boolean }
  | { status: "downloadFailed" | "installFailed" | "cancelled" | "skipped" }
);

export interface ModUpdateRun {
  game: string;
  finishedAt: number;
  items: ModUpdateItem[];
}

export interface ModUpdateFinished {
  run: ModUpdateRun;
  errors: Record<number, string>;
  saved: boolean;
}

export interface DeploySummary {
  files: number;
  added: number;
  removed: number;
  copied: number;
  conflicts: number;
  durationMs: number;
  preserved: string[];
  /** Plugins this deploy couldn't switch on; the next deploy retries them. */
  pluginFailures: { name: string; reason: string }[];
}

export interface ReportItem {
  name: string;
  summary: string;
}

export interface ReportPreview {
  items: ReportItem[];
  text: string;
  defaultDirectory: string;
}

export interface ReportSaved {
  path: string;
  directory: string;
}

export interface ProgressEvent {
  op: string;
  stage: string;
  done: number;
  total: number | null;
  detail: string | null;
}

export type OptionState = "required" | "optional" | "recommended" | "not_usable" | "could_be_usable";
export type GroupKind = "exactly_one" | "at_most_one" | "at_least_one" | "all" | "any";

export interface FomodOption {
  name: string;
  description: string;
  image: string | null;
  state: OptionState;
}

export interface FomodGroup {
  name: string;
  kind: GroupKind;
  options: FomodOption[];
}

export interface FomodStep {
  name: string;
  groups: FomodGroup[];
}

export interface FomodView {
  session: string;
  modName: string;
  image: string | null;
  steps: FomodStep[];
  visibleSteps: number[];
  selections: Selections;
}

/** `selections[step][group]` = chosen option indices. */
export type Selections = number[][][];

export type InstallOutcome =
  | { kind: "installed"; mod: ModView }
  | { kind: "fomod"; fomod: FomodView }
  | { kind: "needsRoot"; session: string; name: string; tree: string[] }
  | {
      kind: "duplicate";
      session: string;
      name: string;
      version: string | null;
      existing: { id: number; name: string; version: string | null };
      /** The name a new copy would get. */
      copy: string;
    };

export type Severity = "info" | "warning" | "error";

export interface IssueView {
  id: string;
  severity: Severity;
  title: string;
  detail: string;
  modId: number | null;
  modIds?: number[];
  plugin: string | null;
  fixLabel: string | null;
}

export type CollectionSourceKind = "nexus" | "bundle" | "browse" | "direct" | "manual";

export interface CollectionModView {
  key: string;
  name: string;
  version: string | null;
  author: string | null;
  optional: boolean;
  source: CollectionSourceKind;
  sizeBytes: number | null;
  phase: number;
  instructions: string | null;
  alreadyInstalled: boolean;
}

export interface DraftModView {
  id: number;
  name: string;
  version: string;
  author: string | null;
  enabled: boolean;
  priority: number;
  categoryName: string;
  source: "nexus" | "bundle" | "missing" | string;
  nexusModId: number | null;
  nexusFileId: number | null;
  archiveName: string | null;
  hasFomod: boolean;
}

export interface DraftPluginView {
  name: string;
  enabled: boolean;
}

export interface CollectionDraftView {
  mods: DraftModView[];
  plugins: DraftPluginView[];
  pluginsKnown: boolean;
}

export interface SavedModView {
  modId: number;
  optional: boolean;
  instructions: string;
}

export interface AuthoredExportView {
  revision: number;
  path: string;
  createdAt: number;
}

export interface AuthoredCollectionView {
  id: number;
  name: string;
  author: string;
  summary: string;
  version: string;
  revision: number;
  imagePath: string | null;
  exports: AuthoredExportView[];
  mods: SavedModView[];
}

export interface SaveCollectionInput {
  collectionId: number | null;
  name: string;
  author: string;
  summary: string;
  version: string;
  imagePath: string | null;
  destination: string;
  mods: SavedModView[];
}

export interface CollectionPreview {
  slug: string;
  revision: number;
  name: string;
  author: string;
  summary: string;
  image: string | null;
  gameId: string;
  gameName: string;
  adult: boolean;
  totalBytes: number;
  mods: CollectionModView[];
  /** Whether downloads can run unattended (Nexus Premium). */
  canAutoDownload: boolean;
}

export type CollectionItemState =
  | "pending"
  | "waitingUser"
  | "downloading"
  | "installing"
  | "installed"
  | "skipped"
  | "failed";

export interface CollectionItemProgress {
  key: string;
  name: string;
  state: CollectionItemState;
  received: number;
  total: number | null;
  error: string | null;
  /** Page the user must open to download (free accounts, browse sources). */
  url: string | null;
  /** The archive waits for the player to pick the folder that holds the mod. */
  needsRoot: boolean;
  /** Waits for a Slow download click on its Nexus Mods page (free accounts). */
  needsClick: boolean;
}

/** A waiting install whose archive needs the player to pick the mod folder. */
export interface RootChoice {
  session: string;
  name: string;
  tree: string[];
}

export interface CollectionProgress {
  session: string;
  name: string;
  phase: number;
  phases: number;
  stage: "paused" | "downloading" | "deploying" | "ordering" | "done" | "failed" | "cancelled";
  error: string | null;
  items: CollectionItemProgress[];
  /** While Nexus Mods' request limit holds downloads back: the Unix time they continue. */
  limitedUntil: number | null;
}

export interface BrowserRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Emitted as `browser-nav` whenever the embedded browser navigates. */
export interface BrowserNav {
  url: string;
  loading: boolean;
}

/**
 * Shown while a free account needs to click download on a Nexus Mods page.
 */
export interface BrowserGuide {
  kind: "collection" | "update";
  session: string;
  index: number;
  count: number;
  modName: string;
}

// ---- Ask Hearth --------------------------------------------------------

export type AssistantProvider =
  | "anthropic" | "openai" | "opencode" | "ollama" | "ollama-cloud" | "gemini" | "openrouter" | "lmstudio" | "custom";

export interface AssistantModel {
  id: string;
  name: string;
  /** What it's like, what it costs or where it runs, in a few words. Can be empty. */
  hint: string;
  recommended: boolean;
}

export interface AssistantStatus {
  /** Null until the player connects one. Ask Hearth sends nothing before that. */
  provider: AssistantProvider | null;
  model: AssistantModel | null;
  /** Address of the player's own server. */
  customBase: string;
  /** Providers with a key saved on this PC. */
  saved: AssistantProvider[];
  /** There's a provider, everything it needs, and a model. */
  ready: boolean;
}

export interface AssistantConnection {
  status: AssistantStatus;
  models: AssistantModel[];
  /** Set when the key was saved without checking it, for example offline. */
  note: string | null;
}

/** A question only the player can answer. Nothing changes until they do. */
export interface AssistantCard {
  id: string;
  title: string;
  /** Facts Hearth checked itself, not what the model claims. */
  details: { label: string; value: string }[];
  warning: string | null;
  /** The model's own explanation. */
  why: string | null;
  button: string;
  /** What the button lets the player choose first. */
  pick: "folder" | "archive" | null;
  state: "pending" | "approved" | "declined" | "expired";
}

export type AssistantItem =
  | { kind: "user" | "thinking" | "notice"; text: string }
  /** `by` says which model wrote it, once the chat has used more than one. */
  | { kind: "assistant"; text: string; by?: string | null }
  | { kind: "tool"; text: string; skill?: boolean }
  | { kind: "card"; card: AssistantCard }
  /** A game Ask Hearth just set up, ready to open. */
  | { kind: "game"; id: string; name: string; path: string };

export interface AssistantChat {
  items: AssistantItem[];
  /** A card is waiting for the player. */
  pending: boolean;
}

/** Emitted as `assistant-delta` while an answer comes in. */
export interface AssistantDelta {
  kind: "text" | "thinking" | "tool";
  text: string;
  skill?: boolean;
}

export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (isTauri) return tauriInvoke<T>(cmd, args);
  const { mockInvoke } = await import("./mock");
  return mockInvoke(cmd, args) as Promise<T>;
}

export async function listen<T>(event: string, cb: (payload: T) => void): Promise<UnlistenFn> {
  if (isTauri) return tauriListen<T>(event, (e) => cb(e.payload));
  const { mockListen } = await import("./mock");
  return mockListen(event, cb as (p: unknown) => void);
}

export const api = {
  appState: () => call<AppState>("app_state"),
  desktopAppearance: () => call<DesktopAppearance>("desktop_appearance"),
  detectGames: () => call<AppState>("detect_games"),
  gamesOverview: () => call<GameOverview[]>("games_overview"),
  openGameFolder: (game: string, mods: boolean) => call<void>("open_game_folder", { game, mods }),
  manageGame: (game: string, path: string) => call<AppState>("manage_game", { game, path }),
  setActiveGame: (game: string) => call<AppState>("set_active_game", { game }),
  createProfile: (name: string) => call<AppState>("create_profile", { name }),
  switchProfile: (profile: number) => call<AppState>("switch_profile", { profile }),
  renameProfile: (profile: number, name: string) => call<AppState>("rename_profile", { profile, name }),
  duplicateProfile: (profile: number, name: string) => call<AppState>("duplicate_profile", { profile, name }),
  deleteProfile: (profile: number) => call<AppState>("delete_profile", { profile }),

  listMods: () => call<ModView[]>("list_mods"),
  listCategories: () => call<CategoryView[]>("list_categories"),
  createCategory: (name: string) => call<CategoryView>("create_category", { name }),
  renameCategory: (id: number, name: string) => call<CategoryView>("rename_category", { id, name }),
  /** Returns how many mods moved to Uncategorized. */
  deleteCategory: (id: number) => call<number>("delete_category", { id }),
  setModsCategory: (modIds: number[], categoryId: number) =>
    call<void>("set_mods_category", { modIds, categoryId }),
  listModUpdates: () => call<ModUpdate[]>("list_mod_updates"),
  modUpdateActivity: () => call<{ progress: ModUpdateProgress | null; history: ModUpdateRun[] }>("mod_update_activity"),
  checkModUpdates: () => call<void>("check_mod_updates"),
  startModUpdates: (modId: number | null, confirmedFileId: number | null = null) =>
    call<void>("start_mod_updates", { modId, confirmedFileId }),
  cancelModUpdateGuide: () => call<void>("cancel_mod_update_guide"),
  /** Stops Update all while it waits for the Nexus Mods request limit. */
  stopModUpdates: () => call<void>("stop_mod_updates"),
  setAutomaticChecks: (on: boolean) => call<AppState>("set_automatic_checks", { on }),
  setModEnabled: (modId: number, enabled: boolean) =>
    call<void>("set_mod_enabled", { modId, enabled }),
  reorderMods: (order: number[]) => call<void>("reorder_mods", { order }),
  /** Turns every mod off; returns how many. Hearth remembers which were on. */
  disableAllMods: () => call<number>("disable_all_mods"),
  setModsEnabled: (modIds: number[], enabled: boolean) => call<number>("set_mods_enabled", { modIds, enabled }),
  /** Turns back on exactly the mods that were on before Disable all. */
  restoreDisabledMods: () => call<number>("restore_disabled_mods"),
  /** How many mods Restore would turn on, or null when there is nothing to restore. */
  disabledSnapshot: () => call<number | null>("disabled_snapshot"),
  renameMod: (modId: number, name: string) => call<void>("rename_mod", { modId, name }),
  removeMod: (modId: number) => call<void>("remove_mod", { modId }),
  removeMods: (modIds: number[]) => call<RemoveModsResult>("remove_mods", { modIds }),
  openModFolder: (modId: number) => call<void>("open_mod_folder", { modId }),
  modConflicts: (modId: number) => call<ModConflictGroup[]>("mod_conflicts", { modId }),

  installArchive: (path: string) => call<InstallOutcome>("install_archive", { path }),
  fomodUpdate: (session: string, selections: Selections) =>
    call<FomodView>("fomod_update", { session, selections }),
  fomodFinish: (session: string, selections: Selections) =>
    call<ModView>("fomod_finish", { session, selections }),
  installWithRoot: (session: string, root: string) =>
    call<ModView>("install_with_root", { session, root }),
  cancelInstall: (session: string) => call<void>("cancel_install", { session }),
  installResolveDuplicate: (session: string, choice: "replace" | "copy") =>
    call<InstallOutcome>("install_resolve_duplicate", { session, choice }),

  deploy: () => call<DeploySummary>("deploy"),
  purge: () => call<void>("purge"),

  listPlugins: () => call<PluginView[]>("list_plugins"),
  setPluginActive: (name: string, active: boolean) =>
    call<PluginView[]>("set_plugin_active", { name, active }),
  setPluginOrder: (names: string[]) => call<PluginView[]>("set_plugin_order", { names }),
  sortPlugins: () => call<PluginView[]>("sort_plugins"),

  listSaves: () => call<SaveView[]>("list_saves"),
  enableSavePlugins: (names: string[]) => call<SaveView[]>("enable_save_plugins", { names }),
  /** Resolves to a note when the save moved but its co-save stayed behind. */
  deleteSave: (path: string, confirm: boolean) => call<string | null>("delete_save", { path, confirm }),
  backupSave: (path: string) => call<string[]>("backup_save", { path }),
  listGameInis: (game: string) => call<IniFileView[]>("list_game_inis", { game }),
  readGameIni: (game: string, storage: string) => call<IniText>("read_game_ini", { game, storage }),
  /** Refuses when the file changed since `revision` was read; resolves to the new revision. */
  writeGameIni: (game: string, storage: string, revision: string, text: string) =>
    call<string>("write_game_ini", { game, storage, revision, text }),
  setSeparateSettings: (enabled: boolean) => call<AppState>("set_profile_separate_inis", { enabled }),
  setLocalSaves: (enabled: boolean) => call<AppState>("set_profile_local_saves", { enabled }),

  listDownloads: () => call<DownloadView[]>("list_downloads"),
  pauseDownload: (id: number) => call<void>("pause_download", { id }),
  resumeDownload: (id: number) => call<void>("resume_download", { id }),
  cancelDownload: (id: number) => call<void>("cancel_download", { id }),
  removeDownload: (id: number) => call<string | null>("remove_download", { id }),
  clearInstalledDownloads: () => call<{ count: number; bytes: number; kept: number }>("clear_installed_downloads"),
  installDownload: (id: number) => call<InstallOutcome>("install_download", { id }),

  collectionPreview: (input: string) => call<CollectionPreview>("collection_preview", { input }),
  collectionOpenFile: (path: string) => call<CollectionPreview>("collection_open_file", { path }),
  collectionDraft: () => call<CollectionDraftView>("collection_draft"),
  listAuthoredCollections: () => call<AuthoredCollectionView[]>("list_authored_collections"),
  saveAuthoredCollection: (input: SaveCollectionInput) =>
    call<AuthoredCollectionView>("save_authored_collection", { input }),
  collectionInstall: (slug: string, revision: number, optional: string[]) =>
    call<CollectionProgress>("collection_install", { slug, revision, optional }),
  collectionSessions: () => call<CollectionProgress[]>("collection_sessions"),
  listInstalledCollections: () => call<InstalledCollection[]>("list_installed_collections"),
  collectionRemove: (key: string) => call<RemoveModsResult>("collection_remove", { key }),
  collectionResume: (session: string) => call<void>("collection_resume", { session }),
  collectionOpenNext: (session: string) => call<void>("collection_open_next", { session }),
  collectionCancel: (session: string) => call<void>("collection_cancel", { session }),
  collectionSkip: (session: string, key: string) => call<void>("collection_skip", { session, key }),
  collectionRootChoice: (session: string, key: string) =>
    call<RootChoice>("collection_root_choice", { session, key }),
  collectionInstallWithRoot: (session: string, key: string, root: string) =>
    call<void>("collection_install_with_root", { session, key, root }),

  /** Shows the embedded Nexus Mods browser over `rect` (CSS pixels), optionally navigating. */
  browserShow: (rect: BrowserRect, url: string | null) => call<void>("browser_show", { rect, url }),
  browserSetBounds: (rect: BrowserRect) => call<void>("browser_set_bounds", { rect }),
  browserHide: () => call<void>("browser_hide"),
  browserNavigate: (url: string) => call<void>("browser_navigate", { url }),
  browserGo: (action: "back" | "forward" | "reload") => call<void>("browser_go", { action }),

  healthStatus: () => call<{ profile: number; checking: boolean; failed: boolean; checkedAt: number | null; verified: boolean; readiness?: Readiness | null }>("health_status"),
  unrealOptions: (game: string, profile: number, options: UnrealOptions) =>
    call<void>("unreal_options", { game, profile, options }),
  recordCompatibility: (game: string, profile: number, works: boolean) =>
    call<void>("record_compatibility", { game, profile, works }),
  rescanHealth: () => call<void>("rescan_health"),
  saveWarning: () => call<string | null>("save_warning"),
  healthIssues: () => call<IssueView[]>("health_issues"),
  healthFix: (id: string) => call<void>("health_fix", { id }),

  reportPreview: () => call<ReportPreview>("report_preview"),
  reportSave: (directory: string) => call<ReportSaved>("report_save", { directory }),

  nexusSetApiKey: (key: string) => call<AppState>("nexus_set_api_key", { key }),
  /** Connects with the key the user just copied (read only on this explicit call). */
  nexusConnectFromClipboard: () => call<AppState>("nexus_connect_from_clipboard"),
  nexusLogout: () => call<AppState>("nexus_logout"),
  nexusOauthLogin: () => call<AppState>("nexus_oauth_login"),
  nexusOauthCancel: () => call<void>("nexus_oauth_cancel"),
  registerNxm: () => call<AppState>("register_nxm"),
  /** Delivers nxm:// links that arrived before the UI was listening. */
  takePendingLinks: () => call<void>("take_pending_links"),
  openUrl: (url: string) => call<void>("open_url", { url }),

  bannerlordOrder: () => call<ModuleLineup>("bannerlord_order"),
  launchGame: (useScriptExtender: boolean, expectedGame: string, modules?: string[]) =>
    call<void>("launch_game", { useScriptExtender, expectedGame, modules }),

  assistantStatus: () => call<AssistantStatus>("assistant_status"),
  /** Checks a key and saves it. Leave `key` empty to use the one already saved, or set
   *  `clipboard` to use the key the player just copied (read only on this explicit call). */
  assistantConnect: (provider: AssistantProvider, key: string, clipboard: boolean, base: string) =>
    call<AssistantConnection>("assistant_connect", { provider, key, clipboard, base }),
  /** Forgets a provider's key and model. */
  assistantDisconnect: (provider: AssistantProvider) => call<AssistantStatus>("assistant_disconnect", { provider }),
  assistantModels: (provider: AssistantProvider) => call<AssistantModel[]>("assistant_models", { provider }),
  assistantSetModel: (provider: AssistantProvider, model: string) =>
    call<AssistantStatus>("assistant_set_model", { provider, model }),
  assistantLoad: () => call<AssistantChat>("assistant_load"),
  assistantNewChat: () => call<AssistantChat>("assistant_new_chat"),
  assistantSend: (text: string) => call<AssistantChat>("assistant_send", { text }),
  /** Answers a card. `path` is what the player chose, for cards that ask for a file or folder. */
  assistantDecide: (id: string, approve: boolean, path: string | null) =>
    call<AssistantChat>("assistant_decide", { id, approve, path }),
  assistantStop: () => call<void>("assistant_stop"),
  /** Forgets a game Ask Hearth set up. Refuses while it still has mods. */
  removeCustomGame: (game: string) => call<AppState>("remove_custom_game", { game }),
};

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  if (e && typeof e === "object" && "message" in e) return String((e as { message: unknown }).message);
  return JSON.stringify(e);
}

// App-wide reactive state (Svelte 5 runes). Views read from `app` and call its
// methods; the backend pushes changes through events, so nothing polls.

import {
  api,
  errorText,
  isTauri,
  listen,
  type AppState,
  type BrowserGuide,
  type CollectionPreview,
  type CollectionProgress,
  type DeploySummary,
  type DownloadView,
  type FomodView,
  type GameView,
  type InstalledCollection,
  type InstallOutcome,
  type IssueView,
  type ModUpdate,
  type ModUpdateFinished,
  type ModUpdateProgress,
  type ReportPreview,
  type SaveCollectionInput,
  type CategoryView,
  type ModView,
  type ModuleLineup,
  type PluginView,
  type ProgressEvent,
  type RemoveModsResult,
} from "./api";
import { updateDetail, updateSummary } from "./modUpdates";

export const NEXUS_API_KEYS_URL = "https://next.nexusmods.com/settings/api-keys";

export type View = "games" | "browse" | "mods" | "collections" | "plugins" | "downloads" | "saves" | "settings";

export interface Toast {
  id: number;
  kind: "ok" | "error" | "info";
  title: string;
  body?: string;
  updateResults?: boolean;
}

/** `collection` is set when the archive belongs to a collection item. */
type RootPick = { session: string; name: string; tree: string[]; collection?: { session: string; key: string } };
type InstallDialog =
  | Exclude<InstallOutcome, { kind: "installed" }>
  | { kind: "collectionRoot"; pick: RootPick };
export type DuplicatePrompt = Extract<InstallOutcome, { kind: "duplicate" }>;

const WELCOME_SKIPPED = "hearth.welcome.skipped";

function welcomeWasSkipped() {
  try {
    return localStorage.getItem(WELCOME_SKIPPED) === "1";
  } catch {
    return false;
  }
}

class App {
  ready = $state(false);
  state = $state<AppState | null>(null);
  view = $state<View>("mods");
  /** The welcome screen was skipped: the full app shows even with no game set up. */
  welcomeSkipped = $state(welcomeWasSkipped());
  mods = $state<ModView[]>([]);
  categories = $state<CategoryView[]>([]);
  modUpdates = $state<ModUpdate[]>([]);
  checkingModUpdates = $state(false);
  modUpdateProgress = $state<ModUpdateProgress | null>(null);
  modUpdateRunning = $derived(this.modUpdateProgress !== null);
  modUpdateHistory = $state<ModUpdateFinished[]>([]);
  modUpdateHistoryOpen = $state(false);
  modUpdateNotice = $state<ModUpdateFinished | null>(null);
  modUpdateGuide = $state<BrowserGuide | null>(null);
  collectionUpdate = $state<{ name: string; update: ModUpdate } | null>(null);
  bulkModUpdates = $derived(this.modUpdates.filter((update) => !update.collection));
  bulkModUpdateCount = $derived(this.bulkModUpdates.filter((update) => update.game === this.game?.id).length);
  currentModUpdates = $derived(new Map(this.modUpdates
    .filter((update) => update.game === this.game?.id)
    .map((update) => [update.modId, update])));
  plugins = $state<PluginView[]>([]);
  downloads = $state<DownloadView[]>([]);
  collections = $state<CollectionProgress[]>([]);
  /** The Mods list shows only this collection's mods (its key), or "all". */
  modsCollectionFilter = $state("all");
  progress = $state<Record<string, ProgressEvent>>({});
  toasts = $state<Toast[]>([]);
  fomod = $state<FomodView | null>(null);
  rootPick = $state<RootPick | null>(null);
  /** An install waiting for the player: the mod is already installed. */
  duplicate = $state<DuplicatePrompt | null>(null);
  deploying = $state(false);
  switchingGame = $state(false);
  launchingGame = $state<string | null>(null);
  lastDeploy = $state<DeploySummary | null>(null);
  deployDirty = $state(false);
  /** Set while closing Hearth waits for a deployment to reach the game folder. */
  closing = $state(false);
  /** Mods "Restore" would turn back on after "Disable all", or null. */
  restorable = $state<number | null>(null);
  health = $state<IssueView[]>([]);
  healthOpen = $state(false);
  assistantOpen = $state(false);
  /** The window has room for Ask Hearth beside the page. */
  #roomy = $state(false);
  /** Ask Hearth sits beside the page instead of over it. The Nexus page is a
   *  native view, so there it always makes room: over it, it would hide it. */
  assistantDocked = $derived(this.#roomy || this.view === "browse");
  healthScan = $state<Awaited<ReturnType<typeof api.healthStatus>> | null>(null);
  healthFailed = $state(false);
  rescanning = $state(false);
  checkingHealth = $derived(this.rescanning || !!this.healthScan?.checking);
  get healthReady() {
    return !this.healthFailed && !this.checkingHealth && !!this.healthScan?.checkedAt &&
      this.healthScan.profile === this.game?.activeProfile;
  }
  #healthRequest = 0;
  launchWarning = $state<string | null>(null);
  #answerLaunch: ((allow: boolean) => void) | null = null;

  answerLaunch(allow: boolean) {
    this.launchWarning = null;
    this.#answerLaunch?.(allow);
    this.#answerLaunch = null;
  }
  /** Set while a collection install waits for a click in the embedded browser. */
  browserGuide = $state<BrowserGuide | null>(null);
  /** URL the Browse view should open next time it shows. */
  browserTarget = $state<string | null>(null);
  /** True while guiding the user through copying their Nexus API key. */
  nexusGuide = $state(false);
  /** True while the browser sign-in is waiting for Nexus Mods to redirect back. */
  oauthPending = $state(false);
  /** Authorize URL from a debug build, so tests can finish the login without a browser. */
  oauthUrl = $state("");
  /** Shown when a saved Nexus Mods login can no longer be refreshed. */
  reauthPrompt = $state(false);
  #viewBeforeGuide: View = "mods";
  collectionPreview = $state<CollectionPreview | null>(null);
  collectionLoading = $state(false);
  /** The new-collection wizard is open. Hides the native browser underneath it. */
  authoringOpen = $state(false);
  /** Dev builds: automated tests set this so Save collection file skips the native dialog. */
  authoringSavePath: string | null = null;
  /** A page menu is open over the native browser view. */
  menuOpen = $state(false);
  topBarMenuOpen = $state(false);
  /** Game INI editor. While set, the native browser view must hide. */
  iniEditor = $state(false);
  iniGame = $state<string | null>(null);
  /** Save deletion confirm. While set, the native browser view must hide. */
  savePrompt = $state(false);
  /** Problem-report preview. While set, the native browser view must hide. */
  report = $state<ReportPreview | null>(null);
  reportBusy = $state(false);
  reportSaving = $state(false);
  /** True while any modal is open; the native browser view must hide under it. */
  modalOpen = $derived(
    this.fomod !== null || this.rootPick !== null || this.duplicate !== null || this.collectionPreview !== null || this.authoringOpen ||
    this.collectionUpdate !== null || this.modUpdateHistoryOpen || this.healthOpen || !!this.launchWarning || this.menuOpen || this.topBarMenuOpen ||
    this.report !== null || this.oauthPending || this.reauthPrompt || (this.assistantOpen && !this.assistantDocked) ||
    this.iniEditor || this.savePrompt || this.closing,
  );

  game: GameView | null = $derived(
    this.state?.games.find((g) => g.id === this.state?.activeGame && g.managed) ?? null,
  );
  /** Don't show the previous game's cards under a new game's name while loading. */
  #installedFor = $state<{ game: string; list: InstalledCollection[] } | null>(null);
  installedCollections = $derived(this.#installedFor && this.#installedFor.game === this.game?.id
    ? this.#installedFor.list : []);
  activeDownloads = $derived(
    this.downloads.filter((d) => d.state === "downloading" || d.state === "queued").length,
  );

  #toastSeq = 0;
  #modsSeq = 0;
  #offersSeq = 0;
  #installedSeq = 0;
  #downloadsWhileLoading: Map<number, DownloadView> | null = null;
  #deployTimer: ReturnType<typeof setTimeout> | undefined;
  #deployment: Promise<boolean> | null = null;
  #removal: Promise<RemoveModsResult | undefined> | null = null;
  #installDialogs: { dialog: InstallDialog; update: boolean }[] = [];
  #updateInstallSession: string | null = null;
  #closeFailed = false;

  constructor() {
    const roomy = matchMedia("(min-width: 1440px)");
    this.#roomy = roomy.matches;
    roomy.addEventListener("change", (event) => (this.#roomy = event.matches));
  }

  async init() {
    const previewView = (globalThis as { __HEARTH_VIEW?: View }).__HEARTH_VIEW;
    if (previewView) this.view = previewView;
    try {
      if (isTauri) {
        const { getCurrentWindow } = await import("@tauri-apps/api/window");
        await getCurrentWindow().onCloseRequested(async (event) => {
          if (!(await this.beforeClose())) event.preventDefault();
        });
      }
      this.state = await api.appState();
      if ((globalThis as { __HEARTH_INI?: boolean }).__HEARTH_INI) {
        this.iniGame = this.game?.id ?? "skyrimse";
        this.iniEditor = true;
      }
      await listen<ProgressEvent>("progress", (p) => {
        if (p.total !== null && p.done >= p.total) {
          const { [p.op]: _, ...rest } = this.progress;
          this.progress = rest;
        } else {
          this.progress = { ...this.progress, [p.op]: p };
        }
      });
      await listen<DownloadView>("download", (d) => this.#upsertDownload(d));
      await listen<null>("mods-changed", () => {
        void this.refreshMods();
        void this.refreshCategories();
      });
      await listen<null>("mod-updates-changed", () => {
        void this.refreshModUpdates();
        void this.refreshInstalledCollections();
      });
      await listen<ModUpdateFinished>("mod-update-finished", (result) => this.#finishModUpdates(result));
      await listen<ModUpdateProgress>("mod-update-progress", (progress) => (this.modUpdateProgress = progress));
      // A reloaded window may join a queue already in progress. A live
      // notification always wins over a slower startup snapshot.
      const activity = await api.modUpdateActivity().catch(() => null);
      if (activity && !this.modUpdateNotice) {
        this.modUpdateProgress ??= activity.progress;
        this.modUpdateHistory = activity.history.map((run) => ({ run, errors: {}, saved: true }));
      }
      await listen<BrowserGuide | null>("mod-update-guide", (guide) => {
        if (!guide && this.modUpdateGuide && this.view === "browse") this.view = "mods";
        this.modUpdateGuide = guide;
      });
      await listen<null>("health-changed", () => this.refreshHealth());
      await listen<null>("plugins-changed", () => this.refreshPlugins());
      await listen<{ url: string }>("open-browser", (o) => {
        this.healthOpen = false;
        this.browserTarget = o.url;
        this.view = "browse";
      });
      // A finished download installed itself (or needs the FOMOD wizard / a root pick).
      await listen<InstallOutcome>("install-outcome", (o) => this.handleOutcome(o));
      await listen<InstallOutcome>("mod-update-install-outcome", (o) => this.handleOutcome(o, true));
      await listen<CollectionProgress>("collection", (c) => {
        const i = this.collections.findIndex((x) => x.session === c.session);
        if (i === -1) this.collections = [c, ...this.collections];
        else this.collections[i] = c;
      });
      await listen<{ view: View }>("navigate", (n) => (this.view = n.view));
      // A collection link clicked in the embedded browser (or an external nxm:// link).
      await listen<{ input: string }>("collection-link", (c) => {
        this.view = "collections";
        this.previewCollection(c.input);
      });
      await listen<BrowserGuide | null>("browser-guide", (g) => {
        this.browserGuide = g;
        if (g) this.view = "browse";
      });
      await listen<AppState | null>("state-changed", (s) => { if (s) this.state = s; });
      await listen<null>("nexus-reauth", () => (this.reauthPrompt = true));
      await listen<{ title: string; body?: string; kind?: Toast["kind"] }>("toast", (t) =>
        this.toast(t.kind ?? "info", t.title, t.body),
      );
      await this.refreshAll();
      if (this.collections.some((c) => c.stage === "paused")) {
        this.toast("info", "Your collection install was interrupted. Resume it from Collections.");
      }
      await api.takePendingLinks();
    } catch (e) {
      this.toast("error", "Couldn't start", errorText(e));
    } finally {
      this.ready = true;
    }
  }

  /** Leaves the welcome screen for the full app; games can be added from Games. */
  skipWelcome() {
    this.welcomeSkipped = true;
    try {
      localStorage.setItem(WELCOME_SKIPPED, "1");
    } catch {
      // Not remembered: the welcome screen shows again next time.
    }
    this.view = "games";
  }

  async refreshAll() {
    await Promise.all([
      this.refreshMods(),
      this.refreshCategories(),
      this.refreshModUpdates(),
      this.refreshPlugins(),
      this.refreshDownloads(),
      api.collectionSessions().then((c) => (this.collections = c)),
      this.refreshHealth(),
    ]);
  }

  async refreshMods() {
    // A list fetched before an update can finish measuring mods after the
    // replacement is committed. Never let it put the old version back.
    const seq = ++this.#modsSeq;
    const mods = this.game ? await api.listMods() : [];
    if (seq !== this.#modsSeq) return;
    this.mods = mods;
    const restorable = this.game ? await api.disabledSnapshot().catch(() => null) : null;
    if (seq !== this.#modsSeq) return;
    this.restorable = restorable;
    // Not awaited: callers wait on refreshMods (focus moves, deploys), and the
    // collection list never decides what they do next.
    void this.refreshInstalledCollections();
  }

  async refreshInstalledCollections() {
    const seq = ++this.#installedSeq;
    const game = this.game?.id;
    const list = game ? await api.listInstalledCollections().catch(() => []) : [];
    // An older request that answers late must not replace a newer list.
    if (seq === this.#installedSeq) this.#installedFor = game ? { game, list } : null;
  }

  /** Turns every mod off (for testing the game without mods). */
  async disableAllMods() {
    const n = await this.guard("Couldn't turn the mods off", () => api.disableAllMods());
    if (n === undefined) return;
    await this.refreshMods();
    this.scheduleDeploy(0);
    this.toast("ok", `Turned off ${n} mod${n === 1 ? "" : "s"}`, "Restore turns the same mods back on. Manually installed files stay in place.");
  }

  /** Turns back on exactly the mods that were on before "Disable all". */
  async restoreDisabledMods() {
    const n = await this.guard("Couldn't restore the mods", () => api.restoreDisabledMods());
    if (n === undefined) return;
    await this.refreshMods();
    this.scheduleDeploy(0);
    this.toast("ok", `Turned ${n} mod${n === 1 ? "" : "s"} back on`);
  }

  async refreshCategories() {
    this.categories = this.game ? await api.listCategories().catch(() => []) : [];
  }

  async refreshModUpdates() {
    const seq = ++this.#offersSeq;
    const offers = await api.listModUpdates();
    if (seq === this.#offersSeq) this.modUpdates = offers;
  }

  async refreshPlugins() {
    if (!this.game || !["bethesda", "oblivion_remastered", "baldurs_gate3", "red_engine", "kingdom_come", "elden_ring", "hogwarts_legacy"].includes(this.game.family)) {
      this.plugins = [];
      return;
    }
    try {
      this.plugins = await api.listPlugins();
    } catch (e) {
      this.plugins = [];
      this.toast("error", "Couldn't read plugins", errorText(e));
    }
  }

  async refreshHealth() {
    const request = ++this.#healthRequest;
    const game = this.game?.id;
    if (!game) {
      this.healthScan = null;
      this.health = [];
      return;
    }
    try {
      const [status, issues] = await Promise.all([api.healthStatus(), api.healthIssues()]);
      if (request !== this.#healthRequest || game !== this.game?.id || status.profile !== this.game.activeProfile) return;
      this.healthScan = status;
      this.healthFailed = status.failed;
      this.health = status.checkedAt && !status.failed ? issues : [];
    } catch {
      if (request === this.#healthRequest) this.healthFailed = true;
    }
  }

  async rescanHealth() {
    if (this.rescanning) return;
    this.rescanning = true;
    try {
      await api.rescanHealth();
      await this.refreshHealth();
    } catch {
      this.healthFailed = true;
    } finally {
      this.rescanning = false;
    }
  }

  async fixIssue(issue: IssueView) {
    const ok = await this.guard("Couldn't apply the fix", () => api.healthFix(issue.id));
    if (ok !== undefined) {
      await Promise.all([this.refreshHealth(), this.refreshMods(), this.refreshPlugins()]);
      if (this.healthReady && !this.health.some((i) => i.id === issue.id)) this.toast("ok", "Fixed", issue.title);
    }
  }

  async refreshDownloads() {
    // An install may finish while an older download list is in flight.
    // Keep events that arrived since the request, including brand new jobs.
    const changes = new Map<number, DownloadView>();
    this.#downloadsWhileLoading = changes;
    try {
      const rows = await api.listDownloads();
      if (this.#downloadsWhileLoading !== changes) return;
      const byId = new Map(rows.map((d) => [d.id, d]));
      for (const [id, d] of changes) byId.set(id, d);
      this.downloads = [...byId.values()];
    } finally {
      if (this.#downloadsWhileLoading === changes) this.#downloadsWhileLoading = null;
    }
  }

  #upsertDownload(d: DownloadView) {
    this.#downloadsWhileLoading?.set(d.id, d);
    const i = this.downloads.findIndex((x) => x.id === d.id);
    if (i === -1) this.downloads = [d, ...this.downloads];
    else this.downloads[i] = d;
  }

  toast(kind: Toast["kind"], title: string, body?: string, updateResults = false) {
    const id = ++this.#toastSeq;
    const previous = updateResults ? this.toasts.filter((t) => !t.updateResults) : this.toasts;
    this.toasts = [...previous, { id, kind, title, body, updateResults }].slice(-3);
    setTimeout(() => this.dismiss(id), kind === "error" || updateResults ? 9000 : 4500);
  }

  dismiss(id: number) {
    this.toasts = this.toasts.filter((t) => t.id !== id);
  }

  /** Builds a redacted preview. Saving happens from the dialog that shows it. */
  async openReport() {
    if (this.report || this.reportBusy || this.reportSaving) return;
    this.reportBusy = true;
    try {
      const preview = await this.guard("Couldn't prepare the report", () => api.reportPreview());
      if (preview) this.report = preview;
    } finally {
      this.reportBusy = false;
    }
  }

  async saveReport() {
    const preview = this.report;
    if (!preview || this.reportSaving) return;
    this.reportSaving = true;
    try {
      let directory = preview.defaultDirectory;
      if (isTauri) {
        const { open } = await import("@tauri-apps/plugin-dialog");
        const picked = await this.guard("Couldn't choose the report folder", () => open({
          directory: true,
          title: "Save problem report",
          defaultPath: preview.defaultDirectory || undefined,
        }));
        if (typeof picked !== "string") return;
        directory = picked;
      }
      if (this.report !== preview) return;
      const saved = await this.guard("Couldn't save the report", () => api.reportSave(directory));
      if (saved) {
        this.report = null;
        this.toast("ok", "Report saved", saved.path);
      }
    } finally {
      this.reportSaving = false;
    }
  }

  /** Runs `fn`, turning a thrown error into a toast. Returns undefined on failure. */
  async guard<T>(title: string, fn: () => Promise<T>): Promise<T | undefined> {
    try {
      return await fn();
    } catch (e) {
      this.toast("error", title, errorText(e));
      return undefined;
    }
  }

  // ---- games & profiles ------------------------------------------------

  async setGame(id: string) {
    if (this.switchingGame) return false;
    if (id === this.game?.id) return true;
    this.switchingGame = true;
    try {
      if (!(await this.#finishDeployment())) return false;
      const s = await this.guard("Couldn't switch game", () => api.setActiveGame(id));
      if (!s) return false;
      this.health = [];
      this.lastDeploy = null;
      this.state = s;
      await this.refreshAll();
      return this.game?.id === id;
    } finally {
      this.switchingGame = false;
    }
  }

  async manageGame(id: string, path: string) {
    if (!(await this.#finishDeployment())) return false;
    const s = await this.guard("Couldn't add game", () => api.manageGame(id, path));
    if (s) {
      this.health = [];
      this.lastDeploy = null;
      this.state = s;
      await this.refreshAll();
      this.toast("ok", "Game added", s.games.find((g) => g.id === id)?.name);
    }
    return !!s;
  }

  /** Forgets a game Ask Hearth set up. */
  async removeCustomGame(game: GameView) {
    if (!(await this.#finishDeployment())) return;
    const s = await this.guard("Couldn't remove the game", () => api.removeCustomGame(game.id));
    if (!s) return;
    this.state = s;
    await this.refreshAll();
    this.toast("ok", `Removed ${game.name} from Firefellow`);
  }

  async playGame(id = this.game?.id) {
    if (!id || this.launchingGame || this.switchingGame) return;
    this.launchingGame = id;
    try {
      if (!(await this.setGame(id)) || !(await this.#finishDeployment())) return;
      const game = this.game;
      if (game?.id === id) {
        const profile = game.activeProfile;
        if (game.support === "community" && !game.modsRemoved && this.mods.some((m) => m.enabled)) {
          const allow = await new Promise<boolean>((resolve) => {
            this.#answerLaunch = resolve;
            this.launchWarning = "Some games use anti-cheat or require signed content. Check the game's rules and use mods only in permitted modes. Before going online, remove managed mods and any manually installed loaders.";
          });
          if (!allow || this.game?.id !== id || this.game.activeProfile !== profile || this.deploying || this.deployDirty) return;
        }
        let lineup: ModuleLineup | undefined;
        if (id === "mountandblade2bannerlord") {
          lineup = await this.guard("Check Bannerlord modules", api.bannerlordOrder);
          if (!lineup) return;
        }
        if (game.managesInis || lineup || id === "reddeadredemption2") {
          const warning = lineup
            ? [
                "Bannerlord will start with these modules, in this order. Firefellow doesn't change the settings of the game's own launcher.",
                lineup.names.join(" → "),
                ...lineup.notes,
              ].join("\n\n")
            : id === "reddeadredemption2"
            ? "Use mods in Story Mode only. Remove deployed mods and any manually installed loaders before joining Red Dead Online."
            : await api.saveWarning().catch(() => "Firefellow couldn't check the latest save. Review it in Saves before loading it.");
          if (warning) {
            const allow = await new Promise<boolean>((resolve) => {
              this.#answerLaunch = resolve;
              this.launchWarning = warning;
            });
            if (!allow) return;
          }
          if (this.game?.id !== id || this.game.activeProfile !== profile || this.deploying || this.deployDirty) {
            this.toast("info", "Setup changed", "Press Play again to check the current profile.");
            return;
          }
        }
        await this.guard("Couldn't launch", () => api.launchGame(!this.state?.linux && game.hasScriptExtender, id, lineup?.modules));
      }
    } finally {
      setTimeout(() => (this.launchingGame = null), 2500);
    }
  }

  async switchProfile(id: number) {
    if (this.#removal) await this.#removal;
    const s = await this.guard("Couldn't switch profile", () => api.switchProfile(id));
    if (s) {
      this.state = s;
      await this.refreshAll();
      this.scheduleDeploy(0);
    }
  }

  async createProfile(name: string) {
    if (this.#removal) await this.#removal;
    const s = await this.guard("Couldn't create profile", () => api.createProfile(name));
    if (s) {
      this.state = s;
      await this.refreshAll();
      // The new profile starts with every mod off; make the game folder match.
      this.scheduleDeploy(0);
    }
  }

  async renameProfile(id: number, name: string) {
    const s = await this.guard("Couldn't rename the profile", () => api.renameProfile(id, name));
    if (s) this.state = s;
    return s !== undefined;
  }

  async duplicateProfile(id: number, name: string) {
    const s = await this.guard("Couldn't copy the profile", () => api.duplicateProfile(id, name));
    if (s) {
      this.state = s;
      this.toast("ok", `Created “${name.trim()}”`, "It has the same mods turned on, in the same order.");
    }
    return s !== undefined;
  }

  /** Deletes a profile. If it was active, Hearth switches to a neighbour and redeploys. */
  async deleteProfile(id: number) {
    if (this.#removal) await this.#removal;
    const name = this.game?.profiles.find((p) => p.id === id)?.name ?? "Profile";
    const before = this.game?.activeProfile;
    const s = await this.guard("Couldn't delete the profile", () => api.deleteProfile(id));
    if (!s) return false;
    this.state = s;
    if (this.game?.activeProfile !== before) {
      await this.refreshAll();
      this.scheduleDeploy(0);
    }
    this.toast("ok", `Deleted “${name}”`, "Your installed mods and saves are still here.");
    return true;
  }

  openIniEditor(gameId: string) {
    this.iniGame = gameId;
    this.iniEditor = true;
  }

  async setSeparateSettings(enabled: boolean) {
    const s = await this.guard("Couldn't update game settings", () => api.setSeparateSettings(enabled));
    if (s) this.state = s;
  }

  async setLocalSaves(enabled: boolean) {
    const s = await this.guard("Couldn't update save folders", () => api.setLocalSaves(enabled));
    if (s) this.state = s;
  }

  async enableSavePlugins(names: string[]) {
    const rows = await this.guard("Couldn't enable mods", () => api.enableSavePlugins(names));
    if (rows) {
      await this.refreshMods();
      this.scheduleDeploy(0);
    }
    return rows;
  }

  // ---- mods --------------------------------------------------------------

  #finishModUpdates(result: ModUpdateFinished) {
    this.modUpdateProgress = null;
    this.modUpdateHistory = [result, ...this.modUpdateHistory].slice(0, 10);
    this.modUpdateNotice = result;
    const { run, errors } = result;
    const summary = updateSummary(run);
    const single = run.items.length === 1 ? run.items[0] : null;
    const title = single?.status === "updated" ? `Updated ${single.name}`
      : single?.status === "cancelled" ? `Cancelled update for ${single.name}`
      : single && summary.kind === "error" ? `Couldn't update ${single.name}` : summary.text;
    const body = single ? errors[single.modId] ?? updateDetail(single)
      : this.state?.games.find((game) => game.id === run.game)?.name;
    this.toast(summary.kind, title, body, true);
    // Reconcile both lists even if a per-mod change event was missed.
    void this.guard("Couldn't refresh mods", () => Promise.all([this.refreshMods(), this.refreshModUpdates()]));
  }

  async checkModUpdates() {
    if (this.checkingModUpdates) return;
    this.checkingModUpdates = true;
    try {
      await api.checkModUpdates();
      await Promise.all([this.refreshModUpdates(), this.refreshInstalledCollections()]);
      const revisions = this.installedCollections.filter((c) => c.updateAvailable).length;
      const count = this.bulkModUpdateCount;
      const inCollections = this.currentModUpdates.size - count;
      const detail = revisions ? `Open Collections to review ${revisions} collection update${revisions === 1 ? "" : "s"}.` : inCollections
        ? `${inCollections} ${inCollections === 1 ? "mod has a newer version" : "mods have newer versions"} in collections.`
        : undefined;
      const message = count ? `${count} mod update${count === 1 ? "" : "s"} available`
        : inCollections || revisions ? "Update check complete" : "Your mods are up to date";
      this.toast("ok", message, detail);
    } catch (error) {
      this.toast("error", errorText(error));
    } finally {
      this.checkingModUpdates = false;
    }
  }

  async startModUpdates(id: number | null) {
    const update = id === null ? undefined : this.currentModUpdates.get(id);
    const mod = update?.collection ? this.mods.find((m) => m.id === id) : undefined;
    if (mod && update) {
      this.collectionUpdate = { name: mod.name, update };
      return;
    }
    await this.guard("Couldn't start update", () => api.startModUpdates(id));
  }

  async confirmCollectionUpdate() {
    const pending = this.collectionUpdate;
    this.collectionUpdate = null;
    if (!pending || pending.update.game !== this.game?.id) return;
    const { modId, fileId } = pending.update;
    await this.guard("Couldn't start update", () => api.startModUpdates(modId, fileId));
  }

  async setEnabled(mod: ModView, enabled: boolean) {
    mod.enabled = enabled;
    const ok = await this.guard("Couldn't update mod", () => api.setModEnabled(mod.id, enabled));
    if (ok === undefined) mod.enabled = !enabled;
    else this.scheduleDeploy();
  }

  async reorder(ids: number[]) {
    const byId = new Map(this.mods.map((m) => [m.id, m]));
    this.mods = ids.map((id, i) => ({ ...byId.get(id)!, priority: i }));
    await this.guard("Couldn't reorder", () => api.reorderMods(ids));
    this.scheduleDeploy();
    await this.refreshMods();
  }

  async removeMod(mod: ModView) {
    await this.removeMods([mod]);
  }

  async setModsEnabled(mods: ModView[], enabled: boolean) {
    const action = enabled ? "on" : "off";
    const n = await this.guard(`Couldn't turn the selected mods ${action}`, () =>
      api.setModsEnabled(mods.map((mod) => mod.id), enabled),
    );
    if (n === undefined) return;
    if (n) this.scheduleDeploy(0);
    await this.guard("Couldn't refresh mods", () => this.refreshMods());
    this.toast("ok", n ? `Turned ${n} mod${n === 1 ? "" : "s"} ${action}` : `Selected mods are already ${action}`);
  }

  async removeMods(mods: ModView[]) {
    return this.#runRemoval(() => api.removeMods(mods.map((mod) => mod.id)));
  }

  /** Uninstalls a collection's mods, keeping the ones the backend says to keep. */
  async removeCollection(collection: InstalledCollection) {
    const result = await this.#runRemoval(() => api.collectionRemove(collection.key));
    if (result && !result.failures.length && this.modsCollectionFilter === collection.key) this.modsCollectionFilter = "all";
    return result;
  }

  async #runRemoval(remove: () => Promise<RemoveModsResult>) {
    if (this.#removal || this.switchingGame) return;
    this.#removal = this.#remove(remove);
    try {
      return await this.#removal;
    } finally {
      this.#removal = null;
    }
  }

  async #remove(remove: () => Promise<RemoveModsResult>) {
    const result = await this.guard("Couldn't remove mods", remove);
    if (!result) return;
    if (result.deployment) this.#recordDeployment(result.deployment);
    const n = result.removed.length;
    if (n) this.toast("ok", `Removed ${n} mod${n === 1 ? "" : "s"}`);
    if (result.failures.length) {
      const count = result.failures.length;
      this.toast("error", `Couldn't remove ${count} mod${count === 1 ? "" : "s"}`);
    }
    await this.guard("Couldn't refresh mods", () =>
      Promise.all([this.refreshMods(), this.refreshModUpdates(), this.refreshPlugins()]),
    );
    return result;
  }

  /**
   * Turns an installed collection's mods on or off in the current profile.
   * Off spares what Remove keeps: mods installed separately or another collection uses.
   */
  async setCollectionEnabled(collection: InstalledCollection, enabled: boolean) {
    const action = enabled ? "on" : "off";
    const n = await this.guard(`Couldn't turn ${collection.name} ${action}`, () =>
      api.setModsEnabled(enabled ? collection.modIds : collection.remove, enabled),
    );
    if (n === undefined) return;
    if (n) this.scheduleDeploy(0);
    await this.guard("Couldn't refresh mods", () => this.refreshMods());
    const keptOn = enabled ? 0 : collection.keep.filter((k) => this.mods.some((m) => m.id === k.modId && m.enabled)).length;
    const kept = keptOn
      ? `Kept ${keptOn} mod${keptOn === 1 ? "" : "s"} on that you installed separately or another collection uses.`
      : "";
    this.toast(
      "ok",
      n ? `Turned ${n} mod${n === 1 ? "" : "s"} ${action}` : `${collection.name}'s mods are already ${action}`,
      n ? [collection.name, kept].filter(Boolean).join(". ") : kept || undefined,
    );
  }

  /** Opens Mods showing only this collection's mods. */
  showCollectionMods(collection: InstalledCollection) {
    this.modsCollectionFilter = collection.key;
    this.view = "mods";
  }

  async renameMod(mod: ModView, name: string) {
    const previous = mod.name;
    mod.name = name;
    const ok = await this.guard("Couldn't rename", async () => {
      await api.renameMod(mod.id, name);
      return true;
    });
    if (ok) return;
    // The list may have been reloaded meanwhile, so revert the row it shows now.
    const shown = this.mods.find((row) => row.id === mod.id) ?? mod;
    if (shown.name === name) shown.name = previous;
  }

  async setModsCategory(modIds: number[], categoryId: number) {
    const ok = await this.guard("Couldn't set category", () => api.setModsCategory(modIds, categoryId));
    if (ok !== undefined) await this.refreshMods();
  }

  async createCategory(name: string) {
    const created = await this.guard("Couldn't create category", () => api.createCategory(name));
    if (created) await this.refreshCategories();
    return created;
  }

  async renameCategory(id: number, name: string) {
    const ok = await this.guard("Couldn't rename category", () => api.renameCategory(id, name));
    if (ok !== undefined) {
      await this.refreshCategories();
      await this.refreshMods();
    }
  }

  /** Deploy shortly after the last change so rapid toggles batch into one pass. */
  scheduleDeploy(delay = 700) {
    this.deployDirty = true;
    clearTimeout(this.#deployTimer);
    this.#deployTimer = setTimeout(() => {
      if (this.deploying) this.scheduleDeploy();
      else void this.deploy();
    }, delay);
  }

  /**
   * Runs before the window closes. A scheduled deploy runs now and a running
   * one is awaited, so closing never drops a change the database already has.
   * Returns false to keep the window open after a failed deploy; closing
   * again quits anyway.
   */
  async beforeClose() {
    if (this.#closeFailed || (!this.deployDirty && !this.deploying && !this.#removal)) return true;
    this.closing = true;
    try {
      if (await this.#finishDeployment()) return true;
      this.#closeFailed = true;
      this.toast(
        "error",
        "Firefellow stayed open because deployment failed",
        "Your latest mod changes aren't in the game folder yet. Fix the problem and press Deploy now in Settings, or close Firefellow again to quit anyway.",
      );
      return false;
    } finally {
      this.closing = false;
    }
  }

  async #finishDeployment() {
    if (this.#removal) await this.#removal;
    while (this.deployDirty || this.deploying) {
      if (!(await this.deploy())) return false;
    }
    return true;
  }

  deploy() {
    return (this.#deployment ??= this.#runDeployment());
  }

  /**
   * Removes everything Hearth deployed. A scheduled or failed deploy is
   * dropped first, so the next Play doesn't quietly put the mods back.
   * Returns true when the purge succeeded.
   */
  async purge() {
    clearTimeout(this.#deployTimer);
    if (this.#removal) await this.#removal;
    while (this.#deployment) await this.#deployment;
    clearTimeout(this.#deployTimer);
    // A change made while the purge runs sets this again and deploys as usual.
    const dirty = this.deployDirty;
    this.deployDirty = false;
    try {
      await api.purge();
    } catch (e) {
      this.deployDirty ||= dirty;
      this.toast("error", "Purge failed", errorText(e));
      return false;
    }
    this.lastDeploy = null;
    await this.guard("Couldn't refresh mods", () => Promise.all([this.refreshMods(), this.refreshPlugins(), this.refreshHealth()]));
    return true;
  }

  #recordDeployment(result: DeploySummary) {
    this.lastDeploy = result;
    if (result.preserved.length) {
      this.toast(
        "info",
        `${result.preserved.length} changed file(s) left in place`,
        "They were edited outside Firefellow, so they weren't overwritten.",
      );
    }
    const failed = result.pluginFailures ?? [];
    if (failed.length) {
      const names = failed.slice(0, 3).map((f) => f.name);
      if (failed.length > 3) names.push(`${failed.length - 3} more`);
      const reasons = [...new Set(failed.map((f) => f.reason))];
      this.toast(
        "error",
        `${failed.length} plugin${failed.length === 1 ? "" : "s"} couldn't be switched on`,
        `${names.join(", ")}. ${reasons.join(" ")}`,
      );
    }
  }

  async #runDeployment() {
    clearTimeout(this.#deployTimer);
    this.deploying = true;
    this.deployDirty = false;
    try {
      const r = await api.deploy();
      this.#recordDeployment(r);
      await Promise.all([this.refreshPlugins(), this.refreshMods()]);
      return true;
    } catch (e) {
      this.deployDirty = true;
      this.toast("error", "Deployment failed", errorText(e));
      return false;
    } finally {
      this.deploying = false;
      this.#deployment = null;
    }
  }

  // ---- install -----------------------------------------------------------

  async handleOutcome(o: InstallOutcome | undefined, update = false) {
    if (!o) return;
    if (o.kind === "installed") {
      await this.afterInstall(o.mod);
    } else {
      this.#installDialogs.push({ dialog: o, update });
      this.#showInstallDialog();
    }
  }

  #showInstallDialog() {
    if (this.fomod || this.rootPick || this.duplicate) return;
    const next = this.#installDialogs.shift();
    if (!next) return;
    const { dialog, update } = next;
    if (dialog.kind === "duplicate") {
      this.#updateInstallSession = null;
      this.duplicate = dialog;
    } else if (dialog.kind === "fomod") {
      this.#updateInstallSession = update ? dialog.fomod.session : null;
      this.fomod = dialog.fomod;
    } else if (dialog.kind === "collectionRoot") {
      this.#updateInstallSession = null;
      this.rootPick = dialog.pick;
    } else {
      this.#updateInstallSession = update ? dialog.session : null;
      this.rootPick = { session: dialog.session, name: dialog.name, tree: dialog.tree };
    }
  }

  /** Opens the folder picker for a collection item whose archive needs one. */
  async chooseCollectionRoot(collection: string, key: string) {
    if (this.rootPick?.collection?.session === collection && this.rootPick.collection.key === key) return;
    const choice = await this.guard("Couldn't open the folder choice", () => api.collectionRootChoice(collection, key));
    if (!choice) return;
    this.#installDialogs.push({
      dialog: { kind: "collectionRoot", pick: { ...choice, collection: { session: collection, key } } },
      update: false,
    });
    this.#showInstallDialog();
  }

  async closeInstallDialog(session: string, mod?: ModView) {
    const update = this.#updateInstallSession === session;
    if (this.fomod?.session === session) this.fomod = null;
    if (this.rootPick?.session === session) this.rootPick = null;
    this.#showInstallDialog();
    if (mod && !update) await this.afterInstall(mod);
  }

  /**
   * Answers the "already installed" question. Replace reinstalls over the
   * installed mod (the backend deploys and announces it); Copy installs it
   * again under a new name; Cancel drops the install.
   */
  async resolveDuplicate(choice: "replace" | "copy" | "cancel") {
    const prompt = this.duplicate;
    if (!prompt) return;
    this.duplicate = null;
    if (choice === "cancel") {
      await api.cancelInstall(prompt.session).catch(() => {});
      this.#showInstallDialog();
      return;
    }
    const outcome = await this.guard("Install failed", () => api.installResolveDuplicate(prompt.session, choice));
    if (outcome?.kind === "installed") {
      this.#showInstallDialog();
      if (choice === "replace") await this.refreshMods();
      else await this.afterInstall(outcome.mod);
    } else if (outcome) {
      await this.handleOutcome(outcome, choice === "replace");
    } else {
      this.#showInstallDialog();
    }
  }

  /** Toast, refresh and deploy after any install, mentioning problems found. */
  async afterInstall(mod: ModView) {
    // Mark the deploy pending first, synchronously: until it runs, the game
    // folder doesn't have this mod yet (Play waits on this flag).
    if (mod.game && mod.game !== this.game?.id) {
      this.toast("ok", "Installed", mod.name);
      return;
    }
    this.scheduleDeploy(0);
    await this.refreshMods();
    // Per-mod checks run right after the install; give them a moment.
    await new Promise((r) => setTimeout(r, 400));
    await this.refreshHealth();
    const found = this.health.filter((i) => i.modIds?.includes(mod.id) ?? i.modId === mod.id);
    if (found.length === 0) this.toast("ok", "Installed", mod.name);
    else
      this.toast(
        "info",
        `Installed ${mod.name}`,
        found.length === 1 ? found[0].title : `${found.length} things to check. Open Health in the bottom bar.`,
      );
  }

  #installingFiles = new Set<string>();

  async installFiles(paths: string[]) {
    const game = this.game?.id;
    for (const p of paths) {
      if (game !== this.game?.id) {
        this.toast("info", "Install stopped", "Switch back to the original game to install the remaining files.");
        break;
      }
      if (this.#installingFiles.has(p)) continue;
      this.#installingFiles.add(p);
      try {
        await this.handleOutcome(await this.guard("Install failed", () => api.installArchive(p)));
      } finally {
        this.#installingFiles.delete(p);
      }
    }
  }

  #installingDownloads = new Set<number>();

  async installDownload(id: number) {
    if (this.#installingDownloads.has(id)) return;
    this.#installingDownloads.add(id);
    try {
      await this.handleOutcome(await this.guard("Install failed", () => api.installDownload(id)));
      await this.refreshDownloads();
    } finally {
      this.#installingDownloads.delete(id);
    }
  }

  // ---- Nexus account -----------------------------------------------------

  /** Browser login. The command stays open until Nexus redirects back, or the user cancels. */
  async loginWithNexus() {
    if (this.oauthPending) return;
    this.oauthUrl = "";
    this.oauthPending = true;
    const stop = await listen<string>("nexus-oauth-url", (url) => {
      this.oauthUrl = url;
    });
    try {
      const next = await this.guard("Couldn't sign in to Nexus Mods", () => api.nexusOauthLogin());
      if (!next) return;
      this.state = next;
      this.reauthPrompt = false;
      if (next.nexus) {
        this.toast(
          "ok",
          `Connected as ${next.nexus.name}`,
          next.nexus.isPremium ? "Premium: downloads run on their own." : undefined,
        );
      }
    } finally {
      stop();
      this.oauthPending = false;
      this.oauthUrl = "";
    }
  }

  async cancelNexusLogin() {
    await api.nexusOauthCancel();
  }

  /** Opens the API key page inside Hearth with step-by-step help. */
  connectNexus() {
    this.#viewBeforeGuide = this.view === "browse" ? "mods" : this.view;
    this.nexusGuide = true;
    this.browserTarget = NEXUS_API_KEYS_URL;
    this.view = "browse";
  }

  /** "Paste & connect": uses the key the user just copied. */
  async pasteNexusKey() {
    const s = await this.guard("Couldn't connect", () => api.nexusConnectFromClipboard());
    if (!s) return;
    this.state = s;
    this.nexusGuide = false;
    this.view = this.state.games.some((g) => g.managed) ? this.#viewBeforeGuide : "settings";
    this.toast("ok", `Connected as ${s.nexus?.name}`, s.nexus?.isPremium ? "Premium: downloads run on their own." : undefined);
  }

  cancelNexusGuide() {
    this.nexusGuide = false;
  }

  // ---- collections -------------------------------------------------------

  async previewCollection(input: string) {
    this.collectionLoading = true;
    const p = await this.guard("Couldn't load collection", () => api.collectionPreview(input));
    this.collectionLoading = false;
    if (p) this.collectionPreview = p;
    return p;
  }

  async openCollectionFile(path?: string) {
    let file = path;
    if (!file) {
      if (!isTauri) return;
      const { open } = await import("@tauri-apps/plugin-dialog");
      const picked = await open({
        title: "Open a collection file",
        filters: [{ name: "Collection archive", extensions: ["zip", "7z"] }],
      });
      if (typeof picked !== "string") return;
      file = picked;
    }
    const preview = await this.guard("Couldn't open the collection", () => api.collectionOpenFile(file!));
    if (preview) this.collectionPreview = preview;
  }

  async saveAuthoredCollection(input: SaveCollectionInput) {
    return this.guard("Couldn't save the collection", () => api.saveAuthoredCollection(input));
  }

  async installCollection(optional: string[]) {
    const p = this.collectionPreview;
    if (!p) return;
    const s = await this.guard("Couldn't start install", () =>
      api.collectionInstall(p.slug, p.revision, optional),
    );
    if (s) {
      this.collectionPreview = null;
      if (!this.collections.some((c) => c.session === s.session)) this.collections = [s, ...this.collections];
    }
  }

  // ---- plugins -----------------------------------------------------------

  async setPluginActive(name: string, active: boolean) {
    const r = await this.guard("Couldn't update plugin", () => api.setPluginActive(name, active));
    if (r) this.plugins = r;
  }

  async setPluginOrder(names: string[]) {
    const previous = this.plugins;
    const byName = new Map(previous.map((p) => [p.key ?? p.name, p]));
    this.plugins = names.map((n) => byName.get(n)!);
    const r = await this.guard("Couldn't reorder plugins", () => api.setPluginOrder(names));
    this.plugins = r ?? previous;
  }

  async sortPlugins() {
    const r = await this.guard("Sort failed", () => api.sortPlugins());
    if (r) {
      this.plugins = r;
      this.toast("ok", "Load order sorted");
    }
  }
}

export const app = new App();

/** Two-letter badge for a game: "Skyrim Special Edition" → "SS", "Cyberpunk 2077" → "Cy". */
export function initials(name: string): string {
  const words = name.split(/[\s:]+/).filter((w) => /^[A-Za-z]/.test(w));
  if (words.length >= 2) return (words[0][0] + words[1][0]).toUpperCase();
  const w = words[0] ?? name;
  return w.slice(0, 1).toUpperCase() + w.slice(1, 2).toLowerCase();
}

/** A Unix time as a local clock time, like "3:05 PM". */
export function formatClock(unix: number): string {
  return new Date(unix * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

export function timeAgo(unixSeconds: number): string {
  const s = Math.max(0, Date.now() / 1000 - unixSeconds);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86_400) return `${Math.floor(s / 3600)}h ago`;
  if (s < 86_400 * 30) return `${Math.floor(s / 86_400)}d ago`;
  return new Date(unixSeconds * 1000).toLocaleDateString();
}

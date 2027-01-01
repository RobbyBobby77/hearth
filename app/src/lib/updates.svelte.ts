// Self-updates. Hearth checks the GitHub releases of the Hearth repo in the
// background, downloads a new version quietly, then offers "Restart to
// update". Every installer is signed; the updater refuses anything else.

import { isTauri } from "./api";
import { app } from "./state.svelte";

type Pending = Awaited<ReturnType<typeof import("@tauri-apps/plugin-updater").check>>;

const AUTO_KEY = "hearth.autoUpdate";
const CHECK_EVERY_MS = 6 * 60 * 60 * 1000;

function readAuto(): boolean {
  try {
    return localStorage.getItem(AUTO_KEY) !== "off";
  } catch {
    return true;
  }
}

class Updates {
  /** Download new versions in the background (on by default). */
  auto = $state(readAuto());
  stage = $state<"idle" | "checking" | "downloading" | "ready" | "installing" | "error">("idle");
  version = $state<string | null>(null);
  notes = $state<string | null>(null);
  received = $state(0);
  total = $state<number | null>(null);
  error = $state<string | null>(null);
  lastChecked = $state<Date | null>(null);
  /** Dev builds and browser previews can't update themselves. */
  readonly available = isTauri && !import.meta.env.DEV;

  #pending: Pending = null;
  #timer: ReturnType<typeof setInterval> | undefined;
  #firstCheck: ReturnType<typeof setTimeout> | undefined;

  setAuto(on: boolean) {
    this.auto = on;
    try {
      localStorage.setItem(AUTO_KEY, on ? "on" : "off");
    } catch {
      /* remembered for this session only */
    }
    if (on) this.start();
    else this.#stop();
  }

  #stop() {
    clearTimeout(this.#firstCheck);
    clearInterval(this.#timer);
  }

  /** Called once at startup: first check shortly after launch, then every few hours. */
  start() {
    if (!this.available || !this.auto) return;
    this.#stop();
    this.#firstCheck = setTimeout(() => this.check(false), 8000);
    this.#timer = setInterval(() => this.check(false), CHECK_EVERY_MS);
  }

  /** `manual`: the user clicked "Check for updates", so always report the result. */
  async check(manual: boolean) {
    if (!this.available) {
      if (manual) app.toast("info", "Updates are off in this build", "Development builds don't update themselves.");
      return;
    }
    if (this.stage === "checking" || this.stage === "downloading" || this.stage === "installing") return;
    if (this.stage === "ready") {
      if (manual) app.toast("info", `Firefellow ${this.version} is ready`, "Click \"Restart to update\" in the top bar.");
      return;
    }
    this.stage = "checking";
    this.error = null;
    try {
      const { check } = await import("@tauri-apps/plugin-updater");
      const update = await check();
      this.lastChecked = new Date();
      if (!update) {
        this.stage = "idle";
        if (manual) app.toast("ok", "Firefellow is up to date", `You have the latest version (${app.state?.version ?? ""}).`);
        return;
      }
      this.#pending = update;
      this.version = update.version;
      this.notes = update.body?.trim() || null;
      this.stage = "downloading";
      this.received = 0;
      this.total = null;
      await update.download((e) => {
        if (e.event === "Started") this.total = e.data.contentLength ?? null;
        else if (e.event === "Progress") this.received += e.data.chunkLength;
      });
      this.stage = "ready";
    } catch (e) {
      this.stage = "error";
      this.error = e instanceof Error ? e.message : String(e);
      // Background checks stay quiet (offline is normal); manual ones explain.
      if (manual) app.toast("error", "Couldn't check for updates", "Check your internet connection and try again.");
    }
  }

  /** Something the user would lose by restarting right now, if anything. */
  get busyReason(): string | null {
    if (app.collections.some((c) => ["downloading", "deploying", "ordering"].includes(c.stage))) return "A collection is still installing.";
    if (app.activeDownloads) return `${app.activeDownloads} download${app.activeDownloads > 1 ? "s are" : " is"} still running.`;
    if (app.deploying) return "Firefellow is deploying your mods.";
    return null;
  }

  /** Installs the downloaded update and restarts into it. */
  async install() {
    if (!this.#pending || this.stage !== "ready") return;
    this.stage = "installing";
    try {
      // Finish writing pending mod changes into the game folder first.
      if (app.deployDirty) await app.deploy();
      await this.#pending.install(); // Windows: the installer closes Hearth itself.
      const { relaunch } = await import("@tauri-apps/plugin-process");
      await relaunch();
    } catch (e) {
      this.stage = "ready";
      app.toast("error", "The update didn't install", e instanceof Error ? e.message : String(e));
    }
  }
}

export const updates = new Updates();

// How Hearth's window fits the desktop. On Windows Hearth always draws its
// own title bar. On Linux it depends on the desktop: tiling window managers
// (Hyprland, Sway, i3…) arrange windows themselves, so Hearth shows no window
// buttons and doesn't drag; KDE gets its own title bar by default; other
// desktops keep Hearth's. The choice can be changed in Settings.

import { api, isTauri, listen, type DesktopAppearance } from "./api";
import { setDesktopAppearance } from "./theme";

export type TitleBarChoice = "auto" | "hearth" | "system" | "none";
export type TitleBarMode = Exclude<TitleBarChoice, "auto">;

const KEY = "hearth.titlebar";
const CHOICES: TitleBarChoice[] = ["auto", "hearth", "system", "none"];

function loadTitleBar(): TitleBarChoice {
  try {
    const v = localStorage.getItem(KEY) as TitleBarChoice | null;
    if (v && CHOICES.includes(v)) return v;
  } catch {
    // Storage unavailable: use the automatic choice.
  }
  return "auto";
}

// A first guess so the window buttons don't flash before the backend answers.
const linuxAgent = typeof navigator !== "undefined" && /Linux/.test(navigator.userAgent) && !/Android/.test(navigator.userAgent);

class Desktop {
  linux = $state(linuxAgent);
  /** The desktop has been asked (Linux); until then no window buttons show. */
  known = $state(false);
  appearance = $state<DesktopAppearance>({ tiling: false, nativeTitleBar: false, colorScheme: null, accent: null });
  titleBarChoice = $state<TitleBarChoice>(loadTitleBar());

  /** What the window actually uses. */
  titleBar = $derived<TitleBarMode>(this.resolve(this.titleBarChoice));

  /** What "auto" means on this desktop, for the Settings label. */
  autoTitleBar = $derived<TitleBarMode>(this.resolve("auto"));

  private resolve(choice: TitleBarChoice): TitleBarMode {
    if (!this.linux) return "hearth";
    if (choice !== "auto") return choice;
    if (!this.known) return "none";
    if (this.appearance.tiling) return "none";
    return this.appearance.nativeTitleBar ? "system" : "hearth";
  }

  private applied: boolean | null = null;

  async init(linux: boolean) {
    this.linux = linux;
    if (!linux) return;
    const take = (a: DesktopAppearance) => {
      this.appearance = a;
      this.known = true;
      setDesktopAppearance(a.colorScheme, a.accent);
      void this.applyDecorations();
    };
    try {
      take(await api.desktopAppearance());
      await listen<DesktopAppearance>("desktop-changed", take);
    } catch {
      // Unknown desktop: Hearth keeps its own look.
    } finally {
      this.known = true;
    }
  }

  setTitleBar(choice: TitleBarChoice) {
    this.titleBarChoice = choice;
    try {
      localStorage.setItem(KEY, choice);
    } catch {
      // Not remembered, but still used for this session.
    }
    void this.applyDecorations();
  }

  /** The window starts without decorations (tauri.conf.json); add them only when asked. */
  private async applyDecorations() {
    if (!isTauri || !this.linux) return;
    const want = this.titleBar === "system";
    if (this.applied === want || (this.applied === null && !want)) {
      this.applied = want;
      return;
    }
    this.applied = want;
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    await getCurrentWindow().setDecorations(want).catch(() => {});
  }
}

export const desktop = new Desktop();

// UI themes. A theme is a set of CSS color tokens selected by `data-theme`
// on <html> (see app.css). The choice is a per-device preference, so it lives
// in localStorage and is applied before the first paint (main.ts).

export type ThemeId = "ember" | "frost" | "moss" | "dusk" | "midnight" | "light";
export type ThemeChoice = ThemeId | "system";

export interface ThemeInfo {
  id: ThemeId;
  name: string;
  description: string;
  /** Swatch colors for the picker: background, surface, accent. */
  swatch: [string, string, string];
}

export const THEMES: ThemeInfo[] = [
  { id: "ember", name: "Ember", description: "Warm dark, the default", swatch: ["#0d0e11", "#191c22", "#ff7a3d"] },
  { id: "frost", name: "Frost", description: "Cool dark with ice blue", swatch: ["#0b0e13", "#161b23", "#5aa9ff"] },
  { id: "moss", name: "Moss", description: "Dark with forest green", swatch: ["#0c0f0d", "#171c18", "#5ccf8a"] },
  { id: "dusk", name: "Dusk", description: "Dark with violet", swatch: ["#0e0c13", "#1a1722", "#b48cff"] },
  { id: "midnight", name: "Midnight", description: "Pure black for OLED screens", swatch: ["#000000", "#0e0e0f", "#ff7a3d"] },
  { id: "light", name: "Daylight", description: "Bright and clean", swatch: ["#f3f4f7", "#ffffff", "#e8622a"] },
];

const KEY = "hearth.theme";
const media = typeof window !== "undefined" ? window.matchMedia("(prefers-color-scheme: light)") : null;

export function loadChoice(): ThemeChoice {
  try {
    const v = localStorage.getItem(KEY) as ThemeChoice | null;
    if (v === "system" || THEMES.some((t) => t.id === v)) return v!;
  } catch {
    // Storage unavailable: fall through to the default.
  }
  return "ember";
}

function resolve(choice: ThemeChoice): ThemeId {
  if (choice !== "system") return choice;
  return media?.matches ? "light" : "ember";
}

export function applyTheme(choice: ThemeChoice) {
  const id = resolve(choice);
  const root = document.documentElement;
  if (id === "ember") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", id);
  root.style.colorScheme = id === "light" ? "light" : "dark";
}

export function saveChoice(choice: ThemeChoice) {
  try {
    localStorage.setItem(KEY, choice);
  } catch {
    // Not persisted, but still applied for this session.
  }
  applyTheme(choice);
}

/** Re-applies "system" when Windows switches between light and dark. */
export function watchSystemTheme() {
  media?.addEventListener("change", () => {
    if (loadChoice() === "system") applyTheme("system");
  });
}

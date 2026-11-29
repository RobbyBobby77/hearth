// UI themes. A theme is a set of CSS color tokens selected by `data-theme`
// on <html> (see app.css). The choice is a per-device preference, so it lives
// in localStorage and is applied before the first paint (main.ts).
//
// "system" follows the OS: light or dark, and on Linux the desktop's accent
// colour too (KDE, GNOME and Hyprland publish both through the XDG portal).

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
  // Linux apps are expected to look like the rest of the desktop.
  return onLinux ? "system" : "ember";
}

const onLinux = typeof navigator !== "undefined" && /Linux/.test(navigator.userAgent) && !/Android/.test(navigator.userAgent);

// What the desktop reports (Linux); null leaves the browser's own guess.
let desktopScheme: "dark" | "light" | null = null;
let desktopAccent: string | null = null;

/** Records the desktop's light/dark mode and accent, and re-applies "system". */
export function setDesktopAppearance(scheme: "dark" | "light" | null, accent: string | null) {
  desktopScheme = scheme;
  desktopAccent = accent && /^#[0-9a-f]{6}$/i.test(accent) ? accent : null;
  if (loadChoice() === "system") applyTheme("system");
}

function resolve(choice: ThemeChoice): ThemeId {
  if (choice !== "system") return choice;
  const light = desktopScheme ? desktopScheme === "light" : media?.matches;
  return light ? "light" : "ember";
}

const ACCENT_TOKENS = ["--color-ember", "--color-ember-hi", "--color-ember-lo", "--color-on-accent"];

export function applyTheme(choice: ThemeChoice) {
  const id = resolve(choice);
  const root = document.documentElement;
  if (id === "ember") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", id);
  root.style.colorScheme = id === "light" ? "light" : "dark";
  for (const token of ACCENT_TOKENS) root.style.removeProperty(token);
  if (choice === "system" && desktopAccent) {
    for (const [token, value] of Object.entries(accentTokens(desktopAccent, id === "light"))) root.style.setProperty(token, value);
  }
}

// ---- Accent colours from the desktop, adjusted so text stays readable ----

type Rgb = [number, number, number];
const hex = (c: string): Rgb => [1, 3, 5].map((i) => parseInt(c.slice(i, i + 2), 16)) as Rgb;
const css = (c: Rgb) => "#" + c.map((v) => Math.round(v).toString(16).padStart(2, "0")).join("");
const mix = (a: Rgb, b: Rgb, t: number): Rgb => a.map((v, i) => v + (b[i] - v) * t) as Rgb;
function luminance(c: Rgb) {
  const [r, g, b] = c.map((v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
export function contrast(a: string | Rgb, b: string | Rgb) {
  const [x, y] = [a, b].map((c) => luminance(typeof c === "string" ? hex(c) : c));
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

/** Moves `color` towards `toward` until it reaches `ratio` against `surface`. */
function readable(color: Rgb, surface: Rgb, toward: Rgb, ratio: number): Rgb {
  for (let t = 0; t <= 1; t += 0.05) {
    const c = mix(color, toward, t);
    if (contrast(c, surface) >= ratio) return c;
  }
  return toward;
}

/** The four accent tokens for a desktop accent on the dark or light surfaces. */
export function accentTokens(accent: string, light: boolean): Record<string, string> {
  const white: Rgb = [255, 255, 255];
  const black: Rgb = [0, 0, 0];
  const surface = hex(light ? "#ffffff" : "#191c22");
  const bg = hex(light ? "#ffffff" : "#0d0e11");
  // Accent text and outlines need 4.5:1 on cards, like the built-in themes
  // (aimed a little higher so rounding to hex can't land below it).
  const base = readable(hex(accent), surface, light ? black : white, 4.6);
  const hi = light ? mix(base, black, 0.08) : mix(base, white, 0.25);
  const lo = mix(base, bg, light ? 0.88 : 0.8);
  // Text on accent buttons: whichever of near-black or white reads better.
  const onAccent = contrast(base, "#ffffff") >= contrast(base, "#141414") ? "#ffffff" : "#141414";
  return {
    "--color-ember": css(base),
    "--color-ember-hi": css(hi),
    "--color-ember-lo": css(lo),
    "--color-on-accent": onAccent,
  };
}

export function saveChoice(choice: ThemeChoice) {
  try {
    localStorage.setItem(KEY, choice);
  } catch {
    // Not persisted, but still applied for this session.
  }
  applyTheme(choice);
}

/** Re-applies "system" when the OS switches between light and dark. */
export function watchSystemTheme() {
  media?.addEventListener("change", () => {
    if (loadChoice() === "system") applyTheme("system");
  });
}

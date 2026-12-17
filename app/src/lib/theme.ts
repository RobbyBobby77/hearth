// UI themes. A theme is a set of CSS color tokens selected by `data-theme`
// on <html>. The themes come from Omarchy's palettes; tools/themes/omarchy.mjs
// turns them into themes.generated.css and themes.generated.json. The choice
// is a per-device preference, so it lives in localStorage and is applied
// before the first paint (main.ts).
//
// "system" follows the OS: light or dark, and on Linux the desktop's accent
// colour too (KDE, GNOME and Hyprland publish both through the XDG portal).

import generated from "./themes.generated.json";

export type ThemeId = string;
export type ThemeChoice = ThemeId | "system";

export interface ThemeInfo {
  id: ThemeId;
  name: string;
  description: string;
  light: boolean;
  /** Colors for the picker's miniature: background, card, accent, text. */
  swatch: [string, string, string, string];
  /** Every background accent-colored text can sit on. */
  backgrounds: string[];
}

/** In picker order: the default, the other dark themes, then the light ones. */
export const THEMES = generated.themes as ThemeInfo[];
export const DEFAULT_THEME: ThemeId = generated.default;
/** What "system" uses when the OS is in light mode. */
const LIGHT_THEME: ThemeId = "catppuccin-latte";

// Hearth 0.2.23 and older had six themes of its own. Whoever picked one gets
// the Omarchy theme closest to it.
const RETIRED: Record<string, ThemeId> = {
  ember: "matte-black",
  frost: "nord",
  moss: "everforest",
  dusk: "ethereal",
  midnight: "vantablack",
  light: "catppuccin-latte",
};

const KEY = "hearth.theme";
const media = typeof window !== "undefined" ? window.matchMedia("(prefers-color-scheme: light)") : null;

/** The saved choice, mapping retired theme ids and ignoring unknown ones. */
export function parseChoice(saved: string | null): ThemeChoice | null {
  const choice = saved !== null ? (RETIRED[saved] ?? saved) : null;
  return choice === "system" || THEMES.some((t) => t.id === choice) ? choice : null;
}

export function loadChoice(): ThemeChoice {
  try {
    const choice = parseChoice(localStorage.getItem(KEY));
    if (choice) return choice;
  } catch {
    // Storage unavailable: fall through to the default.
  }
  // Linux apps are expected to look like the rest of the desktop.
  return onLinux ? "system" : DEFAULT_THEME;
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

function resolve(choice: ThemeChoice): ThemeInfo {
  let id = choice;
  if (choice === "system") {
    const light = desktopScheme ? desktopScheme === "light" : media?.matches;
    id = light ? LIGHT_THEME : DEFAULT_THEME;
  }
  return THEMES.find((t) => t.id === id) ?? THEMES.find((t) => t.id === DEFAULT_THEME)!;
}

const ACCENT_TOKENS = ["--color-ember", "--color-ember-hi", "--color-ember-lo", "--color-on-accent"];

export function applyTheme(choice: ThemeChoice) {
  const theme = resolve(choice);
  const root = document.documentElement;
  root.setAttribute("data-theme", theme.id);
  root.style.colorScheme = theme.light ? "light" : "dark";
  for (const token of ACCENT_TOKENS) root.style.removeProperty(token);
  if (choice === "system" && desktopAccent) {
    for (const [token, value] of Object.entries(accentTokens(desktopAccent, theme))) root.style.setProperty(token, value);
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

/** Moves `color` towards `toward` until it reaches `ratio` against every background. */
function readable(color: Rgb, backgrounds: Rgb[], toward: Rgb, ratio: number): Rgb {
  for (let t = 0; t <= 1; t += 0.05) {
    const c = mix(color, toward, t);
    if (backgrounds.every((b) => contrast(c, b) >= ratio)) return c;
  }
  return toward;
}

/** The four accent tokens for a desktop accent on a theme's backgrounds. */
export function accentTokens(accent: string, theme: Pick<ThemeInfo, "light" | "backgrounds">): Record<string, string> {
  const white: Rgb = [255, 255, 255];
  const black: Rgb = [0, 0, 0];
  const { light } = theme;
  const backgrounds = theme.backgrounds.map(hex);
  // Accent text and outlines need 4.5:1 wherever they appear, like the
  // themes' own accents (aimed a little higher so rounding can't land below).
  const base = readable(hex(accent), backgrounds, light ? black : white, 4.6);
  const hi = light ? mix(base, black, 0.08) : mix(base, white, 0.25);
  const lo = mix(base, backgrounds[0], light ? 0.88 : 0.8);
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

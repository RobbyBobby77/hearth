// Builds Hearth's themes from Omarchy's palettes.
//
// Omarchy (https://github.com/basecamp/omarchy, MIT License, Copyright (c)
// David Heinemeier Hansson) ships each theme with a colors.toml. Copies of
// the 24 palettes live in tools/themes/omarchy/ with Omarchy's license. This
// turns them into Hearth's color tokens and checks every text color against
// every background it can sit on, so no theme falls below 4.5:1.
//
//   node tools/themes/omarchy.mjs
//
// It writes app/src/themes.generated.css and app/src/lib/themes.generated.json,
// the default theme's tokens into app/src/app.css (between its markers), and
// for the website docs/assets/themes.css and the theme picker in
// docs/index.html (between its markers). Files whose content hasn't changed
// aren't touched. omarchy.test.mjs fails if any of them is out of date.
//
// To update a palette, copy the theme's colors.toml from Omarchy over
// tools/themes/omarchy/<theme>.toml, update SOURCE, and run this again.

import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const ROOT = fileURLToPath(new URL("../../", import.meta.url));
export const PALETTES = fileURLToPath(new URL("./omarchy/", import.meta.url));
const SOURCE = "basecamp/omarchy@29239a5bd91041f408aa17ce07e92cb4f918c2bb";
export const DEFAULT = "tokyo-night";
const LIGHT_DEFAULT = "catppuccin-latte"; // for a light OS, like the app's "Match Windows"

// Names and one-line descriptions for the picker, in the order it shows them.
export const META = {
  "tokyo-night": ["Tokyo Night", "Night blue, the default"],
  "anduril-bluechip": ["Anduril Bluechip", "Black with electric blue"],
  catppuccin: ["Catppuccin", "Soft mocha with pastels"],
  ethereal: ["Ethereal", "Inky blue with peach text"],
  everforest: ["Everforest", "Calm forest green-gray"],
  gruvbox: ["Gruvbox", "Retro warm browns"],
  hackerman: ["Hackerman", "Terminal green on navy"],
  "jade-horse": ["Jade Horse", "Deep jade green"],
  kanagawa: ["Kanagawa", "Ink wash, muted color"],
  "last-horizon": ["Last Horizon", "Near black, dusty rose"],
  lumon: ["Lumon", "Cold office blues"],
  "matte-black": ["Matte Black", "Matte black with amber"],
  miasma: ["Miasma", "Murky olive and earth"],
  nord: ["Nord", "Arctic blue-gray"],
  "retro-82": ["Retro 82", "Midnight navy, 80s peach"],
  ristretto: ["Ristretto", "Dark roast, warm coral"],
  solitude: ["Solitude", "Quiet slate gray"],
  starship: ["Starship", "Graphite with orange"],
  vantablack: ["Vantablack", "Pure black for OLED screens"],
  "catppuccin-latte": ["Catppuccin Latte", "Light latte with blue"],
  "flexoki-light": ["Flexoki Light", "Warm paper, ink blue"],
  lupine: ["Lupine", "Clean light gray"],
  "rose-pine": ["Rosé Pine", "Soft dawn with pine"],
  white: ["White", "Plain white, black text"],
};

// Hearth uses these for errors, warnings, "Healthy" and notes, so they must
// read as red, amber, green and blue even when a palette's ANSI slots don't.
// [hue window in degrees, palette keys to try, fallback dark, fallback light]
const SEMANTIC = {
  bad: [[335, 20], ["red", "bright_red", "orange"], "#f2737c", "#b42f45"],
  warn: [[25, 58], ["yellow", "bright_yellow", "orange"], "#e6b450", "#8f5a00"],
  ok: [[70, 165], ["green", "bright_green", "cyan"], "#7bcf8f", "#2b7a48"],
  info: [[185, 255], ["blue", "bright_blue", "cyan", "bright_cyan", "accent"], "#7aa8f0", "#2b5fbf"],
};

const TEXT = 4.6; // a little above WCAG AA's 4.5:1 so rounding to hex can't fall below it
const BLACK = [0, 0, 0];
const WHITE = [255, 255, 255];

// ---- Color math. Rounding and modulo follow Python's, which first produced these themes. ----

const rgb = (c) => [0, 2, 4].map((i) => parseInt(c.replace(/^#/, "").slice(i, i + 2), 16));
// Python's round(): halves go to the even neighbour.
function roundHalfEven(v) {
  const f = Math.floor(v);
  const d = v - f;
  return d > 0.5 ? f + 1 : d < 0.5 ? f : f % 2 === 0 ? f : f + 1;
}
export const hexc = (c) => "#" + c.map((v) => Math.max(0, Math.min(255, roundHalfEven(v))).toString(16).padStart(2, "0")).join("");
const hexrgb = (c) => rgb(hexc(c)); // what the CSS will actually hold
const mix = (a, b, t) => a.map((x, i) => x + (b[i] - x) * t);
const mod1 = (x) => {
  let m = x % 1;
  if (m && m < 0) m += 1;
  return m;
};

function lum(c) {
  const ch = (v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  const [r, g, b] = c.map(ch);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

export function contrast(a, b) {
  const x = lum(a), y = lum(b);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

// colorsys.rgb_to_hls and hls_to_rgb, values 0 to 1.
function rgbToHls(r, g, b) {
  const maxc = Math.max(r, g, b), minc = Math.min(r, g, b);
  const sumc = maxc + minc, rangec = maxc - minc;
  const l = sumc / 2;
  if (minc === maxc) return [0, l, 0];
  const s = l <= 0.5 ? rangec / sumc : rangec / (2 - maxc - minc);
  const rc = (maxc - r) / rangec, gc = (maxc - g) / rangec, bc = (maxc - b) / rangec;
  const h = r === maxc ? bc - gc : g === maxc ? 2 + rc - bc : 4 + gc - rc;
  return [mod1(h / 6), l, s];
}
function hlsToRgb(h, l, s) {
  if (s === 0) return [l, l, l];
  const m2 = l <= 0.5 ? l * (1 + s) : l + s - l * s;
  const m1 = 2 * l - m2;
  const v = (hue) => {
    hue = mod1(hue);
    if (hue < 1 / 6) return m1 + (m2 - m1) * hue * 6;
    if (hue < 0.5) return m2;
    if (hue < 2 / 3) return m1 + (m2 - m1) * (2 / 3 - hue) * 6;
    return m1;
  };
  return [v(h + 1 / 3), v(h), v(h - 1 / 3)];
}

/** Hue in degrees, saturation and lightness (0 to 1). */
export function hueSat(c) {
  const [h, l, s] = rgbToHls(...c.map((v) => v / 255));
  return [h * 360, s, l];
}

/** The first color on `path` (a list of stops) whose contrast with `base` reaches `ratio`. */
function along(path, base, ratio, darker) {
  const steps = 200;
  for (let i = 0; i < path.length - 1; i++) {
    for (let k = 0; k <= steps; k++) {
      const c = mix(path[i], path[i + 1], k / steps);
      if ((lum(c) < lum(base)) === darker && contrast(c, base) >= ratio) return c;
    }
  }
  return path[path.length - 1];
}

/** Moves `color` toward `toward` until it reaches `ratio` on every background. */
function readable(color, backgrounds, toward, ratio = TEXT) {
  for (let k = 0; k <= 200; k++) {
    const c = hexrgb(mix(color, toward, k / 200));
    if (backgrounds.every((b) => contrast(c, b) >= ratio)) return c;
  }
  throw new Error(`no readable color from ${hexc(color)} toward ${hexc(toward)}`);
}

/**
 * Changes only the lightness of `color` until it reaches `ratio` on every
 * background. Mixing with white or black would wash colors out; keeping hue
 * and saturation keeps a red recognisably red.
 */
function vivid(color, backgrounds, light, ratio = TEXT) {
  const [h, l, sat] = rgbToHls(...color.map((v) => v / 255));
  for (let k = 0; k <= 200; k++) {
    const nl = light ? l - (l * k) / 200 : l + ((1 - l) * k) / 200;
    const c = hexrgb(hlsToRgb(h, nl, sat).map((v) => v * 255));
    if (backgrounds.every((b) => contrast(c, b) >= ratio)) return c;
  }
  return readable(color, backgrounds, light ? BLACK : WHITE, ratio);
}

const hueGap = (a, b) => {
  const d = Math.abs(a - b) % 360;
  return Math.min(d, 360 - d);
};

/** The palette color for errors, warnings, success or notes, or a fallback that reads as one. */
export function semantic(p, kind, light, mono) {
  const [[lo, hi], keys, darkFallback, lightFallback] = SEMANTIC[kind];
  const [accentHue, accentSat] = hueSat(rgb(p.accent));
  for (const key of keys) {
    if (!(key in p)) continue;
    const [h, s, l] = hueSat(rgb(p[key]));
    const inWindow = lo > hi ? h >= lo || h <= hi : lo <= h && h <= hi;
    // Warnings and errors must not look like the accent, which marks main actions.
    const likeAccent = (kind === "warn" || kind === "bad") && accentSat >= 0.15 && hueGap(h, accentHue) < 15;
    if (inWindow && s >= 0.25 && l >= 0.18 && l <= 0.88 && !likeAccent) return rgb(p[key]);
  }
  const fallback = rgb(light ? lightFallback : darkFallback);
  // Monochrome palettes get quieter status colors that still read as status.
  return mono ? mix(fallback, [128, 128, 128], 0.3) : fallback;
}

/** A faint wash of `color` that `text` still reads on. */
function tinted(color, under, light, text) {
  let amount = light ? 0.88 : 0.82;
  while (amount < 0.99) {
    const lo = hexrgb(mix(color, under, amount));
    if (contrast(text, lo) >= TEXT) return lo;
    amount += 0.01;
  }
  return hexrgb(under);
}

/** Hearth's color tokens for one palette (parsed colors.toml plus its `_id`). */
export function tokens(p) {
  const light = p.mode === "light";
  const base = rgb(p.background);
  const fg = ["bright_foreground", "foreground", "light_foreground"].filter((k) => k in p).map((k) => rgb(p[k]))
    .reduce((best, c) => (contrast(c, base) > contrast(best, base) ? c : best));
  const accent = rgb(p.accent);
  const mono = hueSat(accent)[1] < 0.12 && ["red", "green", "yellow"].filter((k) => k in p).every((k) => hueSat(rgb(p[k]))[1] < 0.15);

  let t;
  if (light) {
    // Cards are the palette's paper color; the page and chrome sit a step darker.
    const dark = rgb(p.dark_background);
    const step = lum(dark) < lum(base) ? dark : mix(base, fg, 0.06);
    const path = [base, step, fg];
    t = {
      raised: along(path, base, 1.06, true),
      bg: along(path, base, 1.1, true),
      hover: along(path, base, 1.14, true),
      panel: along(path, base, 1.17, true),
      "line-soft": along(path, base, 1.24, true),
      line: along(path, base, 1.38, true),
      surface: base,
    };
  } else {
    const lighter = rgb(p.lighter_background);
    const step = lum(lighter) - lum(base) >= 0.004 ? lighter : mix(base, fg, 0.1);
    const path = [base, step, fg];
    t = {
      bg: base,
      panel: along(path, base, 1.05, false),
      raised: along(path, base, 1.2, false),
      "line-soft": along(path, base, 1.2, false),
      hover: along(path, base, 1.3, false),
      line: along(path, base, 1.42, false),
      surface: along(path, base, 1.12, false),
    };
  }
  t = Object.fromEntries(Object.entries(t).map(([k, v]) => [k, hexrgb(v)]));
  const backgrounds = ["bg", "panel", "surface", "raised", "hover"].map((k) => t[k]);
  const worst = (c) => Math.min(...backgrounds.map((b) => contrast(c, b)));

  // Text: fg, then dim, then mute, each a visible step apart.
  t.fg = readable(fg, backgrounds, light ? BLACK : WHITE, 7.0);
  const muteStart = "dark_foreground" in p ? rgb(p.dark_foreground) : mix(t.fg, base, 0.5);
  t.mute = readable(muteStart, backgrounds, t.fg);
  const paletteDim = readable(rgb(p.foreground), backgrounds, t.fg);
  if (hexc(paletteDim) !== hexc(t.fg) && worst(paletteDim) >= worst(t.mute) * 1.25) t.dim = paletteDim;
  // Otherwise halfway (in contrast) between the quiet text and the main text.
  else t.dim = readable(t.mute, backgrounds, t.fg, (worst(t.mute) * worst(t.fg)) ** 0.5);

  const ember = vivid(accent, backgrounds, light);
  t.ember = ember;
  t["ember-hi"] = hexrgb(light ? mix(ember, BLACK, 0.1) : mix(ember, WHITE, 0.18));
  t["ember-lo"] = tinted(ember, light ? t.surface : t.bg, light, t.ember);
  // Text on accent buttons: the theme's own dark (or paper) color when it reads well.
  const onChoices = light ? [t.surface, WHITE, BLACK] : [t.bg, rgb(p.darker_background), BLACK, WHITE];
  const onAccent = (c) => Math.min(contrast(c, t.ember), contrast(c, t["ember-hi"]));
  let on = onChoices.find((c) => onAccent(c) >= TEXT);
  if (!on) {
    t["ember-hi"] = t.ember;
    on = onChoices.reduce((best, c) => (onAccent(c) > onAccent(best) ? c : best));
    if (onAccent(on) < TEXT) throw new Error(`${p._id}: no readable text on the accent`);
  }
  t["on-accent"] = hexrgb(on);

  for (const kind of ["ok", "warn", "bad", "info"]) {
    const color = vivid(semantic(p, kind, light, mono), backgrounds, light);
    t[kind] = color;
    t[`${kind}-lo`] = tinted(color, light ? t.surface : t.bg, light, color);
  }
  t["shadow-pop"] = light
    ? "0 12px 32px -8px rgb(20 24 32 / 0.18), 0 0 0 1px rgb(20 24 32 / 0.06)"
    : "0 12px 32px -8px rgb(0 0 0 / 0.6), 0 0 0 1px rgb(255 255 255 / 0.04)";
  check(p._id, t);
  return { tokens: t, light };
}

/** Fails if any text color is unreadable where it can appear. */
export function check(name, t) {
  const backgrounds = ["bg", "panel", "surface", "raised", "hover"];
  const fail = (what) => {
    throw new Error(`${name}: ${what}`);
  };
  for (const text of ["fg", "dim", "mute", "ember", "ok", "warn", "bad", "info"]) {
    for (const where of backgrounds) {
      const ratio = contrast(t[text], t[where]);
      if (ratio < 4.5) fail(`${text} on ${where} is ${ratio.toFixed(2)}`);
    }
  }
  for (const kind of ["ember", "ok", "warn", "bad", "info"]) if (contrast(t[kind], t[`${kind}-lo`]) < 4.5) fail(`${kind} on its tint`);
  for (const under of [t.ember, t["ember-hi"]]) if (contrast(t["on-accent"], under) < 4.5) fail("text on the accent");
  // Cards and borders stay visible against the page.
  if (contrast(t.surface, t.bg) < 1.05) fail("cards blend into the page");
  if (contrast(t.line, t.surface) < 1.15) fail("borders too faint");
}

const ORDER = ["fg", "dim", "mute", "bg", "panel", "surface", "raised", "hover", "line", "line-soft",
  "ember", "ember-hi", "ember-lo", "on-accent", "ok", "ok-lo", "warn", "warn-lo",
  "bad", "bad-lo", "info", "info-lo"];

function declarations(t, indent) {
  return [...ORDER.map((key) => `${indent}--color-${key}: ${hexc(t[key])};`), `${indent}--shadow-pop: ${t["shadow-pop"]};`].join("\n");
}

/** Reads `key = "value"` lines from colors.toml files. */
export function readPalettes(dir = PALETTES) {
  const palettes = {};
  for (const file of readdirSync(dir).filter((f) => f.endsWith(".toml")).sort()) {
    const id = file.slice(0, -".toml".length);
    const palette = { _id: id };
    for (const line of readFileSync(join(dir, file), "utf8").split(/\r?\n/)) {
      const m = /^([A-Za-z0-9_]+)\s*=\s*"([^"]*)"\s*$/.exec(line);
      if (m) palette[m[1]] = m[2];
    }
    palettes[id] = palette;
  }
  const ids = Object.keys(palettes);
  const missing = Object.keys(META).filter((id) => !ids.includes(id));
  const extra = ids.filter((id) => !(id in META));
  if (missing.length || extra.length) throw new Error(`palettes don't match the list: missing ${missing}, new ${extra}`);
  return palettes;
}

/** Every theme, in picker order. */
export function buildThemes(palettes) {
  return Object.entries(META).map(([id, [name, description]]) => ({ id, name, description, ...tokens(palettes[id]) }));
}

// JSON the way the committed file is laid out: one theme per line, ", " and ": " separators.
const json = (v) => Array.isArray(v) ? `[${v.map(json).join(", ")}]`
  : v && typeof v === "object" ? `{${Object.entries(v).map(([k, x]) => `${JSON.stringify(k)}: ${json(x)}`).join(", ")}}`
  : JSON.stringify(v);

function sitePicker(themes) {
  return themes.map(({ id, name, description, tokens: t }) =>
    `            <label class="theme" style="--t-bg:${hexc(t.bg)};--t-card:${hexc(t.surface)};--t-accent:${hexc(t.ember)};--t-text:${hexc(t.fg)}">`
    + `<input type="radio" name="theme" value="${id}">`
    + '<span class="mini" aria-hidden="true"><i></i><i></i><i></i></span>'
    + `<span class="theme-name">${name}</span><span class="theme-note">${description}</span></label>`).join("\n");
}

/** Replaces what's between two marker lines in `text` (LF line endings). */
function between(text, file, start, end, content) {
  const marker = new RegExp(`(${escapeRe(start)}\\n)[\\s\\S]*?([ \\t]*${escapeRe(end)})`);
  if (!marker.test(text)) throw new Error(`${file} has no ${start} marker`);
  return text.replace(marker, (_, open, close) => `${open}${content}\n${close}`);
}
const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const readLf = (path) => (existsSync(path) ? readFileSync(path, "utf8").replace(/\r\n/g, "\n") : "");

/** Every generated file's expected content (LF line endings), keyed by path from the repository root. */
export function render(themes, root = ROOT) {
  const notice = `/*! Hearth's color themes, built by tools/themes/omarchy.mjs from the palettes in ${SOURCE}.\n`
    + "    Omarchy: Copyright (c) David Heinemeier Hansson, MIT License. Don't edit by hand. */";
  const byId = Object.fromEntries(themes.map((theme) => [theme.id, theme]));
  const app = [notice, ...themes.map(({ id, tokens: t }) => `[data-theme="${id}"] {\n${declarations(t, "  ")}\n}`)];
  const site = [notice, ...themes.map(({ id, light, tokens: t }) => {
    const selector = id === DEFAULT ? `:root,\n[data-theme="${id}"]` : `[data-theme="${id}"]`;
    return `${selector} {\n  color-scheme: ${light ? "light" : "dark"};\n${declarations(t, "  ")}\n}`;
  })];
  // The website: same colors; with no choice made it follows the OS like the app does.
  site.push("@media (prefers-color-scheme: light) {\n  :root:not([data-theme]) {\n    color-scheme: light;\n"
    + `${declarations(byId[LIGHT_DEFAULT].tokens, "    ")}\n  }\n}`);
  const list = themes.map(({ id, name, description, light, tokens: t }) => json({
    id, name, description, light,
    swatch: [t.bg, t.surface, t.ember, t.fg].map(hexc),
    // Everything accent-colored text can sit on, for the Linux desktop accent.
    backgrounds: ["bg", "panel", "surface", "raised", "hover"].map((k) => hexc(t[k])),
  }));
  return {
    "app/src/themes.generated.css": app.join("\n\n") + "\n",
    "app/src/lib/themes.generated.json": `{\n  "default": ${JSON.stringify(DEFAULT)},\n  "themes": [\n${list.map((line) => `    ${line}`).join(",\n")}\n  ]\n}\n`,
    "app/src/app.css": between(readLf(join(root, "app/src/app.css")), "app/src/app.css", "  /* themes:default:start */",
      "/* themes:default:end */", declarations(byId[DEFAULT].tokens, "  ")),
    "docs/assets/themes.css": site.join("\n\n") + "\n",
    "docs/index.html": between(readLf(join(root, "docs/index.html")), "docs/index.html", "<!-- themes:start -->",
      "<!-- themes:end -->", sitePicker(themes)),
  };
}

/** Writes `text`, keeping the file's line endings, unless nothing changed. */
function write(path, text) {
  const old = existsSync(path) ? readFileSync(path, "utf8") : null;
  if (old?.includes("\r\n")) text = text.replace(/\n/g, "\r\n");
  if (text !== old) writeFileSync(path, text);
}

if (process.argv[1] && resolve(process.argv[1]).toLowerCase() === fileURLToPath(import.meta.url).toLowerCase()) {
  const themes = buildThemes(readPalettes());
  for (const [file, text] of Object.entries(render(themes))) write(join(ROOT, file), text);
  console.log(`${themes.length} themes written`);
}

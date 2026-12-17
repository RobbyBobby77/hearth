// node --test tools/themes/omarchy.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { buildThemes, contrast, hexc, hueSat, readPalettes, render, ROOT, tokens } from "./omarchy.mjs";

const palettes = readPalettes();
const themes = buildThemes(palettes);
const BACKGROUNDS = ["bg", "panel", "surface", "raised", "hover"];
const hue = (color) => hueSat(color)[0];
const gap = (a, b) => {
  const d = Math.abs(a - b) % 360;
  return Math.min(d, 360 - d);
};
// Status hue windows, as the generator picks them, with a little room for rounding.
const looksLike = {
  bad: (h) => h >= 330 || h <= 25,
  warn: (h) => h >= 20 && h <= 63,
  ok: (h) => h >= 65 && h <= 170,
  info: (h) => h >= 180 && h <= 260,
};

test("the committed theme files match the palettes", () => {
  for (const [file, expected] of Object.entries(render(themes))) {
    const actual = readFileSync(join(ROOT, file), "utf8").replace(/\r\n/g, "\n");
    assert.equal(actual, expected, `${file} is out of date: run node tools/themes/omarchy.mjs`);
  }
});

test("every theme keeps text readable on every background it can sit on", () => {
  assert.equal(themes.length, 24);
  for (const { id, tokens: t } of themes) {
    for (const text of ["fg", "dim", "mute", "ember", "ok", "warn", "bad", "info"]) {
      for (const where of BACKGROUNDS) assert.ok(contrast(t[text], t[where]) >= 4.5, `${id}: ${text} on ${where}`);
    }
    for (const kind of ["ember", "ok", "warn", "bad", "info"]) assert.ok(contrast(t[kind], t[`${kind}-lo`]) >= 4.5, `${id}: ${kind} on its tint`);
    assert.ok(contrast(t["on-accent"], t.ember) >= 4.5 && contrast(t["on-accent"], t["ember-hi"]) >= 4.5, `${id}: button text`);
  }
});

test("text steps from main to secondary to quiet in every theme", () => {
  for (const { id, tokens: t } of themes) {
    const worst = (c) => Math.min(...BACKGROUNDS.map((b) => contrast(c, t[b])));
    assert.ok(worst(t.fg) > worst(t.dim) && worst(t.dim) > worst(t.mute), `${id}: ${hexc(t.fg)} > ${hexc(t.dim)} > ${hexc(t.mute)}`);
  }
});

test("errors, warnings, success and notes read as red, amber, green and blue in every theme", () => {
  for (const { id, tokens: t } of themes) {
    for (const [kind, ok] of Object.entries(looksLike)) assert.ok(ok(hue(t[kind])), `${id}: ${kind} is ${hexc(t[kind])}`);
  }
});

test("a palette whose color slots don't match their names still gets a green for success", () => {
  // Matte Black's "green" is amber; here every green-ish slot is.
  const amber = "#ffc107";
  const { tokens: t } = tokens({ ...palettes["tokyo-night"], _id: "test", green: amber, bright_green: amber, cyan: amber });
  assert.ok(looksLike.ok(hue(t.ok)), hexc(t.ok));
});

test("warnings don't copy the accent, which marks main actions", () => {
  const peach = "#faa968";
  const { tokens: t } = tokens({ ...palettes["tokyo-night"], _id: "test", accent: peach, yellow: peach, bright_yellow: peach, orange: peach });
  // Every warning-colored slot is the accent, so the standard amber is used instead.
  assert.notEqual(hexc(t.warn), hexc(t.ember));
  assert.ok(gap(hue(t.warn), hue([230, 180, 80])) < 3, hexc(t.warn));
});

test("monochrome themes get quieter status colors that stay distinct", () => {
  for (const id of ["vantablack", "white"]) {
    const t = themes.find((theme) => theme.id === id).tokens;
    const hues = ["bad", "warn", "ok", "info"].map((kind) => hue(t[kind]));
    for (let i = 0; i < hues.length; i++) {
      for (let j = i + 1; j < hues.length; j++) assert.ok(gap(hues[i], hues[j]) > 30, `${id}: status hues ${hues.map(Math.round)}`);
    }
  }
});

test("light palettes become light themes with the page a step darker than its cards", () => {
  for (const { id, light, tokens: t } of themes) {
    assert.equal(light, palettes[id].mode === "light", id);
    if (light) assert.ok(contrast(t.surface, [255, 255, 255]) < contrast(t.bg, [255, 255, 255]), `${id}: cards lighter than the page`);
  }
});

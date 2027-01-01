// node --test app/src/lib/intro.test.mjs  (Node 22.18 or newer runs the .ts import as is)
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { blinkAmount } from "./fireShader.ts";
import { EFFECTS, WORDMARK, introEnabled, setIntroEnabled, themePalette, wordmark } from "./intro.ts";

// A clock and animation frames the tests move by hand.
let clock = 0;
let queued = null;
let ids = 0;
globalThis.window = { devicePixelRatio: 1 };
Object.defineProperty(globalThis, "performance", { value: { now: () => clock }, configurable: true });
globalThis.requestAnimationFrame = (callback) => {
  queued = { id: ++ids, callback };
  return queued.id;
};
globalThis.cancelAnimationFrame = (id) => {
  if (queued?.id === id) queued = null;
};
/** Runs animation frames 16 ms apart until `ms` have passed or none is pending. */
function advance(ms) {
  const end = clock + ms;
  while (queued && clock < end) {
    clock += 16;
    const { callback } = queued;
    queued = null;
    callback(clock);
  }
  clock = Math.max(clock, end);
}

/** A canvas that records what was drawn since it was last cleared. */
function fakeCanvas() {
  const drawn = [];
  const ctx = {
    fillStyle: "",
    globalAlpha: 1,
    clearRect: () => (drawn.length = 0),
    fillRect(x, y, w, h) {
      drawn.push({ x, y, w, h, color: this.fillStyle, alpha: this.globalAlpha });
    },
    fillText(text) {
      drawn.push({ text, color: this.fillStyle });
    },
  };
  return { canvas: { width: 0, height: 0, style: {}, getContext: () => ctx }, drawn };
}

const TOKENS = {
  "--color-bg": "#1a1b26",
  "--color-fg": "#c0caf5",
  "--color-mute": "#8f98c3",
  "--color-ember": "#7aa2f7",
  "--color-ember-hi": "#a0bcff",
  "--color-ok": "#9ece6a",
  "--color-warn": "#e0af68",
  "--color-bad": "#f7768e",
  "--color-info": "#7dcfff",
};
const palette = themePalette({ getPropertyValue: (name) => TOKENS[name] ?? "" });
const css = (rgb) => `rgb(${rgb.join(",")})`;

function played(name, { within = 60_000, fontSize = 20, until = 60_000 } = {}) {
  const { canvas, drawn } = fakeCanvas();
  const mark = wordmark(canvas, palette);
  mark.resize(fontSize);
  const start = clock;
  let finished = null;
  mark.play(name, within, () => (finished = clock - start));
  advance(until);
  return { mark, drawn: [...drawn], finished };
}

test("the website hero renders the Firefellow emblem and wordmark", () => {
  const page = readFileSync(new URL("../../../docs/index.html", import.meta.url), "utf8");
  assert.match(page, /<div class="hero-logo"[^>]*aria-label="Firefellow">/);
  assert.match(page, /src="assets\/firefellow-guy\.png"/);
  assert.match(page, /src="assets\/firefellow-plaque\.png"/);
});

test("every effect ends on the finished wordmark in the theme's colors", () => {
  const blocks = WORDMARK.join("").split("█").length - 1;
  const strokes = [...WORDMARK.join("")].reduce((n, ch) => n + ({ "═": 2, "║": 2, "╔": 4, "╗": 4, "╚": 4, "╝": 4 }[ch] ?? 0), 0);
  let reference;
  for (const name of EFFECTS) {
    const { drawn, finished } = played(name);
    assert.ok(finished !== null, `${name} finishes`);
    assert.equal(drawn.filter((d) => d.color === css(palette.ember)).length, blocks, `${name}: every block in the accent`);
    assert.equal(drawn.filter((d) => d.color === css(palette.mute)).length, strokes, `${name}: every shadow line muted`);
    assert.equal(drawn.length, blocks + strokes, `${name}: nothing else left on screen`);
    reference ??= drawn;
    assert.deepEqual(drawn, reference, `${name} ends like the others`);
  }
});

test("every effect animates before it finishes", () => {
  const { drawn: finished } = played("sweep");
  for (const name of EFFECTS) {
    const { drawn: early } = played(name, { until: 700 });
    assert.ok(early.length > 0, `${name} draws something by 0.7 s`);
    assert.notDeepEqual(early, finished, `${name} is still moving at 0.7 s`);
  }
});

test("a long effect is sped up to fit, a short one keeps its pace", () => {
  const { finished: matrix } = played("matrix", { within: 2200 });
  assert.ok(matrix >= 2200 && matrix <= 2300, `matrix (3.6 s) finished after ${matrix} ms`);
  const { finished: sweep } = played("sweep", { within: 2200 });
  assert.ok(sweep >= 1900 && sweep <= 2000, `sweep (1.9 s) finished after ${sweep} ms`);
});

test("stopping leaves the frame as it is and never finishes", () => {
  const { canvas, drawn } = fakeCanvas();
  const mark = wordmark(canvas, palette);
  mark.resize(20);
  let finished = false;
  mark.play("burn", 2200, () => (finished = true));
  advance(500);
  const frame = [...drawn];
  mark.stop();
  assert.equal(queued, null, "no frame is pending");
  advance(5000);
  assert.equal(finished, false);
  assert.deepEqual(drawn, frame);
});

test("neighbouring blocks meet on whole pixels at any size", () => {
  window.devicePixelRatio = 1.25;
  try {
    for (const fontSize of [12, 13, 17.5, 30]) {
      const { drawn } = played("sweep", { fontSize });
      const blocks = drawn.filter((d) => d.color === css(palette.ember));
      for (const d of blocks) assert.ok([d.x, d.y, d.w, d.h].every(Number.isInteger), `whole pixels at ${fontSize}px`);
      // The first column is a block in the top five rows, and the first row starts with two.
      const column = blocks.filter((d) => d.x === 0).sort((a, b) => a.y - b.y);
      assert.equal(column.length, 5);
      for (let i = 1; i < column.length; i++) assert.equal(column[i - 1].y + column[i - 1].h, column[i].y, "no gap or overlap down");
      const [first, second] = blocks.filter((d) => d.y === 0).sort((a, b) => a.x - b.x);
      assert.equal(first.x + first.w, second.x, "no gap or overlap across");
    }
  } finally {
    window.devicePixelRatio = 1;
  }
});

test("theme colors come from the CSS tokens", () => {
  assert.deepEqual(palette.bg, [0x1a, 0x1b, 0x26]);
  assert.deepEqual(palette["ember-hi"], [0xa0, 0xbc, 0xff]);
  const odd = themePalette({ getPropertyValue: (name) => ({ "--color-fg": " #abc", "--color-bad": "rgb(1 2 3)" })[name] ?? "" });
  assert.deepEqual(odd.fg, [0xaa, 0xbb, 0xcc]);
  assert.deepEqual(odd.bad, [136, 136, 136], "an unreadable token falls back to gray");
});

test("firefellow eye blinks stay open most of the time and close briefly", () => {
  assert.equal(blinkAmount(0.5), 0);
  assert.equal(blinkAmount(2.0), 0);
  assert.ok(blinkAmount(2.89) > 0.9, "primary blink peaks near closed");
  assert.equal(blinkAmount(3.5), 0);
  // Second cycle (cycle % 3 === 1) includes a quick double-blink
  assert.ok(blinkAmount(4.1 + 3.18) > 0.9, "double-blink peaks near closed");
});

test("the intro is on unless turned off", () => {
  const saved = new Map();
  const storage = { getItem: (key) => saved.get(key) ?? null, setItem: (key, value) => saved.set(key, String(value)) };
  Object.defineProperty(globalThis, "localStorage", { value: storage, configurable: true });
  assert.equal(introEnabled(), true);
  setIntroEnabled(false);
  assert.equal(saved.get("hearth.intro"), "off");
  assert.equal(introEnabled(), false);
  setIntroEnabled(true);
  assert.equal(saved.get("hearth.intro"), "on");
  assert.equal(introEnabled(), true);
  Object.defineProperty(globalThis, "localStorage", { get() { throw new Error("storage disabled"); }, configurable: true });
  assert.equal(introEnabled(), true);
  assert.doesNotThrow(() => setIntroEnabled(false));
});

// The intro that plays when Hearth opens: the HEARTH wordmark drawn by one of
// seven terminal text effects, the way Omarchy's screensaver animates its
// logo. The website's hero plays the same effects (docs/assets/intro.js).
//
// Like a terminal, it draws block and box characters as exact shapes on a
// canvas, so neighbouring blocks join without seams. Colors come from the
// theme in use.

/** The wordmark, in the ANSI Shadow figlet style. */
export const WORDMARK = [
  "██╗  ██╗███████╗ █████╗ ██████╗ ████████╗██╗  ██╗",
  "██║  ██║██╔════╝██╔══██╗██╔══██╗╚══██╔══╝██║  ██║",
  "███████║█████╗  ███████║██████╔╝   ██║   ███████║",
  "██╔══██║██╔══╝  ██╔══██║██╔══██╗   ██║   ██╔══██║",
  "██║  ██║███████╗██║  ██║██║  ██║   ██║   ██║  ██║",
  "╚═╝  ╚═╝╚══════╝╚═╝  ╚═╝╚═╝  ╚═╝   ╚═╝   ╚═╝  ╚═╝",
];

const KEY = "hearth.intro";

/** Whether the intro plays when Hearth opens: a per-device choice, on by default. */
export function introEnabled(): boolean {
  try {
    return localStorage.getItem(KEY) !== "off";
  } catch {
    return true;
  }
}

export function setIntroEnabled(on: boolean) {
  try {
    localStorage.setItem(KEY, on ? "on" : "off");
  } catch {
    // Storage unavailable: the intro keeps playing.
  }
}

export type Rgb = [number, number, number];
type Tone = "bg" | "fg" | "mute" | "ember" | "ember-hi" | "ok" | "warn" | "bad" | "info";
export type Palette = Record<Tone, Rgb>;
const TONES: Tone[] = ["bg", "fg", "mute", "ember", "ember-hi", "ok", "warn", "bad", "info"];

function rgb(value: string): Rgb {
  let hex = value.trim().replace("#", "");
  if (/^[0-9a-f]{3}$/i.test(hex)) hex = [...hex].map((digit) => digit + digit).join("");
  return /^[0-9a-f]{6}$/i.test(hex) ? ([0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16)) as Rgb) : [136, 136, 136];
}

/** The theme's colors, read from its CSS tokens. */
export function themePalette(style: CSSStyleDeclaration): Palette {
  return Object.fromEntries(TONES.map((tone) => [tone, rgb(style.getPropertyValue(`--color-${tone}`))])) as Palette;
}

export const EFFECTS = ["burn", "decrypt", "pour", "rain", "beams", "matrix", "sweep"] as const;
export type EffectName = (typeof EFFECTS)[number];

export interface Wordmark {
  /** Sizes the canvas for a font size in CSS pixels and redraws it. */
  resize(fontSize: number): void;
  /** Plays an effect, sped up if needed to finish within `within` milliseconds. */
  play(name: EffectName, within: number, done?: () => void): void;
  /** Stops a running effect where it is. */
  stop(): void;
  /** Width and height of the wordmark in cells. */
  readonly cols: number;
  readonly rows: number;
}

interface Cell {
  r: number;
  c: number;
  ch: string;
  shown: string;
  color: string;
  at: number;
  tick: number;
  noise: string;
  hue: Rgb;
  speed: number;
}

interface Effect {
  duration: number;
  setup?: () => void;
  frame: (t: number) => void;
}

const FACE = "█";
const NOISE = "░▒▓█▀▄■◆◇●○╬╫╪┼╳/\\|=+*#%@";
const SHADE: Record<string, number> = { "░": 0.25, "▒": 0.5, "▓": 0.75 };
const rand = Math.random;
const pick = (text: string) => text[Math.floor(rand() * text.length)];
const clamp = (t: number) => Math.min(1, Math.max(0, t));
const mix = (a: Rgb, b: Rgb, t: number): Rgb => a.map((v, i) => Math.round(v + (b[i] - v) * clamp(t))) as Rgb;
function along(stops: Rgb[], t: number): Rgb {
  const at = clamp(t) * (stops.length - 1);
  const i = Math.min(stops.length - 2, Math.floor(at));
  return mix(stops[i], stops[i + 1], at - i);
}

export function wordmark(canvas: HTMLCanvasElement, palette: Palette, lines: string[] = WORDMARK): Wordmark {
  const rows = lines.length;
  const cols = Math.max(...lines.map((line) => line.length));
  const ctx = canvas.getContext("2d");

  // One cell per character, so an effect can draw anything anywhere.
  const cells: Cell[] = [];
  for (let r = 0; r < rows; r++) {
    for (let c = 0; c < cols; c++) {
      cells.push({ r, c, ch: lines[r][c] ?? " ", shown: " ", color: "", at: 0, tick: 0, noise: " ", hue: palette.mute, speed: 0 });
    }
  }
  const letters = cells.filter((cell) => cell.ch !== " ");

  // Cells are 0.6 by 1.12 of the font size, in device pixels.
  let size = { w: 0, h: 0, font: "" };
  function resize(fontSize: number) {
    const dpr = window.devicePixelRatio || 1;
    canvas.style.width = `${cols * fontSize * 0.6}px`;
    canvas.style.height = `${rows * fontSize * 1.12}px`;
    canvas.width = Math.round(cols * fontSize * 0.6 * dpr);
    canvas.height = Math.round(rows * fontSize * 1.12 * dpr);
    size = {
      w: fontSize * 0.6 * dpr,
      h: fontSize * 1.12 * dpr,
      font: `${Math.round(fontSize * dpr)}px "Cascadia Mono", Consolas, "DejaVu Sans Mono", monospace`,
    };
    render();
  }

  // Shapes for the characters the effects use; anything else is drawn as text.
  function shape(g: CanvasRenderingContext2D, ch: string, c: number, r: number) {
    const x0 = Math.round(c * size.w), x1 = Math.round((c + 1) * size.w);
    const y0 = Math.round(r * size.h), y1 = Math.round((r + 1) * size.h);
    const w = x1 - x0, h = y1 - y0;
    const t = Math.max(1, Math.round(h / 14));
    const gap = Math.max(t, Math.round(w / 6));
    const cx = x0 + Math.round(w / 2), cy = y0 + Math.round(h / 2);
    // Double lines run at a and b (horizontal) and ax and bx (vertical).
    const a = cy - gap, b = cy + gap, ax = cx - gap, bx = cx + gap;
    const rect = (x: number, y: number, rw: number, rh: number) => g.fillRect(x, y, rw, rh);
    switch (ch) {
      case "█": return rect(x0, y0, w, h);
      case "▀": return rect(x0, y0, w, Math.round(h / 2));
      case "▄": return rect(x0, y0 + Math.round(h / 2), w, h - Math.round(h / 2));
      case "░": case "▒": case "▓":
        g.globalAlpha = SHADE[ch];
        rect(x0, y0, w, h);
        g.globalAlpha = 1;
        return;
      case "─": return rect(x0, cy - Math.floor(t / 2), w, t);
      case "━": return rect(x0, cy - t, w, t * 2);
      case "═": rect(x0, a, w, t); return rect(x0, b, w, t);
      case "║": rect(ax, y0, t, h); return rect(bx, y0, t, h);
      case "╔": rect(ax, a, x1 - ax, t); rect(ax, a, t, y1 - a); rect(bx, b, x1 - bx, t); return rect(bx, b, t, y1 - b);
      case "╗": rect(x0, a, bx + t - x0, t); rect(bx, a, t, y1 - a); rect(x0, b, ax + t - x0, t); return rect(ax, b, t, y1 - b);
      case "╚": rect(ax, y0, t, b + t - y0); rect(ax, b, x1 - ax, t); rect(bx, y0, t, a + t - y0); return rect(bx, a, x1 - bx, t);
      case "╝": rect(bx, y0, t, b + t - y0); rect(x0, b, bx + t - x0, t); rect(ax, y0, t, a + t - y0); return rect(x0, a, ax + t - x0, t);
      default:
        g.font = size.font;
        g.textAlign = "center";
        g.textBaseline = "middle";
        g.fillText(ch, x0 + w / 2, y0 + h / 2);
    }
  }
  function render() {
    if (!ctx) return;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    for (const cell of cells) {
      if (cell.shown === " ") continue;
      ctx.fillStyle = cell.color;
      shape(ctx, cell.shown, cell.c, cell.r);
    }
  }

  const final = (cell: Cell) => (cell.ch === FACE ? palette.ember : palette.mute);
  function draw(cell: Cell, ch: string, color?: Rgb | null) {
    cell.shown = ch;
    cell.color = color ? `rgb(${color.join(",")})` : "";
  }
  function settle() {
    for (const cell of cells) draw(cell, cell.ch, cell.ch === " " ? null : final(cell));
    render();
  }
  // Effects that move characters build a frame first, then draw every cell.
  function paint(frame: Map<number, [string, Rgb]>) {
    cells.forEach((cell, i) => {
      const hit = frame.get(i);
      draw(cell, hit ? hit[0] : " ", hit ? hit[1] : null);
    });
  }
  // After an effect places a character: a bright flash that cools to its color.
  const cool = (cell: Cell, since: number, from = palette.fg) => (since < 140 ? from : mix(from, final(cell), (since - 140) / 380));

  // ---- Effects (t is milliseconds since the effect started) ----
  let starts: number[] = [];
  let streams: { at: number; speed: number }[] = [];
  const effects: Record<EffectName, Effect> = {
    burn: {
      duration: 3100,
      setup() {
        for (const cell of letters) cell.at = (rows - 1 - cell.r) * 230 + (Math.abs(cell.c - cols / 2) / cols) * 500 + rand() * 260;
      },
      frame(t) {
        const fire = [palette.fg, palette.warn, palette.bad, palette.ember];
        const unlit = mix(palette.bg, palette.mute, 0.35);
        for (const cell of letters) {
          const since = t - cell.at;
          if (since < 0) draw(cell, cell.ch, unlit);
          else if (since < 650) draw(cell, rand() < 0.35 ? pick("▓▒░█") : cell.ch, along(fire, since / 650));
          else draw(cell, cell.ch, mix(palette.ember, final(cell), (since - 650) / 400));
        }
      },
    },
    decrypt: {
      duration: 3000,
      setup() {
        for (const cell of letters) Object.assign(cell, { at: 300 + (cell.c / cols) * 1500 + rand() * 600, tick: -1e9 });
      },
      frame(t) {
        for (const cell of letters) {
          if (t >= cell.at) draw(cell, cell.ch, cool(cell, t - cell.at));
          else {
            if (t - cell.tick > 80) Object.assign(cell, { tick: t, noise: pick(NOISE), hue: mix(palette.mute, palette.ember, rand() * 0.7) });
            draw(cell, cell.noise, cell.hue);
          }
        }
      },
    },
    pour: {
      duration: 2600,
      setup() {
        for (const cell of letters) cell.at = (rows - 1 - cell.r) * 260 + (cell.c / cols) * 380;
      },
      frame(t) {
        const frame = new Map<number, [string, Rgb]>();
        for (const cell of letters) {
          const p = (t - cell.at) / 420;
          if (p < 0) continue;
          const row = p >= 1 ? cell.r : Math.floor(-1 + (cell.r + 1) * p * p);
          if (row >= 0) frame.set(row * cols + cell.c, [cell.ch, p >= 1 ? cool(cell, t - cell.at - 420, palette["ember-hi"]) : palette["ember-hi"]]);
        }
        paint(frame);
      },
    },
    rain: {
      duration: 2700,
      setup() {
        for (const cell of letters) Object.assign(cell, { at: rand() * 1600, speed: 0.012 + rand() * 0.01 });
      },
      frame(t) {
        const frame = new Map<number, [string, Rgb]>();
        for (const cell of letters) {
          if (t < cell.at) continue;
          const landed = cell.at + cell.r / cell.speed;
          const row = Math.min(cell.r, Math.floor((t - cell.at) * cell.speed));
          frame.set(row * cols + cell.c, [cell.ch, t < landed ? palette.info : cool(cell, t - landed, palette.info)]);
        }
        paint(frame);
      },
    },
    beams: {
      duration: 2200,
      setup() {
        starts = Array.from({ length: rows }, (_, r) => r * 140 + rand() * 120);
      },
      frame(t) {
        for (const cell of cells) {
          const pos = cell.r % 2 ? cols - 1 - cell.c : cell.c;
          const behind = (t - starts[cell.r]) * 0.06 - pos;
          if (behind < 0) draw(cell, " ");
          else if (behind < 1.5) draw(cell, cell.ch === " " ? "━" : cell.ch, palette.fg);
          else if (cell.ch === " ") draw(cell, behind < 7 ? "─" : " ", behind < 7 ? mix(palette["ember-hi"], palette.bg, behind / 7) : null);
          else draw(cell, cell.ch, mix(palette.fg, final(cell), (behind - 1.5) / 10));
        }
      },
    },
    matrix: {
      duration: 3600,
      setup() {
        streams = Array.from({ length: cols }, () => ({ at: rand() * 900, speed: 0.008 + rand() * 0.008 }));
        for (const cell of cells) {
          const stream = streams[cell.c];
          Object.assign(cell, { at: stream.at + cell.r / stream.speed + 500 + rand() * 900, tick: -1e9 });
        }
      },
      frame(t) {
        for (const cell of cells) {
          const stream = streams[cell.c];
          const depth = (t - stream.at) * stream.speed - cell.r;
          if (cell.ch !== " " && t >= cell.at) draw(cell, cell.ch, cool(cell, t - cell.at, palette.ok));
          else if (depth < 0 || (cell.ch === " " && depth > 4)) draw(cell, " ");
          else {
            if (depth < 1 || t - cell.tick > 120) Object.assign(cell, { tick: t, noise: pick(NOISE) });
            draw(cell, cell.noise, depth < 1 ? palette.fg : mix(palette.ok, palette.bg, cell.ch === " " ? depth / 5 : 0.25));
          }
        }
      },
    },
    sweep: {
      duration: 1900,
      frame(t) {
        const band = 8;
        const front = (t / 1400) * (cols + rows * 2 + band);
        const shine = [palette.fg, palette["ember-hi"], palette.info];
        for (const cell of letters) {
          const d = front - (cell.c + cell.r * 2);
          if (d < 0) draw(cell, " ");
          else draw(cell, cell.ch, d < band ? along(shine, d / band) : mix(palette.info, final(cell), (d - band) / 12));
        }
      },
    },
  };

  // ---- Playback, at about 30 frames a second like a terminal ----
  let raf = 0;
  function stop() {
    cancelAnimationFrame(raf);
    raf = 0;
  }
  function play(name: EffectName, within: number, done?: () => void) {
    stop();
    const effect = effects[name];
    const speed = Math.max(1, effect.duration / within);
    for (const cell of cells) draw(cell, " ");
    effect.setup?.();
    const started = performance.now();
    let drawn = -Infinity;
    const tick = (now: number) => {
      if (now - drawn >= 33) {
        drawn = now;
        const t = (now - started) * speed;
        if (t >= effect.duration) {
          raf = 0;
          settle();
          done?.();
          return;
        }
        effect.frame(t);
        render();
      }
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
  }

  return { resize, play, stop, cols, rows };
}

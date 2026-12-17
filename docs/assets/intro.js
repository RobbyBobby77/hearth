// The hero's ASCII wordmark, animated the way Omarchy's screensaver animates
// its logo with terminal text effects: one effect plays, the finished wordmark
// holds for a few seconds, then another effect redraws it. It only runs while
// on screen and can be paused; with reduced motion it stays still. Colors
// follow the page's theme.
//
// Like a terminal, it draws block and box characters as exact shapes on a
// canvas, so neighbouring blocks join without seams. Without JavaScript the
// plain-text wordmark in the page shows instead.
(() => {
  const art = document.querySelector(".ascii");
  if (!art) return;
  const toggle = document.querySelector(".ascii-toggle");
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  const lines = art.textContent.split("\n").filter((line) => line.trim());
  const rows = lines.length;
  const cols = Math.max(...lines.map((line) => line.length));
  const FACE = "█";
  const HOLD = 6500;
  const rand = Math.random;
  const pick = (text) => text[Math.floor(rand() * text.length)];
  const NOISE = "░▒▓█▀▄■◆◇●○╬╫╪┼╳/\\|=+*#%@";

  // One cell per character, so an effect can draw anything anywhere.
  const cells = [];
  for (let r = 0; r < rows; r++) {
    for (let c = 0; c < cols; c++) cells.push({ r, c, ch: lines[r][c] ?? " ", shown: " ", color: "" });
  }
  const letters = cells.filter((cell) => cell.ch !== " ");

  const canvas = document.createElement("canvas");
  canvas.className = "ascii-canvas";
  canvas.setAttribute("aria-hidden", "true");
  art.after(canvas);
  art.hidden = true;
  const ctx = canvas.getContext("2d");
  let size = { w: 0, h: 0, font: "" };
  // Cells are 0.6 by 1.12 of the text's font size, in device pixels.
  function measure() {
    const fs = parseFloat(getComputedStyle(art).fontSize) || 16;
    const dpr = window.devicePixelRatio || 1;
    canvas.style.width = `${cols * fs * 0.6}px`;
    canvas.style.height = `${rows * fs * 1.12}px`;
    canvas.width = Math.round(cols * fs * 0.6 * dpr);
    canvas.height = Math.round(rows * fs * 1.12 * dpr);
    size = { w: fs * 0.6 * dpr, h: fs * 1.12 * dpr, font: `${Math.round(fs * dpr)}px "Cascadia Mono", Consolas, "DejaVu Sans Mono", monospace` };
    render();
  }

  // Shapes for the characters the effects use; anything else is drawn as text.
  const SHADE = { "░": 0.25, "▒": 0.5, "▓": 0.75 };
  function shape(ch, c, r) {
    const x0 = Math.round(c * size.w), x1 = Math.round((c + 1) * size.w);
    const y0 = Math.round(r * size.h), y1 = Math.round((r + 1) * size.h);
    const w = x1 - x0, h = y1 - y0;
    const t = Math.max(1, Math.round(h / 14));
    const g = Math.max(t, Math.round(w / 6));
    const cx = x0 + Math.round(w / 2), cy = y0 + Math.round(h / 2);
    // Double lines run at a and b (horizontal) and ax and bx (vertical).
    const a = cy - g, b = cy + g, ax = cx - g, bx = cx + g;
    const rect = (x, y, rw, rh) => ctx.fillRect(x, y, rw, rh);
    switch (ch) {
      case "█": return rect(x0, y0, w, h);
      case "▀": return rect(x0, y0, w, Math.round(h / 2));
      case "▄": return rect(x0, y0 + Math.round(h / 2), w, h - Math.round(h / 2));
      case "░": case "▒": case "▓":
        ctx.globalAlpha = SHADE[ch];
        rect(x0, y0, w, h);
        ctx.globalAlpha = 1;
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
        ctx.font = size.font;
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillText(ch, x0 + w / 2, y0 + h / 2);
    }
  }
  function render() {
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    for (const it of cells) {
      if (it.shown === " ") continue;
      ctx.fillStyle = it.color;
      shape(it.shown, it.c, it.r);
    }
  }

  // ---- Colors from the theme ----
  let palette;
  const rgb = (value) => {
    const hex = value.trim().replace("#", "");
    return /^[0-9a-f]{6}$/i.test(hex) ? [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16)) : [136, 136, 136];
  };
  function readPalette() {
    const style = getComputedStyle(document.documentElement);
    palette = Object.fromEntries(["bg", "fg", "mute", "ember", "ember-hi", "ok", "warn", "bad", "info"]
      .map((name) => [name, rgb(style.getPropertyValue(`--color-${name}`))]));
  }
  const clamp = (t) => Math.min(1, Math.max(0, t));
  const mix = (a, b, t) => a.map((v, i) => Math.round(v + (b[i] - v) * clamp(t)));
  const along = (stops, t) => {
    const at = clamp(t) * (stops.length - 1);
    const i = Math.min(stops.length - 2, Math.floor(at));
    return mix(stops[i], stops[i + 1], at - i);
  };
  const final = (cell) => (cell.ch === FACE ? palette.ember : palette.mute);

  function draw(cell, ch, color) {
    cell.shown = ch;
    cell.color = color ? `rgb(${color.join(",")})` : "";
  }
  function settle() {
    readPalette();
    for (const cell of cells) draw(cell, cell.ch, cell.ch === " " ? null : final(cell));
    render();
  }
  // Effects that move characters build a frame first, then draw every cell.
  function paint(frame) {
    cells.forEach((cell, i) => {
      const hit = frame.get(i);
      draw(cell, hit ? hit[0] : " ", hit ? hit[1] : null);
    });
  }
  // After an effect places a character: a bright flash that cools to its color.
  const cool = (cell, since, from = palette.fg) => (since < 140 ? from : mix(from, final(cell), (since - 140) / 380));

  // ---- Effects (t is milliseconds since the effect started) ----
  const effects = {
    burn: {
      duration: 3100,
      setup() {
        for (const cell of letters) cell.at = (rows - 1 - cell.r) * 230 + (Math.abs(cell.c - cols / 2) / cols) * 500 + rand() * 260;
      },
      frame(t) {
        const fire = [palette.fg, palette.warn, palette.bad, palette.ember];
        const unlit = mix(palette.bg, palette.mute, 0.35);
        for (const cell of cells) {
          if (cell.ch === " ") continue;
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
        const frame = new Map();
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
        const frame = new Map();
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
        this.starts = Array.from({ length: rows }, (_, r) => r * 140 + rand() * 120);
      },
      frame(t) {
        for (const cell of cells) {
          const pos = cell.r % 2 ? cols - 1 - cell.c : cell.c;
          const behind = (t - this.starts[cell.r]) * 0.06 - pos;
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
        this.streams = Array.from({ length: cols }, () => ({ at: rand() * 900, speed: 0.008 + rand() * 0.008 }));
        for (const cell of cells) {
          const stream = this.streams[cell.c];
          Object.assign(cell, { at: stream.at + cell.r / stream.speed + 500 + rand() * 900, tick: -1e9 });
        }
      },
      frame(t) {
        for (const cell of cells) {
          const stream = this.streams[cell.c];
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

  // ---- Playback ----
  let effect = null;
  let last = "";
  let started = 0;
  let drawn = 0;
  let raf = 0;
  let timer = 0;
  let paused = false;
  let onScreen = true;

  function play(name) {
    cancelAnimationFrame(raf);
    readPalette();
    effect = effects[name];
    last = name;
    for (const cell of cells) draw(cell, " ");
    effect.setup?.();
    started = drawn = performance.now();
    raf = requestAnimationFrame(tick);
  }
  function tick(now) {
    // About 30 frames a second, like a terminal.
    if (now - drawn >= 33) {
      drawn = now;
      const t = now - started;
      if (t >= effect.duration) return stop(true);
      effect.frame(t);
      render();
    }
    raf = requestAnimationFrame(tick);
  }
  function stop(next) {
    cancelAnimationFrame(raf);
    clearTimeout(timer);
    effect = null;
    settle();
    if (next && !paused && onScreen && !still.matches) {
      timer = setTimeout(() => play(pick(Object.keys(effects).filter((name) => name !== last))), HOLD);
    }
  }
  function resume() {
    if (!paused && onScreen && !still.matches && !effect) play(last ? pick(Object.keys(effects).filter((name) => name !== last)) : "burn");
  }

  toggle?.addEventListener("click", () => {
    paused = !paused;
    toggle.textContent = paused ? "Play animation" : "Pause animation";
    if (paused) stop(false);
    else resume();
  });
  const motion = () => {
    if (toggle) toggle.hidden = still.matches;
    if (still.matches) stop(false);
    else resume();
  };
  still.addEventListener("change", motion);
  new IntersectionObserver(([entry]) => {
    onScreen = entry.isIntersecting;
    if (!onScreen) stop(false);
    else resume();
  }).observe(canvas);
  // A new theme recolors the finished wordmark; a running effect picks it up next time.
  addEventListener("hearth-theme", () => {
    if (!effect) settle();
  });
  new ResizeObserver(measure).observe(canvas.parentElement);
  measure();
  settle();
  motion();
})();

// Pointer-driven list reordering. HTML5 drag-and-drop is avoided on purpose:
// Tauri's native file-drop handler (used for installing archives) disables it
// inside the webview.
//
// The row selector must match the dragged list's rows in display order within
// the scroll container passed to `start`.

export class Reorder<K> {
  /** Key of the row being dragged, or null. */
  dragging = $state<K | null>(null);
  /** Index the row would be inserted before (0..n). */
  over = $state<number | null>(null);

  #keys: K[] = [];
  #container: HTMLElement | null = null;
  #rowSelector = "[data-reorder-row]";
  #onDrop: (keys: K[]) => void;
  #raf = 0;
  #lastY = 0;

  constructor(onDrop: (keys: K[]) => void) {
    this.#onDrop = onDrop;
  }

  start(e: PointerEvent, key: K, keys: K[], container: HTMLElement, rowSelector = "[data-reorder-row]") {
    if (e.button !== 0) return;
    e.preventDefault();
    this.#keys = keys;
    this.#container = container;
    this.#rowSelector = rowSelector;
    this.dragging = key;
    this.over = keys.indexOf(key);
    this.#lastY = e.clientY;
    window.addEventListener("pointermove", this.#move);
    window.addEventListener("pointerup", this.#up, { once: true });
    window.addEventListener("keydown", this.#key);
    // Leaving the window mid-drag (Alt+Tab, a touch the system takes over)
    // can swallow the release; without these the next click would drop.
    window.addEventListener("pointercancel", this.#cancel);
    window.addEventListener("blur", this.#cancel);
    this.#raf = requestAnimationFrame(this.#autoscroll);
    document.body.style.cursor = "grabbing";
  }

  #move = (e: PointerEvent) => {
    this.#lastY = e.clientY;
    this.#hitTest();
  };

  #hitTest() {
    const rows = this.#container?.querySelectorAll<HTMLElement>(this.#rowSelector);
    if (!rows) return;
    let idx = rows.length;
    for (let i = 0; i < rows.length; i++) {
      const r = rows[i].getBoundingClientRect();
      if (this.#lastY < r.top + r.height / 2) {
        idx = i;
        break;
      }
    }
    this.over = idx;
  }

  #autoscroll = () => {
    const c = this.#container;
    if (c && this.dragging !== null) {
      const r = c.getBoundingClientRect();
      const edge = 48;
      if (this.#lastY < r.top + edge) c.scrollTop -= Math.ceil((r.top + edge - this.#lastY) / 4);
      else if (this.#lastY > r.bottom - edge) c.scrollTop += Math.ceil((this.#lastY - r.bottom + edge) / 4);
      this.#hitTest();
      this.#raf = requestAnimationFrame(this.#autoscroll);
    }
  };

  #up = () => {
    const from = this.dragging === null ? -1 : this.#keys.indexOf(this.dragging);
    const to = this.over;
    this.#end();
    if (from < 0 || to === null || to === from || to === from + 1) return;
    const next = [...this.#keys];
    const [moved] = next.splice(from, 1);
    next.splice(to > from ? to - 1 : to, 0, moved);
    this.#onDrop(next);
  };

  #key = (e: KeyboardEvent) => {
    if (e.key === "Escape") this.#end();
  };

  #cancel = () => this.#end();

  #end() {
    cancelAnimationFrame(this.#raf);
    window.removeEventListener("pointermove", this.#move);
    window.removeEventListener("pointerup", this.#up);
    window.removeEventListener("keydown", this.#key);
    window.removeEventListener("pointercancel", this.#cancel);
    window.removeEventListener("blur", this.#cancel);
    document.body.style.cursor = "";
    this.dragging = null;
    this.over = null;
  }
}

/** Moves `key` one step up or down; used for keyboard reordering (Alt+↑/↓). */
export function nudge<K>(keys: K[], key: K, delta: -1 | 1): K[] | null {
  const i = keys.indexOf(key);
  const j = i + delta;
  if (i < 0 || j < 0 || j >= keys.length) return null;
  const next = [...keys];
  [next[i], next[j]] = [next[j], next[i]];
  return next;
}

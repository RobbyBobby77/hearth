// The website's theme: the visitor's pick from the picker on the home page,
// remembered on this device, or else the OS light/dark default (themes.css).
// Loaded in <head> without defer, so the saved theme applies before the page paints.
(() => {
  const KEY = "hearth.site.theme";
  const root = document.documentElement;
  try {
    const saved = localStorage.getItem(KEY);
    if (saved) root.dataset.theme = saved;
  } catch {
    // Storage unavailable: the default theme applies.
  }

  addEventListener("DOMContentLoaded", () => {
    const picker = document.querySelector(".themes");
    const light = matchMedia("(prefers-color-scheme: light)");
    const current = () => root.dataset.theme || (light.matches ? "catppuccin-latte" : "tokyo-night");
    // Screenshots of the Mods view switch to the same theme.
    const shots = document.querySelectorAll("img[data-theme-shot]");
    function sync() {
      const id = current();
      if (picker) for (const input of picker.querySelectorAll("input")) input.checked = input.value === id;
      for (const img of shots) {
        const src = id === "tokyo-night" ? img.dataset.themeShot : `assets/themes/${id}.webp`;
        img.src = src;
        if (img.parentElement?.matches("a")) img.parentElement.href = src;
      }
      const meta = document.querySelector('meta[name="theme-color"]');
      if (meta) meta.content = getComputedStyle(root).getPropertyValue("--color-bg").trim();
      dispatchEvent(new Event("hearth-theme"));
    }
    picker?.addEventListener("change", (event) => {
      root.dataset.theme = event.target.value;
      try {
        localStorage.setItem(KEY, event.target.value);
      } catch {
        // Not remembered, but still applied.
      }
      sync();
    });
    light.addEventListener("change", () => {
      if (!root.dataset.theme) sync();
    });
    sync();
  });
})();

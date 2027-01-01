// Controls the animated Firefellow hero emblem on the website: honors
// prefers-reduced-motion and lets visitors pause or resume the flame motion.
(() => {
  const hero = document.querySelector(".hero-logo");
  const toggle = document.querySelector(".hero-logo-toggle");
  if (!hero) return;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  let paused = false;

  function sync() {
    const still = paused || reduced.matches;
    hero.classList.toggle("is-paused", still);
    if (toggle) {
      toggle.hidden = reduced.matches;
      toggle.textContent = paused ? "Play animation" : "Pause animation";
    }
  }

  toggle?.addEventListener("click", () => {
    paused = !paused;
    sync();
  });
  reduced.addEventListener("change", sync);
  sync();
})();

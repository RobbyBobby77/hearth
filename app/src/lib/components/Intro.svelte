<script lang="ts">
  import { onMount } from "svelte";
  import { EFFECTS, introEnabled, themePalette, wordmark } from "../intro";

  // About three seconds: one effect, sped up to fit, then the finished
  // wordmark, then a fade into the app. The app loads underneath meanwhile.
  const PLAY = 2200;
  const HOLD = 500;
  const FADE = 250;

  // Decided once, when Hearth opens. Turned off in Settings → Appearance, or
  // skipped when the system asks for less motion.
  let showing = $state(introEnabled() && !matchMedia("(prefers-reduced-motion: reduce)").matches);
  let leaving = $state(false);
  let canvas = $state<HTMLCanvasElement>();

  onMount(() => {
    if (!showing || !canvas) return;
    const mark = wordmark(canvas, themePalette(getComputedStyle(document.documentElement)));
    const fit = () => mark.resize(Math.max(12, Math.min(30, (innerWidth * 0.55) / (mark.cols * 0.6))));
    // Any key or click skips the intro. Until it's gone, keys and clicks go
    // no further, so none can press something in the app behind it.
    const skip = (event: Event) => {
      event.preventDefault();
      event.stopPropagation();
      leave();
    };
    const events = ["keydown", "pointerdown"] as const;
    let removal = 0;
    function cleanup() {
      for (const name of events) removeEventListener(name, skip, true);
      removeEventListener("resize", fit);
      clearTimeout(ending);
      clearTimeout(removal);
      mark.stop();
    }
    function leave() {
      if (leaving) return;
      leaving = true;
      mark.stop();
      clearTimeout(ending);
      removal = window.setTimeout(() => {
        showing = false;
        cleanup();
      }, FADE);
    }
    // A timer, not animation frames, ends the intro, so it also ends in a
    // window the system has stopped painting.
    const ending = window.setTimeout(leave, PLAY + HOLD);
    for (const name of events) addEventListener(name, skip, true);
    addEventListener("resize", fit);
    fit();
    mark.play(EFFECTS[Math.floor(Math.random() * EFFECTS.length)], PLAY);
    return cleanup;
  });
</script>

{#if showing}
  <div
    data-intro
    aria-hidden="true"
    class="fixed inset-0 z-[70] grid cursor-default place-items-center bg-bg transition-opacity duration-[250ms] ease-out {leaving ? 'opacity-0' : ''}"
  >
    <canvas bind:this={canvas}></canvas>
    <p class="absolute bottom-8 text-[12px] text-mute">Click or press any key to skip</p>
  </div>
{/if}

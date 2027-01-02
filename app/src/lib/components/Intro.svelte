<script lang="ts">
  import { onMount } from "svelte";
  import { introEnabled } from "../intro";
  import FirefellowLogo from "./FirefellowLogo.svelte";

  // About three seconds: the stone hearth ignites, Firefellow blinks awake,
  // and the riveted rustic wordmark stamps in before fading into the app.
  const PLAY = 2100;
  const HOLD = 550;
  const FADE = 250;

  // Decided once, when Firefellow opens. Turned off in Settings → Appearance,
  // or skipped when the system asks for less motion.
  let showing = $state(introEnabled() && !matchMedia("(prefers-reduced-motion: reduce)").matches);
  let leaving = $state(false);

  onMount(() => {
    if (!showing) return;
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
      clearTimeout(ending);
      clearTimeout(removal);
    }
    function leave() {
      if (leaving) return;
      leaving = true;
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
    return cleanup;
  });
</script>

{#if showing}
  <div
    data-intro
    aria-hidden="true"
    class="fixed inset-0 z-[70] grid cursor-default place-items-center bg-bg transition-opacity duration-[250ms] ease-out {leaving ? 'opacity-0' : ''}"
  >
    <div
      class="pointer-events-none absolute inset-0 opacity-65"
      style="background: radial-gradient(60% 75% at 48% 45%, var(--color-ember-lo), transparent 72%)"
    ></div>
    <div class="relative flex w-full max-w-[660px] flex-col items-center px-8">
      <FirefellowLogo variant="intro" class="w-full h-auto" />
    </div>
    <p class="absolute bottom-8 text-[12px] text-mute">Click or press any key to skip</p>
  </div>
{/if}

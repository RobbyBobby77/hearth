<script lang="ts">
  // Firefellow's cutout illustrated fire guy + riveted FIREFELLOW nameplate.
  // Uses a real-time WebGL living-fire shader (rising flame-tongue waves, warm
  // core flicker, blinking eyes, hover/click stoke flare) paired with Mario-
  // style drop-in bounce, metallic plaque sheen, and rising Omarchy embers.

  import { onMount } from "svelte";
  import firefellowGuy from "../../assets/firefellow-guy.png?inline";
  import firefellowPlaque from "../../assets/firefellow-plaque.png?inline";
  import { attachFireShader, type FireShaderHandle } from "../fireShader";

  let {
    variant = "mark",
    size = 26,
    animate = true,
    interactive = false,
    class: className = "",
  }: {
    variant?: "mark" | "lockup" | "intro";
    size?: number;
    animate?: boolean;
    interactive?: boolean;
    class?: string;
  } = $props();

  let canvas = $state<HTMLCanvasElement>();
  let shaderReady = $state(false);
  let handle: FireShaderHandle | null = null;
  let hopping = $state(false);

  onMount(() => {
    const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (!animate || reduced || !canvas) return;
    handle = attachFireShader(canvas, firefellowGuy, {
      intensity: variant === "mark" ? (size <= 32 ? 0.95 : 1.15) : 1.22,
      blink: true,
    });
    if (handle) shaderReady = true;
    return () => {
      handle?.destroy();
      handle = null;
    };
  });

  function stokeGuy() {
    if (!interactive && variant === "mark") return;
    handle?.stoke(0.95);
    hopping = false;
    requestAnimationFrame(() => {
      hopping = true;
      window.setTimeout(() => (hopping = false), 520);
    });
  }
</script>

{#if variant === "mark"}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <span
    class="ff-mark-wrap relative inline-grid place-items-center shrink-0 {interactive ? 'ff-interactive' : ''} {hopping ? 'ff-hopping' : ''} {className}"
    style="width:{size}px;height:{size}px;"
    aria-hidden="true"
    onmouseenter={stokeGuy}
  >
    <canvas
      bind:this={canvas}
      class="ff-fire-canvas pointer-events-none block"
      style="width:{Math.round(size * 1.32)}px;height:{Math.round(size * 1.44)}px;margin-top:{-Math.round(size * 0.16)}px;"
      class:hidden={!shaderReady}
    ></canvas>
    {#if !shaderReady}
      <img
        src={firefellowGuy}
        alt=""
        width={size}
        height={size}
        draggable="false"
        class="ff-mark-img block h-full w-full object-contain"
      />
    {/if}
  </span>
{:else}
  <div
    class="ff-lockup relative inline-flex flex-col items-center select-none {className}"
    aria-hidden="true"
  >
    <!-- Living-fire cutout Firefellow guy perched right above the nameplate -->
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="relative z-10 -mb-3 flex items-center justify-center w-[156px] sm:w-[180px]"
      onmouseenter={stokeGuy}
      onpointerdown={stokeGuy}
    >
      <!-- Warm Omarchy firelight halo -->
      <div
        class="pointer-events-none absolute inset-2 rounded-full blur-2xl {animate ? 'ff-glow' : ''}"
        style="background: radial-gradient(circle, color-mix(in srgb, var(--color-ember) 60%, transparent), transparent 70%);"
      ></div>

      <!-- Rising ember particles -->
      <svg
        viewBox="0 0 180 215"
        class="pointer-events-none absolute inset-0 h-full w-full overflow-visible"
      >
        {#if animate}
          <circle class="ff-ember" style="--ex:-16px;--ed:0s" cx="62" cy="68" r="3.1" fill="var(--color-ember-hi)" />
          <circle class="ff-ember" style="--ex:18px;--ed:0.48s" cx="122" cy="62" r="2.7" fill="var(--color-warn)" />
          <circle class="ff-ember" style="--ex:4px;--ed:0.96s" cx="92" cy="44" r="2.9" fill="var(--color-fg)" />
          <circle class="ff-ember" style="--ex:-11px;--ed:1.45s" cx="76" cy="84" r="2.3" fill="var(--color-warn)" />
          <circle class="ff-ember" style="--ex:13px;--ed:1.92s" cx="110" cy="78" r="2.5" fill="var(--color-ember-hi)" />
          <circle class="ff-ember" style="--ex:-4px;--ed:2.25s" cx="88" cy="58" r="2.1" fill="var(--color-warn)" />
        {/if}
      </svg>

      <!-- Real-time WebGL living-fire canvas (drops in with Mario bounce on intro) -->
      <div class="{variant === 'intro' && animate ? 'ff-guy-enter' : ''} {hopping ? 'ff-hopping' : ''} relative w-full">
        <canvas
          bind:this={canvas}
          class="ff-fire-canvas relative block w-full aspect-[392/481]"
          class:hidden={!shaderReady}
        ></canvas>
        {#if !shaderReady}
          <img
            src={firefellowGuy}
            alt=""
            width="297"
            height="379"
            draggable="false"
            class="ff-guy-fallback relative mx-auto block h-auto w-[76%]"
          />
        {/if}
      </div>
    </div>

    <!-- Cutout riveted FIREFELLOW iron nameplate right underneath -->
    <div
      class="ff-plaque-wrap relative overflow-hidden rounded-[12px] w-[280px] sm:w-[340px] {variant === 'intro' && animate ? 'ff-plaque-enter' : ''}"
    >
      <img
        src={firefellowPlaque}
        alt=""
        width="600"
        height="170"
        draggable="false"
        class="ff-plaque-img block h-auto w-full"
      />
      {#if animate}
        <div class="ff-sheen pointer-events-none absolute inset-0"></div>
      {/if}
    </div>
  </div>
{/if}

<style>
  .ff-fire-canvas {
    transform-origin: 50% 88%;
    filter: drop-shadow(0 6px 16px color-mix(in srgb, var(--color-ember) 48%, transparent));
  }

  .ff-mark-wrap .ff-fire-canvas {
    filter: drop-shadow(0 0 4px color-mix(in srgb, var(--color-ember) 45%, transparent));
  }

  .ff-interactive {
    cursor: pointer;
  }

  .ff-hopping {
    animation: ff-hop 500ms cubic-bezier(0.22, 1.32, 0.36, 1);
  }

  .ff-guy-enter {
    transform-origin: 50% 88%;
    animation: ff-mario-drop 760ms cubic-bezier(0.22, 1.25, 0.36, 1) 180ms both;
  }

  .ff-plaque-wrap {
    filter: drop-shadow(0 14px 28px rgb(0 0 0 / 0.65));
  }

  .ff-plaque-enter {
    transform-origin: center top;
    animation: ff-plaque-stamp 520ms cubic-bezier(0.2, 1.12, 0.35, 1) both;
  }

  .ff-sheen {
    background: linear-gradient(
      108deg,
      transparent 35%,
      color-mix(in srgb, var(--color-ember-hi) 26%, white) 50%,
      transparent 65%
    );
    transform: translateX(-120%);
    animation: ff-sheen-sweep 3.6s ease-in-out 650ms infinite;
    mix-blend-mode: screen;
  }

  .ff-glow {
    animation: ff-glow-pulse 2.4s ease-in-out infinite;
  }

  .ff-ember {
    transform-box: fill-box;
    transform-origin: center;
    animation: ff-ember-rise 2.2s ease-out var(--ed, 0s) infinite;
  }

  @keyframes ff-mario-drop {
    0% { transform: translateY(-64px) scale(0.76, 1.26); opacity: 0; }
    52% { transform: translateY(5px) scale(1.16, 0.82); opacity: 1; }
    74% { transform: translateY(-10px) scale(0.94, 1.08); opacity: 1; }
    90% { transform: translateY(2px) scale(1.04, 0.96); opacity: 1; }
    100% { transform: translateY(0) scale(1, 1); opacity: 1; }
  }

  @keyframes ff-hop {
    0% { transform: translateY(0) scale(1.12, 0.85); }
    38% { transform: translateY(-12px) scale(0.91, 1.14) rotate(-4deg); }
    72% { transform: translateY(2px) scale(1.07, 0.93) rotate(2deg); }
    100% { transform: translateY(0) scale(1, 1); }
  }

  @keyframes ff-plaque-stamp {
    0% { transform: translateY(18px) scale(0.86); opacity: 0; }
    65% { transform: translateY(-2px) scale(1.03); opacity: 1; }
    100% { transform: translateY(0) scale(1); opacity: 1; }
  }

  @keyframes ff-sheen-sweep {
    0%, 58% { transform: translateX(-125%); opacity: 0; }
    70% { opacity: 0.9; }
    100% { transform: translateX(130%); opacity: 0; }
  }

  @keyframes ff-glow-pulse {
    0%, 100% { opacity: 0.62; transform: scale(0.94); }
    50% { opacity: 1; transform: scale(1.1); }
  }

  @keyframes ff-ember-rise {
    0% { transform: translate(0, 14px) scale(0.45); opacity: 0; }
    22% { opacity: 0.96; }
    100% { transform: translate(var(--ex, 0px), -58px) scale(0.95); opacity: 0; }
  }
</style>

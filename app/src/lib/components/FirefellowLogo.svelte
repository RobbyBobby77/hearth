<script lang="ts">
  // Firefellow's cutout illustrated fire guy + riveted FIREFELLOW nameplate,
  // with living flame squash-and-stretch dance, Mario-style bounce entrance,
  // metallic gleam sweep, and rising ember sparks in the active Omarchy theme.

  import firefellowGuy from "../../assets/firefellow-guy.png?inline";
  import firefellowPlaque from "../../assets/firefellow-plaque.png?inline";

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
</script>

{#if variant === "mark"}
  <span
    class="ff-mark-wrap inline-grid place-items-center shrink-0 {animate ? 'ff-mark-live' : ''} {interactive ? 'ff-interactive' : ''} {className}"
    style="width:{size}px;height:{size}px;"
    aria-hidden="true"
  >
    <img
      src={firefellowGuy}
      alt=""
      width={size}
      height={size}
      draggable="false"
      class="ff-mark-img block h-full w-full object-contain"
    />
  </span>
{:else}
  <div
    class="ff-lockup relative inline-flex flex-col items-center select-none {className}"
    aria-hidden="true"
  >
    <!-- Animated cutout little Firefellow fire guy perched right above the nameplate -->
    <div class="relative z-10 -mb-2 flex items-center justify-center w-[124px] sm:w-[144px]">
      <!-- Warm Omarchy firelight halo -->
      <div
        class="pointer-events-none absolute -inset-4 rounded-full blur-2xl {animate ? 'ff-glow' : ''}"
        style="background: radial-gradient(circle, color-mix(in srgb, var(--color-ember) 60%, transparent), transparent 70%);"
      ></div>

      <!-- Rising ember particles -->
      <svg
        viewBox="0 0 160 190"
        class="pointer-events-none absolute -inset-4 h-[calc(100%+32px)] w-[calc(100%+32px)] overflow-visible"
      >
        {#if animate}
          <circle class="ff-ember" style="--ex:-14px;--ed:0s" cx="56" cy="54" r="3" fill="var(--color-ember-hi)" />
          <circle class="ff-ember" style="--ex:16px;--ed:0.55s" cx="108" cy="48" r="2.6" fill="var(--color-warn)" />
          <circle class="ff-ember" style="--ex:3px;--ed:1.1s" cx="82" cy="30" r="2.8" fill="var(--color-fg)" />
          <circle class="ff-ember" style="--ex:-10px;--ed:1.65s" cx="68" cy="68" r="2.2" fill="var(--color-warn)" />
          <circle class="ff-ember" style="--ex:12px;--ed:2.05s" cx="98" cy="62" r="2.4" fill="var(--color-ember-hi)" />
        {/if}
      </svg>

      <!-- The little Firefellow guy: hops in with squash-and-stretch, then dances like a living flame -->
      <div class="{variant === 'intro' && animate ? 'ff-guy-enter' : ''} w-full">
        <img
          src={firefellowGuy}
          alt=""
          width="297"
          height="388"
          draggable="false"
          class="ff-guy-img relative block h-auto w-full {animate ? 'ff-guy-dance' : ''}"
        />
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
  .ff-mark-img {
    transform-origin: 50% 90%;
    filter: drop-shadow(0 0 4px color-mix(in srgb, var(--color-ember) 45%, transparent));
    transition: transform 200ms cubic-bezier(0.22, 1.35, 0.36, 1), filter 180ms ease;
  }

  .ff-mark-live .ff-mark-img {
    animation: ff-mini-dance 2.2s ease-in-out infinite;
  }

  .ff-interactive:hover .ff-mark-img {
    animation: ff-hop 520ms cubic-bezier(0.22, 1.3, 0.36, 1);
    filter: drop-shadow(0 0 8px color-mix(in srgb, var(--color-ember) 75%, transparent));
  }

  .ff-guy-img {
    transform-origin: 50% 92%;
    filter: drop-shadow(0 8px 18px color-mix(in srgb, var(--color-ember) 45%, transparent));
  }

  .ff-guy-enter {
    transform-origin: 50% 92%;
    animation: ff-mario-drop 760ms cubic-bezier(0.22, 1.25, 0.36, 1) 180ms both;
  }

  .ff-guy-dance {
    animation: ff-flame-dance 2.2s ease-in-out infinite;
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
    animation: ff-glow-pulse 2.6s ease-in-out infinite;
  }

  .ff-ember {
    transform-box: fill-box;
    transform-origin: center;
    animation: ff-ember-rise 2.3s ease-out var(--ed, 0s) infinite;
  }

  @keyframes ff-mini-dance {
    0%, 100% { transform: scale(1, 1) skewX(0deg); }
    30% { transform: scale(0.95, 1.07) skewX(-3deg) translateY(-1px); }
    65% { transform: scale(1.05, 0.95) skewX(2.5deg) translateY(0.5px); }
  }

  @keyframes ff-flame-dance {
    0%, 100% { transform: translateY(0) scale(1, 1) skewX(0deg); filter: drop-shadow(0 8px 18px color-mix(in srgb, var(--color-ember) 45%, transparent)) brightness(1); }
    28% { transform: translateY(-4px) scale(0.95, 1.06) skewX(-2.8deg); filter: drop-shadow(0 12px 24px color-mix(in srgb, var(--color-ember) 65%, transparent)) brightness(1.07); }
    58% { transform: translateY(1px) scale(1.05, 0.95) skewX(2.4deg); filter: drop-shadow(0 6px 16px color-mix(in srgb, var(--color-ember) 42%, transparent)) brightness(1.01); }
    82% { transform: translateY(-2px) scale(0.98, 1.03) skewX(-1.4deg); filter: drop-shadow(0 10px 20px color-mix(in srgb, var(--color-ember) 55%, transparent)) brightness(1.05); }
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
    38% { transform: translateY(-6px) scale(0.9, 1.15) rotate(-5deg); }
    72% { transform: translateY(1px) scale(1.08, 0.92) rotate(2deg); }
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
    0%, 100% { opacity: 0.65; transform: scale(0.94); }
    50% { opacity: 1; transform: scale(1.09); }
  }

  @keyframes ff-ember-rise {
    0% { transform: translate(0, 12px) scale(0.45); opacity: 0; }
    22% { opacity: 0.95; }
    100% { transform: translate(var(--ex, 0px), -54px) scale(0.95); opacity: 0; }
  }
</style>

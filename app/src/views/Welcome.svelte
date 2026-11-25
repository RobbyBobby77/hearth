<script lang="ts">
  // First run: no game is managed yet. Shows only the games Hearth actually
  // found on this PC; the full list of supported games stays tucked behind
  // "My game isn't here" for the rare install Hearth can't find.

  import { ArrowRight, Check, FolderSearch, LoaderCircle, PlugZap, ShieldCheck, Sparkles } from "@lucide/svelte";
  import { tick } from "svelte";
  import { isTauri, type GameView } from "../lib/api";
  import BasicBadge from "../lib/components/BasicBadge.svelte";
  import GameArt from "../lib/components/GameArt.svelte";
  import { app } from "../lib/state.svelte";

  async function openAskSettings() {
    app.view = "settings";
    await tick();
    document.getElementById("s-ask")?.scrollIntoView({ block: "start" });
  }

  const storeLabel: Record<string, string> = { steam: "Steam", gog: "GOG", epic: "Epic Games", xbox: "Xbox", manual: "" };

  const found = $derived(app.state?.games.filter((g) => g.detected.length) ?? []);
  const others = $derived(app.state?.games.filter((g) => !g.detected.length) ?? []);
  let adding = $state<string | null>(null);
  let showOthers = $state(false);
  let otherGames = $state<HTMLElement>();

  async function revealOtherGames() {
    showOthers = true;
    await tick();
    otherGames?.querySelector("button")?.focus();
  }

  async function start(g: GameView) {
    adding = g.id;
    try {
      await app.manageGame(g.id, g.detected[0].path);
      app.view = "mods";
    } finally {
      adding = null;
    }
  }

  async function locate(g: GameView) {
    let dir: string | null = null;
    if (!isTauri) dir = "C:\\Games\\" + g.name;
    else {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const picked = await open({ directory: true, title: `Where is ${g.name} installed?` });
      dir = typeof picked === "string" ? picked : null;
    }
    if (!dir) return;
    adding = g.id;
    try {
      await app.manageGame(g.id, dir);
      app.view = "mods";
    } finally {
      adding = null;
    }
  }
</script>

<main class="relative min-h-0 flex-1 overflow-y-auto">
  <!-- Soft ember glow behind the heading -->
  <div class="pointer-events-none absolute inset-x-0 top-0 h-[340px] opacity-60" style="background: radial-gradient(60% 100% at 50% 0%, var(--color-ember-lo), transparent 70%)"></div>

  <div class="relative mx-auto flex min-h-full w-full max-w-[780px] flex-col justify-center px-8 py-12" style="animation: rise 260ms ease-out">
    <header class="text-center">
      <div class="mx-auto grid h-14 w-14 place-items-center rounded-2xl border border-ember/30 bg-ember-lo shadow-[0_0_40px_-8px_var(--color-ember)]">
        <svg width="28" height="28" viewBox="0 0 24 24" aria-hidden="true">
          <path
            d="M12 2c1 3.5 5 5.6 5 10.2A5 5 0 0 1 12 17a5 5 0 0 1-5-4.8c0-2 1-3.4 2.2-4.6.3 1.5 1 2.4 2 2.9C10.8 7.6 11.2 4.6 12 2Z"
            fill="var(--color-ember)"
          />
          <path d="M5 20h14" stroke="var(--color-dim)" stroke-width="2" stroke-linecap="round" />
        </svg>
      </div>
      <h1 class="mt-5 font-display text-[32px] leading-tight font-semibold">Welcome to Hearth</h1>
      <p class="mx-auto mt-2 max-w-md text-[14px] text-dim">
        Install mods and whole collections from Nexus Mods in a click, and keep your game running smoothly.
      </p>
    </header>

    <!-- Step 1: the game -->
    <section class="mt-10" aria-labelledby="w-game">
      <div class="mb-3 flex items-baseline gap-2.5">
        <span class="grid h-5 w-5 place-items-center rounded-full bg-ember text-[11px] font-bold text-on-accent">1</span>
        <h2 id="w-game" class="font-display text-[16px] font-semibold">
          {found.length === 1 ? "We found your game" : found.length ? "Pick a game to start with" : "Find your game"}
        </h2>
      </div>

      {#if found.length}
        <div class="grid gap-3 {found.length === 1 ? 'grid-cols-1' : 'sm:grid-cols-2'}">
          {#each found as g (g.id)}
            {@const store = storeLabel[g.detected[0].store] ?? ""}
            <button
              class="group relative overflow-hidden rounded-[14px] border border-line bg-surface text-left transition-all hover:-translate-y-0.5 hover:border-ember/70 hover:shadow-[0_10px_30px_-12px_var(--color-ember)] disabled:opacity-60"
              disabled={adding !== null}
              onclick={() => start(g)}
            >
              <GameArt name={g.name} steamAppId={g.steamAppId} class="aspect-[460/215] w-full {found.length === 1 ? 'max-h-[220px]' : ''}" text="text-[34px]" />
              <div class="absolute inset-0 bg-linear-to-t from-black/85 via-black/25 to-transparent"></div>
              <div class="absolute inset-x-0 bottom-0 flex items-end gap-3 p-4">
                <div class="min-w-0 flex-1">
                  <div class="flex items-center gap-2">
                    <span class="truncate font-display text-[17px] font-semibold text-white">{g.name}</span>
                    <BasicBadge support={g.support} />
                  </div>
                  <div class="truncate text-[12px] text-white">{store ? `${store} · ` : ""}{g.detected[0].path}</div>
                </div>
                <span class="flex shrink-0 items-center gap-1.5 rounded-lg bg-ember px-3 py-1.5 text-[13px] font-semibold text-on-accent shadow-lg transition-transform group-hover:translate-x-0.5">
                  {#if adding === g.id}<LoaderCircle size={14} class="animate-spin" /> Setting up…{:else}Start modding <ArrowRight size={14} />{/if}
                </span>
              </div>
            </button>
          {/each}
        </div>
      {:else}
        <div class="rounded-[14px] border border-dashed border-line bg-surface/60 p-6 text-center">
          <div class="mx-auto grid h-11 w-11 place-items-center rounded-xl bg-raised text-mute"><FolderSearch size={20} /></div>
          <p class="mt-3 font-medium">Hearth didn't find a supported game on this PC.</p>
          <p class="mt-1 text-[13px] text-dim">If it's installed somewhere unusual, choose it and show Hearth its folder.</p>
          {#if !showOthers}
            <button class="btn btn-primary mx-auto mt-4" onclick={revealOtherGames}><FolderSearch size={15} /> Find my game</button>
          {/if}
        </div>
      {/if}

      {#if others.length}
        <div class="mt-3">
          {#if !showOthers}
            {#if found.length}
              <button class="text-[12.5px] text-mute underline-offset-4 hover:text-fg hover:underline" onclick={revealOtherGames}>
                My game isn't here
              </button>
            {/if}
          {:else}
            <div bind:this={otherGames} class="rounded-[12px] border border-line bg-surface p-3 text-left" style="animation: rise 160ms ease-out">
              <div class="px-1 pb-2 text-[12px] text-mute">Choose the game, then show Hearth the folder it's installed in.</div>
              <div class="grid gap-1.5 sm:grid-cols-2">
                {#each others as g (g.id)}
                  <button class="flex items-center gap-2.5 rounded-lg p-1.5 text-left transition-colors hover:bg-hover disabled:opacity-60" disabled={adding !== null} onclick={() => locate(g)}>
                    <GameArt name={g.name} steamAppId={g.steamAppId} class="h-8 w-[68px] shrink-0 rounded-md" text="text-[11px]" />
                    <span class="min-w-0 flex-1 truncate text-[13px]">{g.name}</span>
                    <BasicBadge support={g.support} />
                    {#if adding === g.id}<LoaderCircle size={14} class="animate-spin text-mute" />{:else}<FolderSearch size={14} class="text-mute" />{/if}
                  </button>
                {/each}
              </div>
            </div>
          {/if}
        </div>
      {/if}
    </section>

    <!-- Step 2: Nexus Mods (optional) -->
    <section class="mt-8" aria-labelledby="w-nexus">
      <div class="mb-3 flex items-baseline gap-2.5">
        <span class="grid h-5 w-5 place-items-center rounded-full text-[11px] font-bold {app.state?.nexus ? 'bg-ok text-on-accent' : 'bg-raised text-dim'}">
          {#if app.state?.nexus}<Check size={12} strokeWidth={3} />{:else}2{/if}
        </span>
        <h2 id="w-nexus" class="font-display text-[16px] font-semibold">Connect Nexus Mods</h2>
        <span class="text-[12px] text-mute">optional</span>
      </div>
      <div class="flex items-center gap-4 rounded-[14px] border border-line bg-surface p-4">
        <div class="grid h-10 w-10 shrink-0 place-items-center rounded-xl bg-ember-lo text-ember"><PlugZap size={19} /></div>
        {#if app.state?.nexus}
          <div class="min-w-0 flex-1">
            <div class="font-medium">Connected as {app.state.nexus.name}</div>
            <div class="text-[12.5px] text-dim">{app.state.nexus.isPremium ? "Premium: mods and collections download by themselves." : "Downloads and collections are ready to go."}</div>
          </div>
        {:else}
          <div class="min-w-0 flex-1">
            <div class="font-medium">Download mods and collections straight into Hearth</div>
            <div class="text-[12.5px] text-dim">{app.state?.nexusOauth ? "Log in with Nexus Mods, or use an API key." : "Takes two clicks. You can also do it later from the top bar."}</div>
          </div>
          {#if app.state?.nexusOauth}
            <div class="flex shrink-0 flex-col gap-2">
              <button class="btn btn-primary" onclick={() => app.loginWithNexus()}>Log in with Nexus Mods</button>
              <button class="btn btn-outline" onclick={() => app.connectNexus()}>Use an API key instead</button>
            </div>
          {:else}
            <button class="btn btn-outline shrink-0" onclick={() => app.connectNexus()}>Connect</button>
          {/if}
        {/if}
      </div>
    </section>

    <!-- Step 3: Ask Hearth (recommended) -->
    <section class="mt-8" aria-labelledby="w-ask">
      <div class="mb-3 flex items-baseline gap-2.5">
        <span class="grid h-5 w-5 place-items-center rounded-full bg-raised text-[11px] font-bold text-dim">3</span>
        <h2 id="w-ask" class="font-display text-[16px] font-semibold">Set up Ask Hearth</h2>
        <span class="text-[12px] text-ember">recommended</span>
      </div>
      <div class="flex items-center gap-4 rounded-[14px] border border-line bg-surface p-4">
        <div class="grid h-10 w-10 shrink-0 place-items-center rounded-xl bg-ember-lo text-ember"><Sparkles size={19} /></div>
        <div class="min-w-0 flex-1">
          <div class="font-medium">Get help when something goes wrong</div>
          <div class="text-[12.5px] text-dim">
            An AI helper that looks at your mods, load order and warnings, then explains crashes and fixes in plain language. It never changes anything without your click.
            Use Claude, OpenAI, Gemini or OpenRouter with your own key, or a free model that runs on this PC.
          </div>
        </div>
        <button class="btn btn-outline shrink-0" onclick={openAskSettings}>Set up</button>
      </div>
    </section>

    <p class="mt-8 flex items-center justify-center gap-2 text-center text-[12.5px] text-mute">
      <ShieldCheck size={14} class="shrink-0 text-ok" />
      Your game folder isn't changed until you turn a mod on, and Hearth can put it back exactly as it was.
    </p>
  </div>
</main>

<script lang="ts">
  import {
    ArrowRight, ChevronDown, CircleCheck, Clock3, Ellipsis, FolderOpen, FolderSearch,
    Gamepad2, Layers, LoaderCircle, Play, RefreshCw, Settings, ShieldAlert, Sparkles, Trash2, UserRound,
  } from "@lucide/svelte";
  import { tick } from "svelte";
  import { api, isTauri, type GameOverview, type GameView } from "../lib/api";
  import { assistant } from "../lib/assistant.svelte";
  import BasicBadge from "../lib/components/BasicBadge.svelte";
  import GameArt from "../lib/components/GameArt.svelte";
  import { menuKeyboard } from "../lib/components/menuKeyboard";
  import Modal from "../lib/components/Modal.svelte";
  import { app } from "../lib/state.svelte";

  const storeLabels = { steam: "Steam", gog: "GOG", epic: "Epic Games", xbox: "Xbox", manual: "Manual install" };
  const games = $derived(app.state?.games ?? []);
  const managed = $derived(games.filter((game) => game.managed));
  const found = $derived(games.filter((game) => !game.managed && game.detected.length));
  const other = $derived(games.filter((game) => !game.managed && !game.detected.length));
  const hasWarnings = $derived(app.health.some((issue) => issue.severity !== "info"));

  let overview = $state<Record<string, GameOverview>>({});
  let scanning = $state(false);
  let adding = $state<string | null>(null);
  let menu = $state<string | null>(null);
  let menuTrigger = $state<HTMLButtonElement | null>(null);
  let forgetting = $state<GameView | null>(null);
  const busy = $derived(adding !== null || app.switchingGame || app.launchingGame !== null);

  $effect(() => {
    // Refresh when installs, profiles, mods or deployment change.
    void app.state;
    void app.mods;
    void app.lastDeploy;
    let current = true;
    void app.guard("Couldn't load game details", api.gamesOverview).then((rows) => {
      if (current && rows) overview = Object.fromEntries(rows.map((row) => [row.id, row]));
    });
    return () => { current = false; };
  });

  $effect(() => {
    app.menuOpen = menu !== null;
    return () => { app.menuOpen = false; };
  });

  function deployLabel(seconds: number | null) {
    if (seconds === null) return "Never deployed";
    const minutes = Math.max(0, Math.floor((Date.now() / 1000 - seconds) / 60));
    if (minutes < 1) return "Deployed just now";
    if (minutes < 60) return `Deployed ${minutes} min ago`;
    if (minutes < 1440) return `Deployed ${Math.floor(minutes / 60)} h ago`;
    return `Deployed ${Math.floor(minutes / 1440)} d ago`;
  }

  async function scan() {
    scanning = true;
    try {
      const result = await app.guard("Couldn't scan for games", api.detectGames);
      const current = app.state;
      if (result && current) {
        const detected = new Map(result.games.map((game) => [game.id, game.detected]));
        app.state = { ...current, games: current.games.map((game) => ({ ...game, detected: detected.get(game.id) ?? [] })) };
      }
    } finally {
      scanning = false;
    }
  }

  async function addGame(game: GameView, path?: string) {
    adding = game.id;
    try {
      if (!path) {
        path = await app.guard("Couldn't open the folder picker", async () => {
          if (!isTauri) return `D:\\Games\\${game.name}`;
          const { open } = await import("@tauri-apps/plugin-dialog");
          const picked = await open({ directory: true, title: `Where is ${game.name} installed?` });
          return typeof picked === "string" ? picked : undefined;
        });
      }
      if (path && await app.manageGame(game.id, path)) app.view = "mods";
    } finally {
      adding = null;
    }
  }

  async function openMods(game: GameView) {
    if (await app.setGame(game.id)) app.view = "mods";
  }

  async function openSettings(game: GameView) {
    closeMenu(true);
    if (await app.setGame(game.id)) {
      app.view = "settings";
      await tick();
      document.getElementById("s-deploy")?.scrollIntoView({ block: "start" });
    }
  }

  function openFolder(game: GameView, mods: boolean) {
    closeMenu(true);
    return app.guard(mods ? "Couldn't open the mods folder" : "Couldn't open the game folder",
      () => api.openGameFolder(game.id, mods));
  }

  async function forget() {
    const game = forgetting;
    forgetting = null;
    if (game) await app.removeCustomGame(game);
  }

  function closeMenu(restoreFocus = false) {
    menu = null;
    if (restoreFocus) menuTrigger?.focus();
  }

  function closeWhenOutside(event: Event) {
    if (menu && event.target instanceof Element && !event.target.closest("[data-library-menu]")) closeMenu();
  }
</script>

<svelte:window onclick={closeWhenOutside} onfocusin={closeWhenOutside} />

<section class="@container flex min-h-0 flex-1 flex-col" aria-labelledby="games-title">
  <header class="flex shrink-0 items-center gap-3 px-6 pt-5 pb-4">
    <div class="mr-auto">
      <h1 id="games-title" class="font-display text-[22px] leading-tight font-semibold">Games</h1>
      <p class="mt-0.5 text-[12.5px] text-mute">Play and manage the supported games installed on this PC.</p>
    </div>
    <button class="btn btn-outline" disabled={scanning} onclick={scan}>
      <RefreshCw size={14} class={scanning ? "animate-spin" : ""} />
      {scanning ? "Scanning…" : "Scan again"}
    </button>
  </header>

  <div class="min-h-0 flex-1 overflow-y-auto px-6 pb-8">
    <div class="flex max-w-[1500px] flex-col gap-5">
      {#if managed.length}
      <section aria-labelledby="your-games">
        <h2 id="your-games" class="mb-3 font-display text-[16px] font-semibold">Your games</h2>
        <div class="grid grid-cols-2 gap-4 @min-[1160px]:grid-cols-3 @min-[1560px]:grid-cols-4">
          {#each managed as game (game.id)}
            {@const details = overview[game.id]}
            {@const updates = app.bulkModUpdates.filter((update) => update.game === game.id).length}
            {@const active = game.id === app.game?.id}
            {@const store = details?.store ?? game.store}
            <article aria-label={game.name} class="relative flex min-w-0 flex-col rounded-[14px] border bg-surface
              {active ? 'border-ember ring-1 ring-ember/55' : 'border-line'} {menu === game.id ? 'z-10' : ''}">
              <div class="relative">
                <GameArt name={game.name} steamAppId={game.steamAppId} class="aspect-[460/185] max-h-36 w-full rounded-t-[13px]" text="text-[38px]" />
                {#if active}
                  <span class="absolute top-3 right-3 flex items-center gap-1.5 rounded-full bg-ember px-2.5 py-1 text-[11px] font-semibold text-on-accent">
                    <CircleCheck size={13} /> Active
                  </span>
                {/if}
              </div>
              <div class="flex flex-1 flex-col p-4">
                <div class="flex items-start justify-between gap-2">
                    <div class="min-w-0">
                      <h3 class="font-display text-[17px] leading-snug font-semibold">{game.name}</h3>
                      <BasicBadge support={game.support} custom={game.custom} />
                    </div>
                  {#if store}
                    <span class="mt-0.5 shrink-0 rounded-md bg-raised px-2 py-0.5 text-[11px] font-medium text-dim">{storeLabels[store]}</span>
                  {/if}
                </div>
                <div class="mt-2 grid gap-1 text-[12px] text-dim">
                  <div class="flex min-w-0 items-center gap-2">
                    <UserRound size={14} class="shrink-0 text-mute" />
                    <span class="truncate">Profile · {details?.activeProfileName ?? game.profiles.find((p) => p.id === game.activeProfile)?.name ?? "No profile"}</span>
                  </div>
                  {#if details}
                    <div class="flex items-center gap-2">
                      <Layers size={14} class="shrink-0 text-mute" />
                      <span class="tabular">{details.enabledCount} of {details.modCount} mods enabled</span>
                      {#if updates}<span class="font-medium text-ember">{updates} {updates === 1 ? "update" : "updates"}</span>{/if}
                    </div>
                    <div class="flex items-center gap-2">
                      <Clock3 size={14} class="shrink-0 text-mute" />
                      {deployLabel(details.lastDeployedAt)}
                    </div>
                  {/if}
                </div>
                <div class="mt-auto pt-3">
                  {#if active && app.health.length}
                    <button class="flex items-center gap-2 rounded text-[12px] font-medium hover:underline {hasWarnings ? 'text-warn' : 'text-dim'}"
                      onclick={() => (app.healthOpen = true)}>
                      <ShieldAlert size={14} /> {app.health.length} health {app.health.length === 1 ? "notice" : "notices"}
                    </button>
                  {:else if active}
                    <span class="flex items-center gap-2 text-[12px] font-medium text-ok"><CircleCheck size={14} /> No health issues</span>
                  {/if}
                </div>
                <div class="mt-3 flex items-center gap-2 border-t border-line-soft pt-3">
                  <button class="btn btn-primary h-8" disabled={busy} onclick={() => app.playGame(game.id)}>
                    {#if app.launchingGame === game.id}
                      <LoaderCircle size={14} class="animate-spin" /> Launching…
                    {:else}
                      <Play size={14} fill="currentColor" /> Play
                    {/if}
                  </button>
                  <button class="btn btn-outline h-8" disabled={busy} onclick={() => openMods(game)}><Layers size={14} /> Mods</button>
                  <div class="relative ml-auto" data-library-menu>
                    <button class="btn btn-ghost h-8 px-2" aria-label={`More options for ${game.name}`}
                      aria-haspopup="menu" aria-expanded={menu === game.id} aria-controls={menu === game.id ? "game-actions-menu" : undefined}
                      onclick={(event) => { menuTrigger = event.currentTarget; menu = menu === game.id ? null : game.id; }}>
                      <Ellipsis size={18} />
                    </button>
                    {#if menu === game.id}
                      <div id="game-actions-menu" class="absolute right-0 bottom-full mb-1 w-44 rounded-[10px] border border-line bg-raised p-1 shadow-[var(--shadow-pop)]"
                        role="menu" aria-label="More options for {game.name}" use:menuKeyboard={{ trigger: menuTrigger, close: () => closeMenu() }}>
                        <button role="menuitem" tabindex="-1" class="btn btn-ghost w-full justify-start" onclick={() => openFolder(game, false)}><FolderOpen size={14} /> Open game folder</button>
                        <button role="menuitem" tabindex="-1" class="btn btn-ghost w-full justify-start" onclick={() => openFolder(game, true)}><FolderOpen size={14} /> Open mods folder</button>
                        <button role="menuitem" tabindex="-1" class="btn btn-ghost w-full justify-start" disabled={busy} onclick={() => openSettings(game)}><Settings size={14} /> Game settings</button>
                        {#if game.managesInis}
                          <button role="menuitem" tabindex="-1" class="btn btn-ghost w-full justify-start" onclick={() => { closeMenu(true); app.openIniEditor(game.id); }}>Game INI files…</button>
                        {/if}
                        {#if game.custom}
                          <button role="menuitem" tabindex="-1" class="btn btn-ghost w-full justify-start text-bad hover:text-bad" disabled={busy} onclick={() => { closeMenu(true); forgetting = game; }}><Trash2 size={14} /> Remove from Firefellow…</button>
                        {/if}
                      </div>
                    {/if}
                  </div>
                </div>
              </div>
            </article>
          {/each}
        </div>
      </section>
      {/if}

      <section aria-labelledby="found-games">
        <h2 id="found-games" class="mb-3 font-display text-[16px] font-semibold">Found on this PC</h2>
        {#if found.length}
          <div class="grid grid-cols-2 gap-4 @min-[1160px]:grid-cols-3 @min-[1560px]:grid-cols-4">
            {#each found as game (game.id)}
              <article aria-label={game.name} class="flex min-w-0 items-center gap-3 rounded-[14px] border border-line bg-surface p-3">
                <GameArt name={game.name} steamAppId={game.steamAppId} class="aspect-[460/215] w-[36%] shrink-0 rounded-lg" text="text-[24px]" />
                <div class="flex min-w-0 flex-1 flex-col items-start gap-2">
                  <div>
                    <h3 class="font-display text-[16px] leading-snug font-semibold">{game.name}</h3>
                      <BasicBadge support={game.support} custom={game.custom} />
                    <p class="mt-0.5 text-[12px] text-mute">{storeLabels[game.detected[0].store]}</p>
                  </div>
                  <div class="flex flex-wrap gap-1">
                    <button class="btn btn-outline h-8 shrink-0" disabled={busy} onclick={() => addGame(game, game.detected[0].path)}>
                      {#if adding === game.id}<LoaderCircle size={14} class="animate-spin" /> Setting up…{:else}Start modding <ArrowRight size={14} />{/if}
                    </button>
                    {#if game.custom}
                      <button class="btn btn-ghost h-8 px-2 text-bad hover:text-bad" title="Remove from Firefellow" aria-label="Remove {game.name} from Firefellow" disabled={busy} onclick={() => (forgetting = game)}><Trash2 size={14} /></button>
                    {/if}
                  </div>
                </div>
              </article>
            {/each}
          </div>
        {:else}
          <p class="flex items-center gap-2 rounded-[12px] border border-dashed border-line px-4 py-3 text-dim">
            <Gamepad2 size={16} class="shrink-0 text-mute" /> No other supported games found.
          </p>
        {/if}
      </section>

      {#if other.length}
        <details class="group rounded-[12px] border border-line bg-surface">
          <summary class="flex cursor-pointer list-none items-center gap-2 rounded-[11px] px-4 py-3 font-medium text-dim hover:bg-hover hover:text-fg">
            <ChevronDown size={15} class="transition-transform group-open:rotate-180" />
            <span class="group-open:hidden">Show all supported games</span>
            <span class="hidden group-open:inline">Hide other supported games</span>
          </summary>
          <ul class="grid grid-cols-2 gap-x-5 gap-y-1 border-t border-line-soft px-4 py-2 @min-[1400px]:grid-cols-3">
            {#each other as game (game.id)}
              <li class="flex min-w-0 items-center gap-2 py-1">
                <GameArt lazy name={game.name} steamAppId={game.steamAppId} class="h-7 w-[60px] shrink-0 rounded-md" text="text-[11px]" />
                <span class="min-w-0 flex-1 truncate" title={game.name}>{game.name}</span>
                 <BasicBadge support={game.support} custom={game.custom} />
                <button class="btn btn-ghost h-8 shrink-0" aria-label={`Locate folder for ${game.name}`} disabled={busy} onclick={() => addGame(game)}>
                  {#if adding === game.id}<LoaderCircle size={14} class="animate-spin" /> Setting up…{:else}<FolderSearch size={14} /> Locate folder…{/if}
                </button>
              </li>
            {/each}
          </ul>
        </details>
      {/if}

      <section class="flex items-center gap-4 rounded-[14px] border border-ember/30 bg-surface p-4" aria-labelledby="other-game">
        <div class="grid h-10 w-10 shrink-0 place-items-center rounded-xl bg-ember-lo text-ember"><Sparkles size={19} /></div>
        <div class="min-w-0 flex-1">
          <h2 id="other-game" class="font-display text-[15px] font-semibold">Is your game missing?</h2>
          <p class="mt-0.5 text-[12.5px] leading-relaxed text-dim">Ask Firefellow can look at the game, work out where its mods go, and set it up. You see the setup and approve it first.</p>
        </div>
        <button class="btn btn-outline shrink-0" onclick={() => assistant.askAbout("Set up a game for me: ")}>Set up another game</button>
      </section>
    </div>
  </div>
</section>

<Modal open={forgetting !== null} onclose={() => (forgetting = null)} labelledby="forget-game" width="420px">
  <div class="p-5">
    <h2 id="forget-game" class="font-display text-[16px] font-semibold">Remove {forgetting?.name} from Firefellow?</h2>
    <p class="mt-2 text-dim">Firefellow forgets how this game's mods are installed. The game itself isn't touched, and Ask Firefellow can set it up again.</p>
    <div class="mt-5 flex justify-end gap-2">
      <button class="btn btn-ghost" onclick={() => (forgetting = null)}>Cancel</button>
      <button class="btn btn-primary" onclick={forget}>Remove</button>
    </div>
  </div>
</Modal>

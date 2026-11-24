<script lang="ts">
  // The single bar at the top of the window: game switcher, navigation, Play,
  // account and settings, and the window buttons. Empty space drags the window.
  // `setup` is the first-run variant: just the brand and window buttons.

  import {
    ArrowLeft,
    Check,
    ChevronDown,
    Compass,
    Copy,
    Download,
    Layers,
    LibraryBig,
    ListOrdered,
    Minus,
    Play,
    Plus,
    RotateCw,
    Settings,
    Sparkles,
    Square,
    UserRound,
    X,
  } from "@lucide/svelte";
  import { onMount } from "svelte";
  import { api, isTauri } from "../api";
  import { assistant } from "../assistant.svelte";
  import { app, initials, type View } from "../state.svelte";
  import { updates } from "../updates.svelte";
  import GameArt from "./GameArt.svelte";

  let { setup = false }: { setup?: boolean } = $props();

  let gameMenu = $state(false);
  let updateMenu = $state(false);
  let newProfile = $state<string | null>(null);
  let maximized = $state(false);
  let launching = $state(false);

  // Games whose load order Hearth manages (plugins for Bethesda, mods for BG3).
  const LOAD_ORDER_FAMILIES = ["bethesda", "baldurs_gate3"];
  const nav: { id: View; label: string; icon: typeof Layers; show?: () => boolean }[] = [
    { id: "mods", label: "Mods", icon: Layers },
    { id: "collections", label: "Collections", icon: LibraryBig },
    { id: "browse", label: "Browse Nexus", icon: Compass },
    { id: "plugins", label: "Load order", icon: ListOrdered, show: () => LOAD_ORDER_FAMILIES.includes(app.game?.family ?? "") },
    { id: "downloads", label: "Downloads", icon: Download },
  ];

  const managed = $derived(app.state?.games.filter((g) => g.managed) ?? []);
  const profile = $derived(app.game?.profiles.find((p) => p.id === app.game?.activeProfile));
  const enabledMods = $derived(app.mods.filter((m) => m.enabled).length);

  async function win() {
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    return getCurrentWindow();
  }

  onMount(() => {
    if (!isTauri) return;
    let unlisten: (() => void) | undefined;
    win().then(async (w) => {
      maximized = await w.isMaximized();
      unlisten = await w.onResized(async () => (maximized = await w.isMaximized()));
    });
    return () => unlisten?.();
  });

  async function play() {
    if (!app.game) return;
    launching = true;
    if (app.deployDirty || app.deploying) await app.deploy();
    await app.guard("Couldn't launch", () => api.launchGame(app.game!.hasScriptExtender));
    setTimeout(() => (launching = false), 2500);
  }

  // The Nexus page is a native view drawn above everything; hide it while the
  // menu is open so the menu isn't covered.
  $effect(() => {
    app.menuOpen = gameMenu || updateMenu;
  });

  function onWindowClick(e: MouseEvent) {
    if (gameMenu && !(e.target as HTMLElement).closest("[data-game-menu]")) gameMenu = false;
    if (updateMenu && !(e.target as HTMLElement).closest("[data-update-menu]")) updateMenu = false;
  }
</script>

<svelte:window onclick={onWindowClick} onkeydown={(e) => e.key === "Escape" && (gameMenu = updateMenu = false)} />

<header class="relative z-20 flex h-12 shrink-0 items-stretch border-b border-line-soft bg-panel" data-tauri-drag-region>
  <!-- Brand -->
  <div class="pointer-events-none flex items-center gap-2 pr-2 pl-3.5" data-tauri-drag-region>
    <svg width="17" height="17" viewBox="0 0 24 24" aria-hidden="true">
      <path
        d="M12 2c1 3.5 5 5.6 5 10.2A5 5 0 0 1 12 17a5 5 0 0 1-5-4.8c0-2 1-3.4 2.2-4.6.3 1.5 1 2.4 2 2.9C10.8 7.6 11.2 4.6 12 2Z"
        fill="var(--color-ember)"
      />
      <path d="M5 20h14" stroke="var(--color-dim)" stroke-width="2" stroke-linecap="round" />
    </svg>
    {#if setup}<span class="text-[12.5px] font-semibold tracking-wide text-dim">Hearth</span>{/if}
  </div>

  {#if setup}
    {#if app.view === "browse"}
      <!-- Connecting Nexus before any game is set up: a way back. -->
      <div class="flex items-center">
        <button class="btn btn-ghost h-8" onclick={() => app.cancelNexusGuide()}><ArrowLeft size={15} /> Back to setup</button>
      </div>
    {/if}
  {:else}
    <!-- Game & profile -->
    <div class="relative flex items-center py-1.5 pr-1" data-game-menu>
      <button
        class="flex h-full max-w-[230px] items-center gap-2.5 rounded-lg pr-2 pl-1.5 text-left transition-colors hover:bg-hover {gameMenu ? 'bg-hover' : ''}"
        onclick={() => (gameMenu = !gameMenu)}
        aria-expanded={gameMenu}
        aria-haspopup="menu"
        title="Switch game or profile"
      >
        {#if app.game}
          <GameArt name={app.game.name} steamAppId={app.game.steamAppId} class="h-7 w-[60px] shrink-0 rounded-md" text="text-[11px]" />
        {/if}
        <div class="min-w-0 leading-tight">
          <div class="truncate text-[12.5px] font-semibold">{app.game?.name ?? "No game"}</div>
          <div class="truncate text-[11px] text-mute">{profile?.name ?? "Choose a game"}</div>
        </div>
        <ChevronDown size={14} class="shrink-0 text-mute transition-transform {gameMenu ? 'rotate-180' : ''}" />
      </button>

      {#if gameMenu}
        <div class="absolute top-[calc(100%+2px)] left-0 z-30 w-[280px] rounded-[10px] border border-line bg-raised p-1 shadow-[var(--shadow-pop)]" style="animation: rise 120ms ease-out" role="menu">
          <div class="px-2 pt-1.5 pb-1 text-[10.5px] font-semibold tracking-wider text-mute uppercase">Games</div>
          {#each managed as g (g.id)}
            <button class="flex w-full items-center gap-2.5 rounded-md px-2 py-1.5 text-left hover:bg-hover" role="menuitem" onclick={() => { gameMenu = false; if (g.id !== app.game?.id) app.setGame(g.id); }}>
              <GameArt name={g.name} steamAppId={g.steamAppId} class="h-6 w-[51px] shrink-0 rounded" text="text-[10px]" />
              <span class="flex-1 truncate">{g.name}</span>
              {#if g.id === app.game?.id}<Check size={14} class="text-ember" />{/if}
            </button>
          {/each}
          <button class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-dim hover:bg-hover hover:text-fg" role="menuitem" onclick={() => { gameMenu = false; app.view = "settings"; }}>
            <Plus size={14} /> Add a game
          </button>

          {#if app.game}
            <div class="my-1 h-px bg-line"></div>
            <div class="px-2 pt-1 pb-1 text-[10.5px] font-semibold tracking-wider text-mute uppercase">Profiles</div>
            {#each app.game.profiles as p (p.id)}
              <button class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-hover" role="menuitem" onclick={() => { gameMenu = false; if (p.id !== app.game?.activeProfile) app.switchProfile(p.id); }}>
                <span class="flex-1 truncate">{p.name}</span>
                {#if p.id === app.game.activeProfile}<Check size={14} class="text-ember" />{/if}
              </button>
            {/each}
            {#if newProfile === null}
              <button class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-dim hover:bg-hover hover:text-fg" role="menuitem" onclick={() => (newProfile = "")}>
                <Plus size={14} /> New profile
              </button>
            {:else}
              <form class="p-1" onsubmit={(e) => { e.preventDefault(); if (newProfile?.trim()) { app.createProfile(newProfile.trim()); gameMenu = false; } newProfile = null; }}>
                <!-- svelte-ignore a11y_autofocus -->
                <input class="field h-7 w-full text-[12.5px]" placeholder="Profile name" bind:value={newProfile} autofocus onkeydown={(e) => e.key === "Escape" && (newProfile = null)} />
              </form>
            {/if}
          {/if}
        </div>
      {/if}
    </div>

    <div class="my-3 w-px bg-line-soft"></div>

    <!-- Navigation -->
    <nav class="flex items-stretch pl-1" aria-label="Main">
      {#each nav as item (item.id)}
        {#if !item.show || item.show()}
          {@const active = app.view === item.id}
          <button
            class="group relative isolate flex items-center gap-2 px-3 transition-colors {active ? 'text-fg' : 'text-dim hover:text-fg'}"
            aria-current={active ? "page" : undefined}
            title={item.label}
            onclick={() => (app.view = item.id)}
          >
            <span class="absolute inset-x-1 inset-y-2 -z-10 rounded-md transition-colors {active ? '' : 'group-hover:bg-hover/70'}"></span>
            <item.icon size={16} class={active ? "text-ember" : ""} />
            <!-- Narrow windows show icons only, except for the page you're on. -->
            <span class="font-medium {active ? '' : 'hidden min-[1180px]:inline'}">{item.label}</span>
            {#if item.id === "mods" && enabledMods}
              <span class="tabular text-[11px] text-mute">{enabledMods}</span>
            {:else if item.id === "downloads" && app.activeDownloads}
              <span class="tabular rounded-full bg-ember px-1.5 text-[10.5px] leading-[16px] font-semibold text-on-accent">{app.activeDownloads}</span>
            {/if}
            {#if active}<span class="absolute inset-x-3 bottom-0 h-[2px] rounded-full bg-ember"></span>{/if}
          </button>
        {/if}
      {/each}
    </nav>
  {/if}

  <div class="flex-1" data-tauri-drag-region></div>

  {#if !setup}
    <div class="flex items-center gap-1.5 pr-2">
      {#if updates.stage === "ready" || updates.stage === "installing"}
        <!-- A new version is downloaded and waiting for a restart. -->
        <div class="relative" data-update-menu>
          <button
            class="flex h-8 items-center gap-1.5 rounded-full border border-ok/40 bg-ok-lo px-3 text-[12.5px] font-semibold text-ok transition-colors hover:border-ok"
            onclick={() => (updateMenu = !updateMenu)}
            aria-expanded={updateMenu}
          >
            <RotateCw size={13} class={updates.stage === "installing" ? "animate-spin" : ""} />
            <span class="hidden min-[1100px]:inline">Restart to update</span>
            <span class="min-[1100px]:hidden">Update</span>
          </button>
          {#if updateMenu}
            <div class="absolute top-[calc(100%+8px)] right-0 z-30 w-[320px] rounded-[12px] border border-line bg-raised p-4 shadow-[var(--shadow-pop)]" style="animation: rise 120ms ease-out">
              <div class="font-display text-[15px] font-semibold">Hearth {updates.version} is ready</div>
              {#if updates.notes}
                <p class="mt-1.5 max-h-40 overflow-y-auto text-[12.5px] whitespace-pre-line text-dim">{updates.notes}</p>
              {:else}
                <p class="mt-1.5 text-[12.5px] text-dim">It installs in a few seconds and Hearth reopens by itself. Your mods and settings stay as they are.</p>
              {/if}
              {#if updates.busyReason}
                <p class="mt-2 rounded-lg bg-warn-lo px-2.5 py-1.5 text-[12px] text-warn">{updates.busyReason} Restarting now stops it.</p>
              {/if}
              <div class="mt-3 flex justify-end gap-2">
                <button class="btn btn-ghost h-8" onclick={() => (updateMenu = false)}>Later</button>
                <button class="btn btn-primary h-8" disabled={updates.stage === "installing"} onclick={() => updates.install()}>
                  {updates.stage === "installing" ? "Restarting…" : "Restart now"}
                </button>
              </div>
            </div>
          {/if}
        </div>
      {/if}

      <button
        class="btn btn-primary h-8 px-4 font-semibold"
        disabled={!app.game || launching}
        onclick={play}
        title={app.game?.hasScriptExtender ? `Launches through ${app.game.scriptExtenderName}` : "Deploys any changes, then starts the game"}
      >
        <Play size={14} fill="currentColor" />
        {launching ? "Launching…" : app.game?.hasScriptExtender ? `Play with ${app.game.scriptExtenderName}` : "Play"}
      </button>

      <button
        class="grid h-8 w-8 place-items-center rounded-lg transition-colors {assistant.open ? 'bg-hover text-ember' : 'text-dim hover:bg-hover hover:text-fg'}"
        onclick={() => assistant.toggle()}
        title="Ask Hearth"
        aria-label="Ask Hearth"
        aria-pressed={assistant.open}
      >
        <Sparkles size={16} />
      </button>

      <button
        class="ml-1 grid h-8 w-8 place-items-center rounded-full transition-colors hover:bg-hover"
        onclick={() => (app.state?.nexus ? (app.view = "settings") : app.connectNexus())}
        title={app.state?.nexus ? `${app.state.nexus.name} · ${app.state.nexus.isPremium ? "Premium" : "Nexus Mods"}` : "Connect Nexus Mods"}
        aria-label={app.state?.nexus ? "Nexus Mods account" : "Connect Nexus Mods"}
      >
        {#if app.state?.nexus}
          <span class="grid h-7 w-7 place-items-center rounded-full text-[11px] font-bold {app.state.nexus.isPremium ? 'bg-ember text-on-accent' : 'bg-raised text-fg'}">
            {initials(app.state.nexus.name)}
          </span>
        {:else}
          <span class="grid h-7 w-7 place-items-center rounded-full border border-dashed border-mute/60 text-mute"><UserRound size={14} /></span>
        {/if}
      </button>

      <button
        class="grid h-8 w-8 place-items-center rounded-lg transition-colors {app.view === 'settings' ? 'bg-hover text-ember' : 'text-dim hover:bg-hover hover:text-fg'}"
        onclick={() => (app.view = "settings")}
        title="Settings"
        aria-label="Settings"
        aria-current={app.view === "settings" ? "page" : undefined}
      >
        <Settings size={16} />
      </button>
    </div>
  {/if}

  {#if isTauri}
    <div class="flex border-l border-line-soft">
      <button class="grid w-11 place-items-center text-dim hover:bg-hover hover:text-fg" aria-label="Minimize" onclick={async () => (await win()).minimize()}>
        <Minus size={15} />
      </button>
      <button class="grid w-11 place-items-center text-dim hover:bg-hover hover:text-fg" aria-label={maximized ? "Restore" : "Maximize"} onclick={async () => (await win()).toggleMaximize()}>
        {#if maximized}<Copy size={12} />{:else}<Square size={12} />{/if}
      </button>
      <button class="grid w-11 place-items-center text-dim hover:bg-[#e81123] hover:text-white" aria-label="Close" onclick={async () => (await win()).close()}>
        <X size={16} />
      </button>
    </div>
  {/if}
</header>

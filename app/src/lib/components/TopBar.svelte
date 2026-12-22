<script lang="ts">
  // The single bar at the top of the window: game switcher, navigation, Play,
  // account and settings, and the window buttons. Empty space drags the window.
  // Under a tiling window manager or the desktop's own title bar (Linux) there
  // are no window buttons and nothing drags; see desktop.svelte.ts.
  // `setup` is the first-run variant, with no game-specific controls.

  import {
    ArrowLeft,
    Check,
    ChevronDown,
    Compass,
    Copy,
    Download,
    Gamepad2,
    Layers,
    LibraryBig,
    ListOrdered,
    Minus,
    Play,
    Plus,
    RotateCw,
    Save,
    Settings,
    SlidersHorizontal,
    Sparkles,
    Square,
    UserRound,
    X,
  } from "@lucide/svelte";
  import { onMount, tick } from "svelte";
  import { isTauri } from "../api";
  import { assistant } from "../assistant.svelte";
  import { desktop } from "../desktop.svelte";
  import { app, initials, type View } from "../state.svelte";
  import { updates } from "../updates.svelte";
  import ProfilesDialog from "./ProfilesDialog.svelte";
  import GameArt from "./GameArt.svelte";
  import { menuKeyboard } from "./menuKeyboard";
  import Toggle from "./Toggle.svelte";

  let { setup = false }: { setup?: boolean } = $props();

  // Only Hearth's own title bar moves the window and has window buttons.
  const ownTitleBar = $derived(desktop.titleBar === "hearth");
  const drag = $derived(ownTitleBar ? true : undefined);

  let gameMenu = $state(false);
  let updateMenu = $state(false);
  let newProfile = $state<string | null>(null);
  let maximized = $state(false);
  let gameTrigger = $state<HTMLButtonElement>();
  let updateTrigger = $state<HTMLButtonElement>();
  let profileInput = $state<HTMLInputElement>();
  let managingProfiles = $state(false);
  let newProfileButton = $state<HTMLButtonElement>();
  let navElement = $state<HTMLElement>();
  let navFocus = $state<View | null>(null);
  let spacer = $state<HTMLElement>();

  // Games whose load order Hearth manages (plugins for Bethesda and Oblivion Remastered, mods for BG3, archives for Cyberpunk, mod ids for Kingdom Come).
  const LOAD_ORDER_FAMILIES = ["bethesda", "oblivion_remastered", "baldurs_gate3", "red_engine", "kingdom_come", "elden_ring", "hogwarts_legacy"];
  const nav: { id: View; label: string; icon: typeof Layers; show?: () => boolean }[] = [
    { id: "games", label: "Games", icon: Gamepad2 },
    { id: "mods", label: "Mods", icon: Layers },
    { id: "collections", label: "Collections", icon: LibraryBig },
    { id: "browse", label: "Browse Nexus", icon: Compass },
    { id: "plugins", label: "Load order", icon: ListOrdered, show: () => LOAD_ORDER_FAMILIES.includes(app.game?.family ?? "") },
    { id: "downloads", label: "Downloads", icon: Download },
    { id: "saves", label: "Saves", icon: Save, show: () => app.game?.managesInis === true },
  ];

  const managed = $derived(app.state?.games.filter((g) => g.managed) ?? []);
  const profile = $derived(app.game?.profiles.find((p) => p.id === app.game?.activeProfile));
  const enabledMods = $derived(app.mods.filter((m) => m.enabled).length);
  const visibleNav = $derived(nav.filter((item) => !item.show || item.show()));
  const currentNav = $derived(visibleNav.find((item) => item.id === app.view)?.id ?? visibleNav[0].id);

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

  // Nav labels never wrap. When the bar runs out of room (narrow window, long
  // Play label, sign-in buttons) it gives way a step at a time: first the
  // items move closer together, then labels turn into icons one by one, least
  // used first. The page you're on keeps its label, and every button keeps its
  // name for screen readers and a tooltip. A step comes back once the free
  // space would hold it again, with some slack so the bar doesn't flicker.
  const DROP_ORDER: View[] = ["saves", "browse", "plugins", "games", "collections", "downloads", "mods"];
  // 0: as designed. 1: tighter items. n > 1: also n - 1 labels hidden.
  let navSqueeze = $state(0);
  const droppable = $derived(DROP_ORDER.filter((id) => id !== app.view && visibleNav.some((item) => item.id === id)));
  const hiddenLabels = $derived(new Set(droppable.slice(0, Math.max(0, navSqueeze - 1))));

  $effect(() => {
    if (!spacer || !navElement) return;
    const free = spacer;
    const nav = navElement;
    let fitting = false;
    // Room needed to undo the last step, from the hidden label's text width
    // (a hidden label still reports it) plus the 8px gap it brings back.
    const undoCost = () => {
      if (navSqueeze === 1) return nav.querySelectorAll("button").length * 8;
      const label = nav.querySelector<HTMLElement>(`[data-view="${droppable[navSqueeze - 2]}"] [data-nav-label]`);
      return label ? label.scrollWidth + 8 : 0;
    };
    const fit = async () => {
      if (fitting) return;
      fitting = true;
      try {
        // The spacer is the bar's free room; 0 means the items fill it or overflow.
        for (let step = 0; step < 12; step++) {
          const room = free.getBoundingClientRect().width;
          const max = 1 + droppable.length;
          if (room < 1 && navSqueeze < max) navSqueeze = Math.min(navSqueeze + 1, max);
          else if (navSqueeze > max) navSqueeze = max;
          else if (navSqueeze > 0 && room >= undoCost() + 16) navSqueeze--;
          else break;
          await tick();
        }
      } finally {
        fitting = false;
      }
    };
    const observer = new ResizeObserver(() => void fit());
    observer.observe(free);
    if (free.parentElement) observer.observe(free.parentElement);
    return () => observer.disconnect();
  });

  // The Nexus page is a native view drawn above everything; hide it while the
  // menu is open so the menu isn't covered.
  $effect(() => {
    app.topBarMenuOpen = gameMenu || updateMenu || managingProfiles;
  });

  function onMenuOutside(e: Event) {
    if (!(e.target instanceof Element)) return;
    if (gameMenu && !e.target.closest("[data-game-menu]")) closeGameMenu();
    if (updateMenu && !e.target.closest("[data-update-menu]")) updateMenu = false;
  }

  function closeGameMenu(restoreFocus = false) {
    gameMenu = false;
    newProfile = null;
    if (restoreFocus) gameTrigger?.focus();
  }

  async function editProfile() {
    newProfile ??= "";
    await tick();
    profileInput?.focus();
  }

  function cancelProfile() {
    newProfileButton?.focus();
    newProfile = null;
  }

  function onNavKey(event: KeyboardEvent) {
    const buttons = [...(navElement?.querySelectorAll("button") ?? [])];
    const index = buttons.findIndex((button) => button === event.target);
    if (index < 0) return;
    let next: number;
    switch (event.key) {
      case "ArrowRight": next = (index + 1) % buttons.length; break;
      case "ArrowLeft": next = (index + buttons.length - 1) % buttons.length; break;
      case "Home": next = 0; break;
      case "End": next = buttons.length - 1; break;
      default: return;
    }
    event.preventDefault();
    buttons[next].focus();
  }

  async function onShortcut(event: KeyboardEvent) {
    if (setup || event.defaultPrevented || event.isComposing || !event.ctrlKey || event.altKey || event.metaKey || event.shiftKey
      || document.querySelector("dialog[open]") || (app.assistantOpen && !app.assistantDocked)) return;
    if (event.key.toLowerCase() === "f") {
      event.preventDefault();
      closeGameMenu();
      updateMenu = false;
      app.view = "mods";
      await tick();
      document.getElementById("mod-search")?.focus();
      return;
    }
    if (!/^[1-7]$/.test(event.key)) return;
    const item = nav[Number(event.key) - 1];
    if (!visibleNav.includes(item)) return;
    event.preventDefault();
    closeGameMenu();
    updateMenu = false;
    app.view = item.id;
    await tick();
    navElement?.querySelector<HTMLButtonElement>(`[data-view="${item.id}"]`)?.focus();
  }
</script>

<svelte:window onclick={onMenuOutside} onfocusin={onMenuOutside} onkeydown={onShortcut} />

<header class="relative z-20 flex h-12 shrink-0 items-stretch border-b border-line-soft bg-panel" data-tauri-drag-region={drag}>
  <!-- Brand -->
  <div class="pointer-events-none flex items-center gap-2 pr-2 pl-3.5" data-tauri-drag-region={drag}>
    <svg width="17" height="17" viewBox="0 -0.5 16 16" aria-hidden="true">
      <path d="M2 13V8A6 6 0 0 1 14 8V13H11.6V8A3.6 3.6 0 0 0 4.4 8V13Z" fill="var(--color-dim)" />
      <path
        d="M8.6 6.5C8.6 8.2 10.4 9 10.4 10.8A2.4 2.4 0 0 1 5.6 10.8Q5.6 9.6 6.6 8.8L7.2 9.7Q7.2 8 8.6 6.5Z"
        fill="var(--color-ember)"
      />
    </svg>
    {#if setup}<span class="text-[12.5px] font-semibold tracking-wide text-dim">Hearth</span>{/if}
  </div>

  {#if setup}
    {#if app.view === "browse" || app.view === "settings"}
      <!-- A way back when connecting Nexus before any game is set up. -->
      <div class="flex items-center">
        <button
          class="btn btn-ghost h-8"
          onclick={() => {
            app.cancelNexusGuide();
            // Any view but browse or settings shows the welcome screen during setup.
            app.view = "mods";
          }}
        ><ArrowLeft size={15} /> Back to setup</button>
      </div>
    {/if}
  {:else}
    <!-- Game & profile -->
    <div class="relative flex items-center py-1.5 pr-1" data-game-menu>
      <button
        bind:this={gameTrigger}
        class="flex h-full max-w-[230px] items-center gap-2.5 rounded-lg pr-2 pl-1.5 text-left transition-colors hover:bg-hover {gameMenu ? 'bg-hover' : ''}"
        onclick={() => {
          if (app.switchingGame || app.launchingGame !== null) return;
          if (gameMenu) closeGameMenu();
          else gameMenu = true;
        }}
        aria-expanded={gameMenu}
        aria-haspopup="menu"
        aria-controls={gameMenu ? "game-switch-menu" : undefined}
        aria-disabled={app.switchingGame || app.launchingGame !== null}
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
        <div class="absolute top-[calc(100%+2px)] left-0 z-30 max-h-[calc(100dvh-56px)] w-[280px] overflow-y-auto rounded-[10px] border border-line bg-raised p-1 shadow-[var(--shadow-pop)]" style="animation: rise 120ms ease-out"
          use:menuKeyboard={{ trigger: gameTrigger ?? null, close: () => closeGameMenu() }}>
          <div id="game-switch-menu" role="menu" aria-label="Games and profiles">
            <div role="presentation" class="px-2 pt-1.5 pb-1 text-[10.5px] font-semibold tracking-wider text-mute uppercase">Games</div>
            {#each managed as g (g.id)}
              <button class="flex w-full items-center gap-2.5 rounded-md px-2 py-1.5 text-left hover:bg-hover" role="menuitem" tabindex="-1" aria-current={g.id === app.game?.id ? "true" : undefined} onclick={() => { closeGameMenu(true); if (g.id !== app.game?.id) app.setGame(g.id); }}>
                <GameArt name={g.name} steamAppId={g.steamAppId} class="h-6 w-[51px] shrink-0 rounded" text="text-[10px]" />
                <span class="flex-1 truncate">{g.name}</span>
                {#if g.id === app.game?.id}<Check size={14} class="text-ember" />{/if}
              </button>
            {/each}
            <button class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-dim hover:bg-hover hover:text-fg" role="menuitem" tabindex="-1" onclick={() => { closeGameMenu(true); app.view = "games"; }}>
              <Plus size={14} /> Add a game
            </button>

            {#if app.game}
              <div role="separator" class="my-1 h-px bg-line"></div>
              <div role="presentation" class="px-2 pt-1 pb-1 text-[10.5px] font-semibold tracking-wider text-mute uppercase">Profiles</div>
              {#each app.game.profiles as p (p.id)}
                <button class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-hover" role="menuitem" tabindex="-1" aria-current={p.id === app.game.activeProfile ? "true" : undefined} onclick={() => { closeGameMenu(true); if (p.id !== app.game?.activeProfile) app.switchProfile(p.id); }}>
                  <span class="flex-1 truncate">{p.name}</span>
                  {#if p.id === app.game.activeProfile}<Check size={14} class="text-ember" />{/if}
                </button>
              {/each}
              <button bind:this={newProfileButton} class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-dim hover:bg-hover hover:text-fg"
                role="menuitem" tabindex="-1" aria-expanded={newProfile !== null} aria-controls={newProfile !== null ? "new-profile-form" : undefined} onclick={editProfile}>
                <Plus size={14} /> New profile
              </button>
              {#if app.game.managesInis && profile}
                <div role="separator" class="my-1 h-px bg-line"></div>
                <div role="presentation" class="flex items-start gap-2 px-2 py-1.5">
                  <span aria-hidden="true" class="flex-1 text-[12.5px] leading-snug">Use separate game settings for this profile</span>
                  <Toggle menuItem checked={profile.separateSettings} label="Use separate game settings for this profile" onchange={(value) => app.setSeparateSettings(value)} />
                </div>
                {#if app.game.managesLocalSaves}
                  <div role="presentation" class="flex items-start gap-2 px-2 py-1.5">
                    <span aria-hidden="true" class="flex-1 text-[12.5px] leading-snug">Keep this profile's saves in their own folder</span>
                    <Toggle menuItem checked={profile.localSaves} label="Keep this profile's saves in their own folder" onchange={(value) => app.setLocalSaves(value)} />
                  </div>
                {/if}
              {/if}
              <button class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-dim hover:bg-hover hover:text-fg" role="menuitem" tabindex="-1"
                onclick={() => { closeGameMenu(true); managingProfiles = true; }}>
                <SlidersHorizontal size={14} /> Manage profiles…
              </button>
            {/if}
          </div>
          {#if newProfile !== null}
            <form id="new-profile-form" class="space-y-2 p-1" onsubmit={(e) => {
              e.preventDefault();
              const name = newProfile?.trim();
              if (!name) return;
              closeGameMenu(true);
              app.createProfile(name);
            }}>
              <input bind:this={profileInput} class="field h-7 w-full text-[12.5px]" placeholder="Profile name" aria-label="Profile name" bind:value={newProfile} />
              <div class="flex justify-end gap-1">
                <button type="button" class="btn btn-ghost" onclick={cancelProfile}>Cancel</button>
                <button class="btn btn-primary" disabled={!newProfile.trim()}>Add profile</button>
              </div>
            </form>
          {/if}
        </div>
      {/if}
    </div>

    <div class="my-3 w-px bg-line-soft"></div>

    <!-- Navigation -->
    <nav bind:this={navElement} class="flex items-stretch pl-1" aria-label="Main">
      {#each visibleNav as item (item.id)}
        {@const active = app.view === item.id}
        {@const shortcut = nav.indexOf(item) + 1}
        <button
          class="focus-inset group relative isolate flex items-center gap-2 px-2 whitespace-nowrap transition-colors {navSqueeze ? '' : 'min-[1100px]:px-3'} {active ? 'text-fg' : 'text-dim hover:text-fg'}"
          aria-current={active ? "page" : undefined}
          aria-keyshortcuts="Control+{shortcut}"
          tabindex={(navFocus ?? currentNav) === item.id ? 0 : -1}
          data-view={item.id}
          title="{item.label} (Ctrl+{shortcut})"
          onkeydown={onNavKey}
          onfocus={() => (navFocus = item.id)}
          onblur={() => (navFocus = null)}
          onclick={() => (app.view = item.id)}
        >
          <span class="absolute inset-x-1 inset-y-2 -z-10 rounded-md transition-colors {active ? '' : 'group-hover:bg-hover/70'}"></span>
          <item.icon size={16} class={active ? "text-ember" : ""} />
          <!-- A crowded bar hides some labels, never the page you're on. -->
          <span data-nav-label class="font-medium {hiddenLabels.has(item.id) ? 'sr-only' : ''}">{item.label}</span>
          {#if item.id === "mods" && app.bulkModUpdateCount}
            <span title="{app.bulkModUpdateCount} mod {app.bulkModUpdateCount === 1 ? 'update' : 'updates'}" class="tabular rounded-full bg-ember px-1.5 text-[10.5px] leading-[16px] font-semibold text-on-accent">{app.bulkModUpdateCount}<span class="sr-only"> mod updates</span></span>
          {:else if item.id === "mods" && enabledMods}
            <span class="tabular text-[11px] text-mute">{enabledMods}<span class="sr-only"> enabled</span></span>
          {:else if item.id === "downloads" && app.activeDownloads}
            <span class="tabular rounded-full bg-ember px-1.5 text-[10.5px] leading-[16px] font-semibold text-on-accent">{app.activeDownloads}<span class="sr-only"> active downloads</span></span>
          {/if}
          {#if active}<span class="absolute inset-x-3 bottom-0 h-[2px] rounded-full bg-ember"></span>{/if}
        </button>
      {/each}
    </nav>
  {/if}

  <div bind:this={spacer} class="flex-1" data-tauri-drag-region={drag}></div>

  {#if app.ready}
    <button
      class="btn btn-ghost mr-1.5 self-center px-2 {app.assistantOpen ? 'bg-hover text-fg' : ''}"
      title="Ask Hearth"
      aria-label="Ask Hearth"
      aria-haspopup="dialog"
      aria-expanded={app.assistantOpen}
      onclick={() => assistant.toggle()}
    >
      <Sparkles size={16} class="text-ember" />
      <span class={setup ? "" : "hidden min-[1440px]:inline"}>Ask Hearth</span>
    </button>
  {/if}

  {#if !setup}
    <div class="flex items-center gap-1.5 pr-2">
      {#if updates.stage === "ready" || updates.stage === "installing"}
        <!-- A new version is downloaded and waiting for a restart. -->
        <div class="relative" data-update-menu>
          <button
            bind:this={updateTrigger}
            class="flex h-8 items-center gap-1.5 rounded-full border border-ok/40 bg-ok-lo px-3 text-[12.5px] font-semibold text-ok transition-colors hover:border-ok"
            onclick={() => (updateMenu = !updateMenu)}
            aria-expanded={updateMenu}
            aria-haspopup="menu"
            aria-controls={updateMenu ? "app-update-menu" : undefined}
          >
            <RotateCw size={13} class={updates.stage === "installing" ? "animate-spin" : ""} />
            <span class="hidden min-[1440px]:inline">Restart to update</span>
            <span class="min-[1440px]:hidden">Update</span>
          </button>
          {#if updateMenu}
            <div class="absolute top-[calc(100%+8px)] right-0 z-30 w-[320px] rounded-[12px] border border-line bg-raised p-4 shadow-[var(--shadow-pop)]" style="animation: rise 120ms ease-out"
              use:menuKeyboard={{ trigger: updateTrigger ?? null, close: () => (updateMenu = false) }}>
              <div id="app-update-title" class="font-display text-[15px] font-semibold">Hearth {updates.version} is ready</div>
              {#if updates.notes}
                <p id="app-update-notes" class="mt-1.5 max-h-40 overflow-y-auto text-[12.5px] whitespace-pre-line text-dim">{updates.notes}</p>
              {:else}
                <p id="app-update-notes" class="mt-1.5 text-[12.5px] text-dim">It installs in a few seconds and Hearth reopens by itself. Your mods and settings stay as they are.</p>
              {/if}
              {#if updates.busyReason}
                <p id="app-update-warning" class="mt-2 rounded-lg bg-warn-lo px-2.5 py-1.5 text-[12px] text-warn">{updates.busyReason} Restarting now stops it.</p>
              {/if}
              <div id="app-update-menu" role="menu" aria-labelledby="app-update-title"
                aria-describedby={updates.busyReason ? "app-update-notes app-update-warning" : "app-update-notes"} class="mt-3 flex justify-end gap-2">
                <button role="menuitem" tabindex="-1" class="btn btn-ghost h-8" onclick={() => { updateMenu = false; updateTrigger?.focus(); }}>Later</button>
                <button role="menuitem" tabindex="-1" class="btn btn-primary h-8" disabled={updates.stage === "installing"} onclick={() => { updateMenu = false; updateTrigger?.focus(); updates.install(); }}>
                  {updates.stage === "installing" ? "Restarting…" : "Restart now"}
                </button>
              </div>
            </div>
          {/if}
        </div>
      {/if}

      <button
        class="btn btn-primary h-8 px-4 font-semibold"
        disabled={!app.game || app.switchingGame || app.launchingGame !== null}
        onclick={() => app.playGame()}
        title={app.state?.linux
          ? app.game?.family === "elden_ring"
            ? "Uses your Steam launch settings. Configure Steam to use Mod Engine 2 or Seamless Co-op under Proton before playing with those mods."
            : app.game?.scriptExtenderName
            ? `Starts through Steam. Configure Steam launch options to use ${app.game.scriptExtenderName} under Proton.`
            : "Deploys any changes, then starts the game through Steam"
          : app.game?.hasScriptExtender ? `Launches through ${app.game.scriptExtenderName}` : "Deploys any changes, then starts the game"}
      >
        <Play size={14} fill="currentColor" />
        {app.launchingGame ? "Launching…" : app.state?.linux ? "Play through Steam" : app.game?.hasScriptExtender ? `Play with ${app.game.scriptExtenderName}` : "Play"}
      </button>

      {#if !app.state?.nexus && app.state?.nexusOauth}
        <button class="btn btn-primary h-8 px-3 text-[12.5px]" onclick={() => app.loginWithNexus()}>Log in with Nexus Mods</button>
        <button class="btn btn-outline h-8 px-3 text-[12.5px]" onclick={() => app.connectNexus()}>Use an API key instead</button>
      {:else}
      <button
        class="ml-1 grid h-8 w-8 place-items-center rounded-full transition-colors hover:bg-hover"
        onclick={() => (app.state?.nexus ? (app.view = "settings") : app.connectNexus())}
        title={app.state?.nexus ? `${app.state.nexus.name} · ${app.state.nexus.isPremium ? "Premium" : "Nexus Mods"}` : "Connect Nexus Mods"}
        aria-label={app.state?.nexus ? `${initials(app.state.nexus.name)}, Nexus Mods account` : "Connect Nexus Mods"}
      >
        {#if app.state?.nexus}
          <span class="grid h-7 w-7 place-items-center rounded-full text-[11px] font-bold {app.state.nexus.isPremium ? 'bg-ember text-on-accent' : 'bg-raised text-fg'}">
            {initials(app.state.nexus.name)}
          </span>
        {:else}
          <span class="grid h-7 w-7 place-items-center rounded-full border border-dashed border-mute/60 text-mute"><UserRound size={14} /></span>
        {/if}
      </button>
      {/if}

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

  {#if isTauri && ownTitleBar}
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

<ProfilesDialog open={managingProfiles} onclose={() => (managingProfiles = false)} />

<script lang="ts">
  // Embedded Nexus Mods browser. The page itself is a native child webview
  // owned by the Rust side, laid over `host`; this component only reports
  // where it should sit and draws the toolbar. Download/collection buttons on
  // the site produce nxm:// links, which the Rust side intercepts.

  import {
    ArrowLeft,
    ArrowRight,
    CircleAlert,
    CircleCheck,
    ClipboardCheck,
    Compass,
    KeyRound,
    X,
    House,
    Info,
    LibraryBig,
    LoaderCircle,
    MousePointerClick,
    RotateCw,
  } from "@lucide/svelte";
  import { onDestroy, onMount, untrack } from "svelte";
  import { api, isTauri, listen, type BrowserNav, type BrowserRect } from "../lib/api";
  import { app } from "../lib/state.svelte";

  let host = $state<HTMLElement>();
  let address = $state("");
  let editing = $state(false);
  let loading = $state(true);
  let external = $state(false);
  // Reactive so the dialog and navigation effects below catch up once the
  // first (slow, background) show finishes.
  let shown = $state(false);
  let destroyed = false;
  let hiddenForModal = false;

  // A game set up on this PC may have no page on Nexus Mods.
  const domain = $derived(app.game?.nexusDomain || null);
  const home = $derived(domain ? `https://www.nexusmods.com/games/${domain}` : "https://www.nexusmods.com/");
  const latestToast = $derived(app.toasts.at(-1));

  function rect(): BrowserRect | null {
    if (!host) return null;
    const r = host.getBoundingClientRect();
    return { x: r.left, y: r.top, width: r.width, height: r.height };
  }

  async function show() {
    const r = rect();
    if (!r || !isTauri) return;
    const target = app.browserTarget;
    app.browserTarget = null;
    if (external) {
      if (target) openExternally(target);
      return;
    }
    const result = await app.guard("Couldn't open the browser", async () => {
      await api.browserShow(r, target ?? (shown ? null : home));
      return true;
    });
    // The view went away while the page was still opening: the hide from
    // onDestroy ran too early to catch it.
    if (destroyed) {
      if (result) await api.browserHide();
      return;
    }
    if (!result && app.state?.linux) {
      external = true;
      address = target ?? home;
      loading = false;
      await api.browserHide();
    }
    shown = true;
  }

  function openExternally(url = address || home) {
    app.guard("Couldn't open the system browser", () => api.openUrl(url));
  }

  function go(url: string) {
    editing = false;
    if (external) {
      address = url;
      openExternally(url);
    } else if (isTauri) app.guard("Couldn't open page", () => api.browserNavigate(url));
    else address = url;
  }

  function submitAddress(e: SubmitEvent) {
    e.preventDefault();
    let url = address.trim();
    if (!url) return;
    if (!/^https?:\/\//i.test(url)) {
      url = url.includes(".") && !url.includes(" ")
        ? `https://${url}`
        : `https://www.nexusmods.com/search?keyword=${encodeURIComponent(url)}`;
    }
    go(url);
  }

  onMount(() => {
    let unlisten: (() => void) | undefined;
    listen<BrowserNav>("browser-nav", (n) => {
      if (!editing) address = n.url;
      loading = n.loading;
    }).then((u) => {
      if (destroyed) u();
      else unlisten = u;
    });

    if (!isTauri) address = home;
    const ro = new ResizeObserver(() => {
      const r = rect();
      if (r && isTauri && shown && !external && !app.modalOpen) api.browserSetBounds(r);
    });
    if (host) ro.observe(host);
    show();
    return () => {
      ro.disconnect();
      unlisten?.();
    };
  });

  onDestroy(() => {
    destroyed = true;
    if (isTauri) api.browserHide();
  });

  // Native views draw above HTML, so hide the page while a dialog is open.
  // Only re-show after a hide this effect did; the first show is onMount's.
  $effect(() => {
    const open = app.modalOpen;
    if (!isTauri || !shown) return;
    untrack(() => {
      if (open) {
        hiddenForModal = true;
        api.browserHide();
      } else if (hiddenForModal) {
        hiddenForModal = false;
        show();
      }
    });
  });

  // Another part of the app asked to open a page (e.g. a collection download).
  $effect(() => {
    const target = app.browserTarget;
    if (target && shown) {
      app.browserTarget = null;
      go(target);
    }
  });
</script>

<section class="flex min-h-0 flex-1 flex-col">
  <div class="flex h-12 shrink-0 items-center gap-1 border-b border-line-soft bg-panel px-2">
    {#if !external}
      <button class="btn btn-ghost h-8 px-2" aria-label="Back" onclick={() => api.browserGo("back")}><ArrowLeft size={16} /></button>
      <button class="btn btn-ghost h-8 px-2" aria-label="Forward" onclick={() => api.browserGo("forward")}><ArrowRight size={16} /></button>
      <button class="btn btn-ghost h-8 px-2" aria-label="Reload" onclick={() => api.browserGo("reload")}>
        {#if loading}<LoaderCircle size={15} class="animate-spin" />{:else}<RotateCw size={15} />{/if}
      </button>
    {/if}
    <button class="btn btn-ghost h-8 px-2" aria-label="Game home" onclick={() => go(home)}><House size={16} /></button>

    <form class="mx-1 min-w-0 flex-1" onsubmit={submitAddress}>
      <input
        class="field h-8 w-full font-mono text-[12px] text-dim focus:text-fg"
        bind:value={address}
        onfocus={(e) => { editing = true; e.currentTarget.select(); }}
        onblur={() => (editing = false)}
        aria-label="Address"
        spellcheck="false"
      />
    </form>

    {#if domain}
      <button class="btn btn-ghost h-8" onclick={() => go(`https://www.nexusmods.com/games/${domain}/mods`)}>
        <Compass size={15} /> Mods
      </button>
      <button class="btn btn-ghost h-8" onclick={() => go(`https://www.nexusmods.com/games/${domain}/collections`)}>
        <LibraryBig size={15} /> Collections
      </button>
    {/if}
    {#if app.state?.linux}
      <button class="btn btn-ghost h-8" onclick={() => openExternally()}>Open in browser</button>
    {/if}
  </div>

  {#if app.nexusGuide}
    <div class="flex shrink-0 items-center gap-4 border-b border-ember/30 bg-ember-lo px-4 py-3">
      <KeyRound size={18} class="shrink-0 text-ember" />
      <ol class="min-w-0 flex-1 list-inside list-decimal text-[12.5px] text-dim marker:text-ember">
        <li><span class="text-fg">Log in</span> to Nexus Mods {external ? "in your browser" : "below"} if it asks.</li>
        <li>Scroll to <b class="text-fg">Personal API Key</b> at the bottom and click <b class="text-fg">Copy</b> (or <b class="text-fg">Request an API key</b> first).</li>
        <li>Come back here and click <b class="text-fg">Paste &amp; connect</b>.</li>
      </ol>
      <button class="btn btn-primary shrink-0" onclick={() => app.pasteNexusKey()}>
        <ClipboardCheck size={15} /> Paste &amp; connect
      </button>
      <button class="btn btn-ghost h-8 shrink-0 px-2" aria-label="Close instructions" onclick={() => app.cancelNexusGuide()}>
        <X size={15} />
      </button>
    </div>
  {:else if app.modUpdateGuide ?? app.browserGuide}
    {@const g = (app.modUpdateGuide ?? app.browserGuide)!}
    <div class="flex shrink-0 items-center gap-3 border-b border-info/30 bg-info-lo px-4 py-2.5">
      <MousePointerClick size={17} class="shrink-0 text-info" />
      <div class="min-w-0 flex-1 text-[12.5px]">
        <span class="font-semibold text-fg">{g.kind === "update" ? "Mod update" : "Collection download"} {g.index} of {g.count}: {g.modName}.</span>
        <span class="text-dim">Click <b>Slow download</b> (or <b>Mod Manager Download</b>) {external ? "in your browser" : "below"}. Firefellow continues automatically.</span>
      </div>
      {#if g.kind === "update"}
        <button class="btn btn-ghost h-7 text-[12px]" onclick={() => api.cancelModUpdateGuide()}>Cancel</button>
      {:else}
        <button class="btn btn-ghost h-7 text-[12px]" onclick={() => (app.view = "collections")}>View progress</button>
      {/if}
    </div>
  {:else if latestToast}
    <!-- Toasts are hidden under the native page, so mirror the latest one here. -->
    <div class="flex shrink-0 items-center gap-2 border-b border-line-soft bg-raised px-4 py-2 text-[12.5px]" style="animation: rise 140ms ease-out">
      {#if latestToast.kind === "ok"}<CircleCheck size={15} class="text-ok" />
      {:else if latestToast.kind === "error"}<CircleAlert size={15} class="text-bad" />
      {:else}<Info size={15} class="text-info" />{/if}
      <span class="font-medium">{latestToast.title}</span>
      {#if latestToast.body}<span class="truncate text-dim">{latestToast.body}</span>{/if}
    </div>
  {/if}

  <div bind:this={host} class="relative min-h-0 flex-1 bg-bg">
    {#if external}
      <div class="grid h-full place-items-center text-center">
        <p class="text-dim">Open Nexus Mods in your browser and register Nexus links in Firefellow Settings to start downloads from there.</p>
      </div>
    {:else if !isTauri}
      <div class="grid h-full place-items-center text-center">
        <div>
          <Compass size={28} class="mx-auto text-mute" />
          <p class="mt-2 text-dim">The Nexus Mods site appears here in the desktop app.</p>
          <p class="mt-1 font-mono text-[12px] text-mute">{address}</p>
        </div>
      </div>
    {/if}
  </div>
</section>

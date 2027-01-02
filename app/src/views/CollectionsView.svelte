<script lang="ts">
  import {
    ArrowDownToLine,
    ChevronDown,
    CircleAlert,
    CircleCheck,
    CircleDashed,
    Download,
    ExternalLink,
    Compass,
    LibraryBig,
    LoaderCircle,
    MousePointerClick,
    Package,
    Pause,
    Play,
    Trash2,
    X,
  } from "@lucide/svelte";
  import { onDestroy } from "svelte";
  import {
    api,
    type AuthoredCollectionView,
    type CollectionItemProgress,
    type CollectionProgress,
    type InstalledCollection,
  } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import Progress from "../lib/components/Progress.svelte";
  import CollectionAuthor from "./CollectionAuthor.svelte";
  import { app, formatBytes, formatClock } from "../lib/state.svelte";

  let input = $state("");
  let creating = $state((globalThis as { __HEARTH_AUTHORING?: boolean }).__HEARTH_AUTHORING === true);
  let editingId = $state<number | null>(null);
  let authored = $state<AuthoredCollectionView[]>([]);
  let optional = $state<Set<string>>(new Set());
  let starting = $state(false);
  let resuming = $state<string | null>(null);

  // The preview lives in app state so links caught in the embedded browser can open it.
  const preview = $derived(app.collectionPreview);
  const loading = $derived(app.collectionLoading);

  $effect(() => {
    app.authoringOpen = creating;
  });
  // An app event can switch views with the wizard open; it closes with the
  // view, so the flag must not keep the native browser hidden.
  onDestroy(() => (app.authoringOpen = false));

  $effect(() => {
    if (app.view !== "collections" || !app.game) return;
    void api.listAuthoredCollections().then((rows) => (authored = rows)).catch(() => (authored = []));
  });

  function savedCollection() {
    creating = false;
    editingId = null;
    void api.listAuthoredCollections().then((rows) => (authored = rows)).catch(() => {});
  }

  $effect(() => {
    const p = app.collectionPreview;
    optional = new Set(p ? p.mods.filter((m) => m.optional && !m.alreadyInstalled).map((m) => m.key) : []);
  });

  async function load() {
    if (input.trim()) await app.previewCollection(input.trim());
  }

  async function install() {
    starting = true;
    await app.installCollection([...optional]);
    starting = false;
    if (!app.collectionPreview) input = "";
  }

  /** Nexus pages open in the Browse tab (downloads are caught there); other sites in the system browser. */
  function openItemPage(url: string) {
    let host = "";
    try {
      host = new URL(url).hostname;
    } catch {
      return;
    }
    if (host === "nexusmods.com" || host.endsWith(".nexusmods.com")) {
      app.browserTarget = url;
      app.view = "browse";
    } else {
      api.openUrl(url);
    }
  }

  function browseCollections() {
    app.browserTarget = app.game?.nexusDomain
      ? `https://www.nexusmods.com/games/${app.game.nexusDomain}/collections`
      : "https://www.nexusmods.com/collections";
    app.view = "browse";
  }

  const required = $derived(preview?.mods.filter((m) => !m.optional) ?? []);
  const optionals = $derived(preview?.mods.filter((m) => m.optional) ?? []);
  const external = $derived(
    preview?.mods.filter((m) => m.source === "browse" || m.source === "manual" || m.source === "direct") ?? [],
  );
  const toClick = $derived(
    preview && !preview.canAutoDownload
      ? preview.mods.filter(
          (m) => m.source === "nexus" && !m.alreadyInstalled && (!m.optional || optional.has(m.key)),
        ).length
      : 0,
  );

  async function resume(session: string) {
    resuming = session;
    await app.guard("Couldn't resume collection", () => api.collectionResume(session));
    resuming = null;
  }

  const history = $derived(app.collections.filter((c) => ["done", "failed", "cancelled"].includes(c.stage)));
  const current = $derived(app.collections.filter((c) => !["done", "failed", "cancelled"].includes(c.stage)));

  // ---- installed collections ----
  const installed = $derived(app.installedCollections);
  /** null follows the default: history starts collapsed once a collection is installed. */
  let historyOpen = $state<boolean | null>(null);
  const historyShown = $derived(historyOpen ?? installed.length === 0);
  let toggling = $state<string | null>(null);
  let removingCollection = $state<InstalledCollection | null>(null);
  let removingBusy = $state(false);
  const modNames = $derived(new Map(app.mods.map((m) => [m.id, m.name])));
  const enabledIds = $derived(new Set(app.mods.filter((m) => m.enabled).map((m) => m.id)));

  /** Disable all spares what Remove keeps: mods installed separately or used by another collection. */
  function disableable(c: InstalledCollection) {
    return c.remove.filter((id) => enabledIds.has(id)).length;
  }

  $effect(() => {
    if (app.view === "collections" && app.game) void app.refreshInstalledCollections();
  });

  function plural(n: number, word: string) {
    return `${n} ${word}${n === 1 ? "" : "s"}`;
  }

  /** "Revision 2 · 4 mods · 3 enabled · 1 missing" */
  function summary(c: InstalledCollection) {
    const parts = c.revision !== null ? [`Revision ${c.revision}`] : [];
    parts.push(plural(c.modIds.length, "mod"), `${c.enabled} enabled`);
    if (c.missing) parts.push(`${c.missing} missing`);
    if (c.installing) parts.push("Updating now");
    return parts.join(" · ");
  }

  async function setEnabled(c: InstalledCollection, enabled: boolean) {
    toggling = c.key;
    try {
      await app.setCollectionEnabled(c, enabled);
    } finally {
      toggling = null;
    }
  }

  /** Previews the newer revision; installing it goes through the normal collection install. */
  function updateCollection(c: InstalledCollection) {
    if (!c.slug || !c.latestRevision || !app.game) return;
    void app.previewCollection(
      `https://www.nexusmods.com/games/${app.game.nexusDomain}/collections/${c.slug}/revisions/${c.latestRevision}`,
    );
  }

  function closeRemoveCollection() {
    if (!removingBusy) removingCollection = null;
  }

  async function confirmRemoveCollection(c: InstalledCollection) {
    removingBusy = true;
    try {
      await app.removeCollection(c);
    } finally {
      removingBusy = false;
    }
    removingCollection = null;
  }

  const stageText: Record<CollectionProgress["stage"], string> = {
    paused: "Paused",
    downloading: "Downloading",
    deploying: "Deploying",
    ordering: "Applying load order",
    done: "Completed",
    failed: "Stopped",
    cancelled: "Cancelled",
  };

  /** Nexus files a free account clicks Slow download for, one page at a time. */
  function clicks(c: CollectionProgress): CollectionItemProgress[] {
    return c.items.filter((i) => i.state === "waitingUser" && i.needsClick);
  }

  /** Mods from outside Nexus Mods: the player gets them from their page or skips them. */
  function outside(c: CollectionProgress): CollectionItemProgress[] {
    return c.items.filter((i) => i.state === "waitingUser" && !i.needsRoot && !i.needsClick);
  }

  /** "Downloading · phase 1 of 2 · 3 of 5 mods installed · 1 failed" */
  function status(c: CollectionProgress, live: boolean) {
    const installed = c.items.filter((i) => i.state === "installed").length;
    if (c.stage === "paused") return `Paused: ${installed} of ${c.items.length} installed`;
    const failed = c.items.filter((i) => i.state === "failed").length;
    const parts = [stageText[c.stage]];
    if (live && c.phases > 1) parts.push(`phase ${c.phase + 1} of ${c.phases}`);
    parts.push(`${installed} of ${c.items.length} mods installed`);
    if (failed) parts.push(`${failed} failed`);
    return parts.join(" · ");
  }
</script>

<section class="flex min-h-0 flex-1 flex-col overflow-y-auto">
  <header class="px-6 pt-5 pb-4">
    <h1 class="font-display text-[22px] leading-tight font-semibold">Collections</h1>
    <p class="mt-0.5 text-[12.5px] text-mute">
      Install a whole curated mod list, with its options, mod order and load order, in one go.
    </p>
  </header>

  <form class="mx-6 flex gap-2" onsubmit={(e) => { e.preventDefault(); load(); }}>
    <div class="relative flex-1">
      <LibraryBig size={15} class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-mute" />
      <input
        class="field h-10 w-full pl-9"
        placeholder="Paste a collection link, e.g. nexusmods.com/games/skyrimspecialedition/collections/abc123"
        bind:value={input}
        aria-label="Collection link"
      />
    </div>
    <button class="btn btn-primary h-10" disabled={loading || !input.trim()}>
      {#if loading}<LoaderCircle size={15} class="animate-spin" />{/if}
      Preview
    </button>
  </form>
  <div class="mx-6 mt-3 flex items-center gap-3">
    <button class="btn btn-primary" onclick={() => { editingId = null; creating = true; }}>
      <Package size={15} /> New collection
      <span class="rounded bg-black/10 px-1.5 py-0.5 text-[10.5px] font-semibold">Beta</span>
    </button>
    <button class="btn btn-outline" onclick={() => app.openCollectionFile()}>Open a collection file</button>
    <button class="btn btn-outline" onclick={browseCollections}>
      <Compass size={15} class="text-ember" /> Browse collections on Nexus Mods
    </button>
    <span class="text-[12px] text-mute">Click the download button on any collection there and it opens here.</span>
  </div>

  {#if installed.length}
    <div class="mx-6 mt-6">
      <h2 class="font-display text-[15px] font-semibold">Installed collections</h2>
      <div class="mt-2 flex flex-col gap-2">
        {#each installed as c, i (c.key)}
          {@const total = c.modIds.length}
          {@const busy = toggling === c.key}
          <article class="rounded-[12px] border border-line bg-surface" aria-labelledby="installed-collection-{i}">
            <div class="flex flex-wrap items-center gap-3 p-4">
              <div class="grid h-10 w-10 shrink-0 place-items-center rounded-lg bg-ember-lo text-ember"><LibraryBig size={19} /></div>
              <div class="min-w-0 flex-1 basis-60">
                <div class="flex min-w-0 items-center gap-2">
                  <span id="installed-collection-{i}" class="truncate font-display text-[15px] font-semibold">{c.name}</span>
                  {#if c.updateAvailable && !c.installing}
                    <span class="shrink-0 rounded bg-ember-lo px-1.5 py-0.5 text-[10.5px] font-semibold text-ember">Revision {c.latestRevision} available</span>
                  {/if}
                </div>
                <div class="mt-0.5 text-[12px] text-mute">
                  {#if app.game}<span class="font-medium text-dim">{app.game.name}</span>{" · "}{/if}{summary(c)}
                </div>
              </div>
              <div class="flex flex-wrap items-center justify-end gap-2">
                {#if c.updateAvailable && c.onNexus && !c.installing}
                  <button class="btn btn-primary h-8" disabled={app.collectionLoading} onclick={() => updateCollection(c)}>
                    <ArrowDownToLine size={15} /> Update
                  </button>
                {/if}
                <button class="btn btn-outline h-8" onclick={() => app.showCollectionMods(c)}>View mods</button>
                <button class="btn btn-ghost h-8" disabled={busy || c.installing || c.enabled === total} onclick={() => setEnabled(c, true)}>Enable all</button>
                <button
                  class="btn btn-ghost h-8"
                  disabled={busy || c.installing || disableable(c) === 0}
                  title={c.keep.length ? "Mods you installed separately or that another collection uses stay on" : undefined}
                  onclick={() => setEnabled(c, false)}
                >Disable all</button>
                <button class="btn btn-ghost h-8 text-bad hover:bg-bad-lo hover:text-bad" disabled={c.installing} onclick={() => (removingCollection = c)}>
                  <Trash2 size={15} /> Remove collection
                </button>
              </div>
            </div>
          </article>
        {/each}
      </div>
    </div>
  {/if}

  {#snippet collection(c: CollectionProgress)}
      {@const installed = c.items.filter((i) => i.state === "installed").length}
      {@const skipped = c.items.filter((i) => i.state === "skipped").length}
      {@const w = clicks(c)}
      {@const away = outside(c)}
      {@const live = ["downloading", "deploying", "ordering"].includes(c.stage)}
      {@const paused = c.stage === "paused"}
      <article class="rounded-[12px] border border-line bg-surface" style="animation: rise 160ms ease-out">
        <div class="flex items-center gap-3 p-4">
          <div class="grid h-10 w-10 shrink-0 place-items-center rounded-lg {c.stage === 'done' ? 'bg-ok-lo text-ok' : c.stage === 'failed' ? 'bg-bad-lo text-bad' : 'bg-ember-lo text-ember'}">
            {#if c.stage === "done"}<CircleCheck size={19} />
            {:else if c.stage === "failed"}<CircleAlert size={19} />
            {:else if paused}<Pause size={19} />
            {:else}<Package size={19} />{/if}
          </div>
          <div class="min-w-0 flex-1">
            <div class="truncate font-display text-[15px] font-semibold">{c.name}</div>
            <div class="text-[12px] text-mute">{status(c, live)}</div>
          </div>
          {#if live && w.length}
            <button class="btn btn-primary" onclick={() => api.collectionOpenNext(c.session)}>
              <MousePointerClick size={15} /> Open next download ({w.length})
            </button>
          {/if}
          {#if paused}
            <button class="btn btn-primary" disabled={resuming !== null} onclick={() => resume(c.session)}>
              {#if resuming === c.session}<LoaderCircle size={15} class="animate-spin" />{:else}<Play size={15} />{/if}
              Resume
            </button>
          {/if}
          {#if live || paused}
            <button class="btn btn-ghost" onclick={() => app.guard("Couldn't cancel", () => api.collectionCancel(c.session))}>Cancel</button>
          {/if}
        </div>
        <div class="px-4 pb-3"><Progress value={installed + (paused ? 0 : skipped)} total={c.items.length} tone={c.stage === "failed" ? "bad" : c.stage === "done" ? "ok" : "ember"} /></div>
        {#if c.error}<p class="mx-4 mb-3 text-[12.5px] text-bad">{c.error}</p>{/if}
        {#if live && c.limitedUntil}
          <p class="mx-4 mb-3 rounded-lg bg-info-lo px-3 py-2 text-[12.5px] text-info" role="status">
            Nexus Mods is limiting requests from your account, so downloads are waiting. Firefellow continues at {formatClock(c.limitedUntil)}. You can leave Firefellow open.
          </p>
        {/if}
        {#if live && w.length}
          <p class="mx-4 mb-3 rounded-lg bg-info-lo px-3 py-2 text-[12.5px] text-info">
            Free Nexus accounts download one mod at a time. Click <b>Open next download</b>: the page opens right here in Firefellow. Click <b>Slow download</b> and Firefellow takes it from there and opens the next one.
          </p>
        {/if}
        {#if live && away.length}
          <p class="mx-4 mb-3 rounded-lg bg-warn-lo px-3 py-2 text-[12.5px] text-warn">
            {away.length === 1 ? "1 mod comes" : `${away.length} mods come`} from outside Nexus Mods, so Firefellow can't download {away.length === 1 ? "it" : "them"} for you. Follow the note next to {away.length === 1 ? "it" : "each one"}, or click <b>Skip</b> to finish the collection without {away.length === 1 ? "it" : "them"}.
          </p>
        {/if}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (Long lists can be scrolled from the keyboard.) -->
        <ul class="max-h-64 overflow-y-auto border-t border-line-soft" tabindex="0" aria-label="Mods in {c.name}">
          {#each c.items as item (item.key)}
            <li class="flex items-center gap-3 px-4 py-1.5 text-[12.5px]">
              <span class="grid w-4 shrink-0 place-items-center">
                {#if item.state === "installed"}<CircleCheck size={14} class="text-ok" />
                {:else if item.state === "failed"}<CircleAlert size={14} class="text-bad" />
                {:else if item.state === "downloading" || item.state === "installing"}<LoaderCircle size={14} class="animate-spin text-ember" />
                {:else if item.state === "waitingUser"}<MousePointerClick size={14} class="text-info" />
                {:else if item.state === "skipped"}<X size={14} class="text-mute" />
                {:else}<CircleDashed size={14} class="text-mute/60" />{/if}
              </span>
              <span class="min-w-0 flex-1 truncate {item.state === 'installed' || item.state === 'skipped' ? 'text-mute' : ''}">{item.name}</span>
              {#if item.state === "downloading"}
                <span class="w-40"><Progress value={item.received} total={item.total} size="xs" /></span>
              {:else if live && item.state === "waitingUser"}
                {#if item.error}<span class="max-w-[40%] truncate text-mute" title={item.error}>{item.error}</span>{/if}
                {#if item.needsRoot}
                  <button class="flex shrink-0 items-center gap-1 text-info hover:underline" onclick={() => app.chooseCollectionRoot(c.session, item.key)}>
                    Choose folder
                  </button>
                {/if}
                {#if item.url}
                  <button class="flex shrink-0 items-center gap-1 text-info hover:underline" onclick={() => openItemPage(item.url!)}>
                    Open page <ExternalLink size={12} />
                  </button>
                {/if}
                <button class="shrink-0 text-mute hover:text-fg hover:underline" onclick={() => app.guard("Couldn't skip", () => api.collectionSkip(c.session, item.key))}>Skip</button>
              {:else if item.error}
                <span class="max-w-[50%] break-words {item.state === 'failed' ? 'text-bad' : 'text-mute'}">{item.error}</span>
              {/if}
            </li>
          {/each}
        </ul>
      </article>
  {/snippet}

  {#if authored.length}
    <div class="mx-6 mt-6">
      <h2 class="font-display text-[15px] font-semibold">Your collections</h2>
      <ul class="mt-2 flex flex-col gap-2">
        {#each authored as item (item.id)}
          <li class="flex items-center gap-3 rounded-[12px] border border-line bg-surface px-4 py-3">
            <div class="min-w-0 flex-1">
              <div class="truncate font-medium">{item.name}</div>
              <div class="text-[12px] text-mute">Version {item.version} · revision {item.revision} · {item.exports.length} saved file{item.exports.length === 1 ? "" : "s"}</div>
            </div>
            <button class="btn btn-outline h-8" onclick={() => { editingId = item.id; creating = true; }}>Save again</button>
          </li>
        {/each}
      </ul>
    </div>
  {/if}

  <div class="mx-6 mt-6 mb-6 flex flex-col gap-4">
    {#each current as c (c.session)}
      {@render collection(c)}
    {/each}
    {#if history.length}
      <h2 class="font-display text-[15px] font-semibold">
        <button class="flex items-center gap-1.5" aria-expanded={historyShown} aria-controls="install-history" onclick={() => (historyOpen = !historyShown)}>
          <ChevronDown size={15} class="text-mute transition-transform {historyShown ? '' : '-rotate-90'}" />
          Install history
        </button>
      </h2>
      <div id="install-history" class="flex flex-col gap-4" hidden={!historyShown}>
        {#if historyShown}
          {#each history as c (c.session)}
            {@render collection(c)}
          {/each}
        {/if}
      </div>
    {:else if !current.length && !installed.length}
      <div class="grid place-items-center rounded-[14px] border border-dashed border-line py-16 text-center">
        <div class="mb-3 grid h-12 w-12 place-items-center rounded-2xl bg-ember-lo text-ember"><LibraryBig size={22} /></div>
        <div class="font-display text-[15px] font-semibold">No collections installing</div>
        <p class="mt-1 max-w-sm text-dim">Browse collections on Nexus Mods, or paste a link above. You'll see everything a collection contains before anything installs.</p>
      </div>
    {/if}
  </div>
</section>

<CollectionAuthor
  open={creating}
  collectionId={editingId}
  onclose={() => { creating = false; editingId = null; }}
  onsaved={savedCollection}
/>

<Modal open={removingCollection !== null} onclose={closeRemoveCollection} labelledby="remove-collection-title" width="460px">
  {#if removingCollection}
    {@const c = removingCollection}
    <div class="min-h-0 overflow-y-auto p-5">
      <h2 id="remove-collection-title" class="font-display text-[16px] font-semibold">Remove {c.name}?</h2>
      {#if c.remove.length}
        <p class="mt-2 text-dim">
          Firefellow removes the files it deployed for {plural(c.remove.length, "mod")} and deletes their installed files from Firefellow. Any downloaded archives stay in Downloads so you can reinstall.
        </p>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (Long lists can be scrolled from the keyboard.) -->
        <ul class="mt-3 max-h-40 space-y-1 overflow-y-auto rounded-md border border-line p-3" tabindex="0" aria-label="Mods to remove">
          {#each c.remove as id (id)}
            <li class="break-words">{modNames.get(id) ?? `Mod ${id}`}</li>
          {/each}
        </ul>
      {:else}
        <p class="mt-2 text-dim">Every mod in this collection is still needed, so nothing is uninstalled. Firefellow stops listing it as a collection.</p>
      {/if}
      {#if c.keep.length}
        <p class="mt-3 text-dim">Firefellow keeps {c.keep.length === 1 ? "this mod" : `these ${c.keep.length} mods`}:</p>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (Long lists can be scrolled from the keyboard.) -->
        <ul class="mt-2 max-h-40 space-y-1 overflow-y-auto rounded-md border border-line p-3" tabindex="0" aria-label="Mods to keep">
          {#each c.keep as kept (kept.modId)}
            <li class="break-words">{kept.name} <span class="text-mute">· {kept.reason}</span></li>
          {/each}
        </ul>
      {/if}
      <div class="mt-5 flex justify-end gap-2">
        <!-- svelte-ignore a11y_autofocus (Start on the safe action in the confirmation dialog.) -->
        <button class="btn btn-ghost" autofocus disabled={removingBusy} onclick={closeRemoveCollection}>Cancel</button>
        <button class="btn bg-bad text-on-accent" disabled={removingBusy} onclick={() => confirmRemoveCollection(c)}>{removingBusy ? "Removing…" : "Remove collection"}</button>
      </div>
    </div>
  {/if}
</Modal>

<Modal open={preview !== null} onclose={() => (app.collectionPreview = null)} label="Collection preview" width="640px">
  {#if preview}
    <div class="relative shrink-0 border-b border-line">
      {#if preview.image}
        <img src={preview.image} alt="" class="h-36 w-full object-cover opacity-80" />
        <div class="absolute inset-0 bg-gradient-to-t from-panel via-panel/40 to-transparent"></div>
      {/if}
      <div class="relative p-5 {preview.image ? '-mt-16' : ''}">
        <div class="text-[11.5px] font-semibold tracking-wider text-ember uppercase">{preview.gameName} · Collection</div>
        <h2 class="mt-1 font-display text-[20px] font-semibold">{preview.name}</h2>
        <div class="mt-0.5 text-[12.5px] text-dim">by {preview.author} · revision {preview.revision}</div>
      </div>
    </div>

    <div class="min-h-0 flex-1 overflow-y-auto p-5">
      {#if preview.summary}<p class="mb-4 text-dim">{preview.summary}</p>{/if}

      <div class="grid grid-cols-3 gap-2">
        <div class="rounded-lg bg-surface p-3"><div class="text-[11px] text-mute uppercase">Mods</div><div class="mt-0.5 font-display text-[18px] font-semibold tabular">{required.length}</div></div>
        <div class="rounded-lg bg-surface p-3"><div class="text-[11px] text-mute uppercase">Optional</div><div class="mt-0.5 font-display text-[18px] font-semibold tabular">{optionals.length}</div></div>
        <div class="rounded-lg bg-surface p-3"><div class="text-[11px] text-mute uppercase">Download</div><div class="mt-0.5 font-display text-[18px] font-semibold tabular">{formatBytes(preview.totalBytes)}</div></div>
      </div>

      {#if toClick > 0}
        <div class="mt-4 flex gap-2.5 rounded-lg border border-info/30 bg-info-lo p-3 text-[12.5px]">
          <MousePointerClick size={16} class="mt-px shrink-0 text-info" />
          <div>
            <div class="font-medium text-fg">{toClick} downloads need a click on Nexus Mods</div>
            <div class="mt-0.5 text-dim">Free accounts can't download automatically. Firefellow opens each page in turn and continues on its own once you click <b>Slow download</b>. Everything after that is automatic. Nexus Premium downloads everything unattended.</div>
          </div>
        </div>
      {/if}

      {#if external.length}
        <div class="mt-3 flex gap-2.5 rounded-lg border border-warn/30 bg-warn-lo p-3 text-[12.5px]">
          <CircleAlert size={16} class="mt-px shrink-0 text-warn" />
          <div>
            <div class="font-medium text-fg">{external.length} mod(s) come from outside Nexus Mods</div>
            <div class="mt-0.5 text-dim">{external.map((m) => m.name).join(", ")}. You'll get instructions for these during the install.</div>
          </div>
        </div>
      {/if}

      {#if optionals.length}
        <div class="mt-5 mb-2 flex items-center">
          <h3 class="flex-1 text-[12px] font-semibold tracking-wider text-mute uppercase">Optional mods</h3>
          <button class="text-[12px] text-dim hover:text-fg" onclick={() => (optional = optional.size === optionals.length ? new Set() : new Set(optionals.map((m) => m.key)))}>
            {optional.size === optionals.length ? "Select none" : "Select all"}
          </button>
        </div>
        <div class="flex flex-col gap-px overflow-hidden rounded-lg border border-line">
          {#each optionals as m (m.key)}
            <label class="flex cursor-pointer items-center gap-3 bg-surface px-3 py-2 hover:bg-hover">
              <input
                type="checkbox"
                class="h-4 w-4 accent-[var(--color-ember)]"
                checked={optional.has(m.key)}
                disabled={m.alreadyInstalled}
                onchange={(e) => {
                  const next = new Set(optional);
                  if (e.currentTarget.checked) next.add(m.key);
                  else next.delete(m.key);
                  optional = next;
                }}
              />
              <span class="min-w-0 flex-1 truncate">{m.name}</span>
              {#if m.alreadyInstalled}<span class="text-[11.5px] text-ok">Installed</span>
              {:else if m.sizeBytes}<span class="text-[11.5px] text-mute tabular">{formatBytes(m.sizeBytes)}</span>{/if}
            </label>
          {/each}
        </div>
      {/if}
    </div>

    <div class="flex shrink-0 items-center gap-2 border-t border-line p-4">
      {#if preview.adult}<span class="rounded bg-bad-lo px-2 py-0.5 text-[11px] font-semibold text-bad">18+</span>{/if}
      <div class="flex-1"></div>
      <button class="btn btn-ghost" onclick={() => (app.collectionPreview = null)}>Cancel</button>
      <button class="btn btn-primary" disabled={starting} onclick={install}>
        <Download size={15} /> Install collection
      </button>
    </div>
  {/if}
</Modal>

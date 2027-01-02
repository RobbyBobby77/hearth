<script lang="ts">
  import {
    ArrowDownToLine,
    ArrowUpFromLine,
    CircleAlert,
    CircleCheck,
    CircleMinus,
    ExternalLink,
    FolderOpen,
    GripVertical,
    History,
    LoaderCircle,
    MoreHorizontal,
    PackagePlus,
    Pencil,
    PowerOff,
    Undo2,
    RefreshCw,
    Search,
    Tags,
    Trash2,
    TriangleAlert,
    X,
  } from "@lucide/svelte";
  import { onDestroy, tick, untrack } from "svelte";
  import { api, isTauri, type CategoryView, type ModView, type RemoveModsResult } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import Toggle from "../lib/components/Toggle.svelte";
  import ConflictDetails from "./ConflictDetails.svelte";
  import { menuKeyboard } from "../lib/components/menuKeyboard";
  import { assistant } from "../lib/assistant.svelte";
  import { updateDetail, updateProgress, updateSummary } from "../lib/modUpdates";
  import { nudge, Reorder } from "../lib/reorder.svelte";
  import { app, formatBytes, formatClock, timeAgo } from "../lib/state.svelte";

  type Filter = "all" | "enabled" | "disabled" | "conflicts" | "updates";
  let filter = $state<Filter>("all");
  let query = $state("");
  let menuFor = $state<{ mod: ModView; x: number; y: number; trigger: HTMLButtonElement } | null>(null);
  let renaming = $state<{ mod: ModView; name: string } | null>(null);
  let removing = $state<ModView[] | null>(null);
  let removalResult = $state<RemoveModsResult | null>(null);
  let bulkBusy = $state(false);
  let removingMods = $state(false);
  let selectedIds = $state.raw<Set<number>>(new Set());
  let selectionAnchor = $state<number>();
  let selectAll = $state<HTMLInputElement>();
  let confirmDisableAll = $state(false);
  let list = $state<HTMLElement>();
  let reorderAnnouncement = $state("");
  let keyboardReordering = false;
  // Alt+Up/Down pressed while a move saves: each press still counts, in order.
  let queuedMoves: { id: number; direction: -1 | 1; focused: HTMLElement }[] = [];
  let categoryFilter = $state("all");
  let groupBy = $state(false);
  let collapsed = $state<number[]>([]);
  let categorizing = $state<number[] | null>(null);
  let categoryChoice = $state("");
  let managingCategories = $state(false);
  let newCategoryName = $state("");
  let categoryRenames = $state<Record<number, string>>({});
  let deletingCategory = $state<CategoryView | null>(null);
  let deletingCategoryBusy = $state(false);
  let conflictsFor = $state<number | null>(null);

  const counts = $derived({
    all: app.mods.length,
    enabled: app.mods.filter((m) => m.enabled).length,
    disabled: app.mods.filter((m) => !m.enabled).length,
    conflicts: app.mods.filter((m) => m.overwrites || m.overwrittenBy).length,
    updates: app.bulkModUpdateCount,
  });

  const progress = $derived(app.modUpdateProgress);
  const paused = $derived(!!progress?.downloadId && app.downloads.some((d) => d.id === progress?.downloadId && d.state === "paused"));
  const notice = $derived(app.modUpdateNotice?.run.game === app.game?.id ? app.modUpdateNotice : null);
  const recent = $derived(new Map(notice?.run.items.map((item) => [item.modId, item])));

  const shownCollection = $derived(app.installedCollections.find((c) => c.key === app.modsCollectionFilter));
  const collectionMods = $derived(new Set(shownCollection?.modIds ?? []));
  // "View mods" on a collection narrows this page for that visit only.
  onDestroy(() => (app.modsCollectionFilter = "all"));
  $effect(() => {
    // The collection was removed, or another game is active.
    if (app.modsCollectionFilter !== "all" && !app.installedCollections.some((c) => c.key === app.modsCollectionFilter)) {
      app.modsCollectionFilter = "all";
    }
  });

  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    const matching = app.mods.filter((m) => {
      if (app.modsCollectionFilter !== "all" && !collectionMods.has(m.id)) return false;
      if (filter === "enabled" && !m.enabled) return false;
      if (filter === "disabled" && m.enabled) return false;
      if (filter === "conflicts" && !(m.overwrites || m.overwrittenBy)) return false;
      if (filter === "updates" && !app.currentModUpdates.has(m.id)) return false;
      if (categoryFilter !== "all" && String(m.categoryId) !== String(categoryFilter)) return false;
      return !q || m.name.toLowerCase().includes(q) || m.author?.toLowerCase().includes(q) || m.categoryName.toLowerCase().includes(q);
    });
    if (filter !== "updates") return matching;
    return [
      ...matching.filter((m) => !app.currentModUpdates.get(m.id)?.collection),
      ...matching.filter((m) => app.currentModUpdates.get(m.id)?.collection),
    ];
  });

  // Ask Hearth points at a mod: show it, whatever the list was narrowed to.
  $effect(() => {
    const id = assistant.highlightMod;
    if (id === null) return;
    untrack(() => {
      if (shown.some((mod) => mod.id === id) && !groupBy) return;
      filter = "all";
      query = "";
      categoryFilter = "all";
      collapsed = [];
      app.modsCollectionFilter = "all";
    });
  });

  const canReorder = $derived(filter === "all" && !query.trim() && categoryFilter === "all" && app.modsCollectionFilter === "all");
  const displayGroups = $derived.by(() => {
    if (!groupBy) return [{ id: -1, name: "", mods: shown }];
    const categories = new Map(app.categories.map((category) => [category.id, category.kind]));
    const buckets = new Map<number, { id: number; name: string; kind?: string; mods: ModView[] }>();
    for (const mod of shown) {
      const id = mod.categoryId ?? -1;
      let bucket = buckets.get(id);
      if (!bucket) {
        bucket = { id, name: mod.categoryName, kind: categories.get(id), mods: [] };
        buckets.set(id, bucket);
      }
      bucket.mods.push(mod);
    }
    return [...buckets.values()].sort((a, b) => {
      if (a.kind === "uncategorized") return 1;
      if (b.kind === "uncategorized") return -1;
      return a.name.localeCompare(b.name);
    });
  });
  const visibleMods = $derived(groupBy
    ? displayGroups.flatMap((group) => collapsed.includes(group.id) ? [] : group.mods)
    : shown);
  const selected = $derived(visibleMods.filter((mod) => selectedIds.has(mod.id)));
  const allSelected = $derived(visibleMods.length > 0 && selected.length === visibleMods.length);
  const removalNames = $derived(new Map(removing?.map((mod) => [mod.id, mod.name])));

  $effect(() => {
    // Filtered-out and uninstalled mods no longer take part in bulk actions.
    if (selected.length !== selectedIds.size) selectedIds = new Set(selected.map((mod) => mod.id));
    if (selectionAnchor !== undefined && !visibleMods.some((mod) => mod.id === selectionAnchor)) selectionAnchor = undefined;
  });

  function selectRow(event: MouseEvent, mod: ModView) {
    const anchor = event.shiftKey ? visibleMods.findIndex((item) => item.id === selectionAnchor) : -1;
    if (anchor !== -1) {
      const end = visibleMods.findIndex((item) => item.id === mod.id);
      const range = visibleMods.slice(Math.min(anchor, end), Math.max(anchor, end) + 1);
      const next = new Set(event.ctrlKey || event.metaKey ? selectedIds : []);
      for (const item of range) next.add(item.id);
      selectedIds = next;
      return;
    }

    const next = new Set(selectedIds);
    if (event.shiftKey || !next.delete(mod.id)) next.add(mod.id);
    selectedIds = next;
    selectionAnchor = mod.id;
  }

  function onRowClick(event: MouseEvent, mod: ModView) {
    if (event.target instanceof Element && event.target.closest("button, input, a, [data-mod-grip]")) return;
    if (event.ctrlKey || event.metaKey || event.shiftKey) {
      event.preventDefault();
      selectRow(event, mod);
    } else {
      selectionAnchor = mod.id;
    }
  }

  async function restoreListFocus() {
    await tick();
    if (document.activeElement === document.body) {
      if (selectAll && !selectAll.disabled) selectAll.focus();
      else document.getElementById("mod-search")?.focus();
    }
  }

  function clearSelection() {
    selectedIds = new Set();
    selectionAnchor = undefined;
    void restoreListFocus();
  }

  function selectVisible() {
    selectedIds = new Set(visibleMods.map((mod) => mod.id));
  }

  function onListKey(event: KeyboardEvent) {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "a") {
      event.preventDefault();
      selectVisible();
    } else if (event.key === "Escape" && selected.length) {
      event.preventDefault();
      clearSelection();
    }
  }

  async function setSelectedEnabled(enabled: boolean) {
    bulkBusy = true;
    try {
      await app.setModsEnabled(selected, enabled);
    } finally {
      bulkBusy = false;
      void restoreListFocus();
    }
  }

  const reorder = new Reorder<number>(saveOrder);

  function saveOrder(ids: number[]) {
    // Keep the global priority slots occupied by this category.
    const current = app.mods.map((mod) => mod.id);
    const installed = new Set(current);
    const moved = new Set(ids);
    const next = ids.filter((id) => installed.has(id)).values();
    return app.reorder(current.map((id) => moved.has(id) ? next.next().value! : id));
  }

  async function pickFiles() {
    if (!isTauri) return app.installFiles(["mock.7z"]);
    const { open } = await import("@tauri-apps/plugin-dialog");
    const picked = await open({
      multiple: true,
      title: "Install mods from archives",
      filters: [{ name: "Mod files", extensions: [
        "zip", "7z", "rar",
        ...(app.game?.family === "baldurs_gate3" ? ["pak"] : []),
        ...(app.game?.family === "sims4" ? ["package", "ts4script"] : []),
        ...(app.game?.family === "oblivion_remastered" ? ["esp", "esm", "bsa", "pak", "ucas", "utoc"] : []),
        ...(app.game?.family === "re_engine" ? ["pak", "lua"] : []),
      ] }],
    });
    if (picked) await app.installFiles(Array.isArray(picked) ? picked : [picked]);
  }

  function openMenu(mod: ModView, trigger: HTMLButtonElement, point?: MouseEvent) {
    const rect = trigger.getBoundingClientRect();
    const x = Math.max(0, Math.min(point?.clientX ?? rect.left, window.innerWidth - 220));
    const y = Math.max(0, Math.min(point?.clientY ?? rect.bottom, window.innerHeight - 230));
    menuFor = { mod, x, y, trigger };
  }

  function closeMenu(restoreFocus = false) {
    if (restoreFocus) menuFor?.trigger.focus();
    menuFor = null;
  }

  function chooseMenuAction(action: (mod: ModView) => void) {
    const mod = menuFor?.mod;
    if (!mod) return;
    closeMenu(true);
    action(mod);
  }

  async function moveMod(mod: ModView, peers: ModView[], direction: -1 | 1, focused: HTMLElement) {
    if (reorder.dragging !== null) return;
    if (keyboardReordering) {
      queuedMoves.push({ id: mod.id, direction, focused });
      return;
    }
    keyboardReordering = true;
    try {
      await moveOnce(mod, peers, direction, focused);
      // Later presses use the order the earlier ones saved.
      for (let queued = queuedMoves.shift(); queued && canReorder; queued = queuedMoves.shift()) {
        const { id } = queued;
        const group = displayGroups.find((g) => g.mods.some((m) => m.id === id));
        const current = group?.mods.find((m) => m.id === id);
        if (!group || !current) break;
        await moveOnce(current, group.mods, queued.direction, queued.focused);
      }
    } finally {
      queuedMoves = [];
      keyboardReordering = false;
    }
  }

  async function moveOnce(mod: ModView, peers: ModView[], direction: -1 | 1, focused: HTMLElement) {
    const next = nudge(peers.map((m) => m.id), mod.id, direction);
    if (!next) {
      reorderAnnouncement = `${mod.name} is already ${direction < 0 ? "first" : "last"}.`;
      return;
    }
    const saved = saveOrder(next);
    await tick();
    if (document.activeElement === document.body && focused.isConnected) focused.focus();
    await saved;
    await tick();
    if (document.activeElement === document.body && focused.isConnected) focused.focus();
    const index = next.indexOf(mod.id);
    const moved = new Set(next);
    const savedOrder = app.mods.filter((item) => moved.has(item.id));
    if (savedOrder[index]?.id === mod.id) {
      reorderAnnouncement = `${mod.name} moved to position ${index + 1} of ${peers.length}.`;
    }
  }

  function onRowKey(e: KeyboardEvent, mod: ModView, peers: ModView[]) {
    if (canReorder && e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown") && e.target instanceof HTMLElement) {
      e.preventDefault();
      void moveMod(mod, peers, e.key === "ArrowUp" ? -1 : 1, e.target);
      return;
    }
    if (!e.altKey && !e.ctrlKey && !e.metaKey && e.key === "Tab" && e.currentTarget instanceof HTMLElement) {
      const rows = Array.from(list?.querySelectorAll<HTMLElement>("[data-reorder-row]") ?? []);
      const next = rows[rows.indexOf(e.currentTarget) + (e.shiftKey ? -1 : 1)];
      if (next && e.target === e.currentTarget) {
        e.preventDefault();
        next.focus();
      }
      return;
    }
    if (e.target !== e.currentTarget) return;
    if (e.key === "F2" || e.key === "ArrowRight") {
      e.preventDefault();
      (e.currentTarget as HTMLElement).querySelector<HTMLElement>("input, button")?.focus();
    } else if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      app.setEnabled(mod, !mod.enabled);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const el = e.currentTarget as HTMLElement;
      const sibling = e.key === "ArrowDown" ? "nextElementSibling" : "previousElementSibling";
      let row = el[sibling];
      while (row && !row.hasAttribute("data-reorder-row")) row = row[sibling];
      if (row instanceof HTMLElement) row.focus();
    } else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
      const trigger = (e.currentTarget as HTMLElement).querySelector<HTMLButtonElement>("[data-mod-menu-trigger]");
      if (trigger) {
        e.preventDefault();
        openMenu(mod, trigger);
      }
    } else if (e.key === "Delete") {
      e.preventDefault();
      removing = [mod];
    }
  }

  function closeRemove() {
    if (removingMods) return;
    removing = null;
    removalResult = null;
    void restoreListFocus();
  }

  async function confirmRemove(mods: ModView[]) {
    removingMods = true;
    try {
      const result = await app.removeMods(mods);
      if (!result) return;
      if (result.failures.length) {
        removalResult = result;
        await tick();
        document.getElementById("remove-mod-done")?.focus();
      }
    } finally {
      removingMods = false;
    }
    if (!removalResult) closeRemove();
  }

  function openSetCategory(ids: number[]) {
    if (ids.length === 0) return;
    categorizing = ids;
    const pick = app.categories.find((category) => category.kind !== "uncategorized") ?? app.categories[0];
    categoryChoice = pick ? String(pick.id) : "";
  }

  function openCategoryManager() {
    categoryRenames = Object.fromEntries(app.categories.map((category) => [category.id, category.name]));
    newCategoryName = "";
    deletingCategory = null;
    managingCategories = true;
  }

  function closeCategoryManager() {
    if (deletingCategoryBusy) return;
    if (deletingCategory) void leaveCategoryDelete();
    else managingCategories = false;
  }

  /** Back to the list, with focus on a control that is still there. */
  async function leaveCategoryDelete() {
    deletingCategory = null;
    await tick();
    document.getElementById("new-category")?.focus();
  }

  async function deleteCategory(category: CategoryView) {
    deletingCategoryBusy = true;
    try {
      const moved = await app.guard("Couldn't delete category", () => api.deleteCategory(category.id));
      if (moved === undefined) return;
      if (categoryFilter === String(category.id)) categoryFilter = "all";
      await Promise.all([app.refreshCategories(), app.refreshMods()]);
      app.toast("ok", `Deleted ${category.name}`, moved ? `${moved} mod${moved === 1 ? "" : "s"} moved to Uncategorized.` : undefined);
    } finally {
      deletingCategoryBusy = false;
      void leaveCategoryDelete();
    }
  }

  async function applyCategory() {
    if (!categorizing || !categoryChoice) return;
    const ids = categorizing;
    const categoryId = Number(categoryChoice);
    categorizing = null;
    await app.setModsCategory(ids, categoryId);
    const next = new Set(selectedIds);
    for (const id of ids) next.delete(id);
    selectedIds = next;
    if (selectionAnchor !== undefined && ids.includes(selectionAnchor)) selectionAnchor = undefined;
    void restoreListFocus();
  }

  async function saveCategoryName(id: number) {
    const name = categoryRenames[id]?.trim();
    const current = app.categories.find((category) => category.id === id);
    if (!name || !current || name === current.name) return;
    await app.renameCategory(id, name);
  }

  async function addCategory() {
    const name = newCategoryName.trim();
    if (!name) return;
    const created = await app.createCategory(name);
    if (created) {
      newCategoryName = "";
      categoryRenames = { ...categoryRenames, [created.id]: created.name };
    }
  }

  function nexusUrl(m: ModView) {
    return m.nexus ? `https://www.nexusmods.com/${m.nexus.domain}/mods/${m.nexus.modId}` : null;
  }
</script>

<svelte:window
  onclick={(event) => {
    if (menuFor && event.target instanceof Element && !event.target.closest("[data-mod-menu], [data-mod-menu-trigger]")) closeMenu();
  }}
  onfocusin={(event) => {
    if (menuFor && event.target instanceof Element && !event.target.closest("[data-mod-menu], [data-mod-menu-trigger]")) closeMenu();
  }}
  onblur={() => closeMenu()}
/>

<section class="flex min-h-0 flex-1 flex-col">
  <div class="sr-only" role="status" aria-live="polite">{reorderAnnouncement}</div>
  <p id="mod-reorder-help" class="sr-only">Press Right to reach row controls. Press Alt plus Up or Down to change priority.</p>
  <header class="flex flex-wrap items-center gap-3 px-6 pt-5 pb-4">
    <div class="mr-auto">
      <div class="flex flex-wrap items-baseline gap-x-2.5">
        <h1 class="font-display text-[22px] leading-tight font-semibold">Mods</h1>
        {#if app.game}<span class="text-[13px] font-medium text-dim">{app.game.name}</span>{/if}
      </div>
      <p class="mt-0.5 text-[12.5px] text-mute">
        {#if shownCollection}
          {app.mods.filter((m) => m.enabled && collectionMods.has(m.id)).length} of {collectionMods.size} enabled in {shownCollection.name} ·
          <button type="button" class="text-ember hover:underline" onclick={() => (app.modsCollectionFilter = "all")}>Show all mods</button>
        {:else}
          {counts.enabled} of {counts.all} enabled · lower in the list wins when mods install the same file
        {/if}
      </p>
    </div>
    <label class="relative">
      <Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-mute" />
      <input id="mod-search" class="field w-60 pl-8" placeholder="Search mods" bind:value={query} aria-label="Search mods" aria-keyshortcuts="Control+F" title="Search mods (Ctrl+F)" />
    </label>
    {#if app.restorable}
      <button class="btn btn-outline" onclick={() => app.restoreDisabledMods()} title="Turn back on the mods that were on before Disable all">
        <Undo2 size={15} /> Restore {app.restorable} mod{app.restorable === 1 ? "" : "s"}
      </button>
    {:else if counts.enabled > 0}
      <button class="btn btn-ghost" onclick={() => (confirmDisableAll = true)} title="Turn every mod off, for testing the game without mods">
        <PowerOff size={15} /> Disable all
      </button>
    {/if}
    <button class="btn btn-ghost" disabled={app.checkingModUpdates} onclick={() => app.checkModUpdates()}>
      <RefreshCw size={15} class={app.checkingModUpdates ? "animate-spin" : ""} />
      {app.checkingModUpdates ? "Checking…" : "Check for updates"}
    </button>
    <button class="btn btn-primary" onclick={pickFiles}>
      <PackagePlus size={15} /> Install from file
    </button>
  </header>

  <div class="flex flex-wrap items-center gap-1 px-6 pb-3">
    <div class="flex flex-wrap items-center gap-1" role="group" aria-label="Filter mods">
    {#each [["all", "All"], ["enabled", "Enabled"], ["disabled", "Disabled"], ["conflicts", "Conflicts"], ["updates", "Updates"]] as [id, label] (id)}
      <button
        aria-pressed={filter === id}
        class="flex h-7 items-center gap-1.5 rounded-md px-2.5 text-[12.5px] font-medium transition-colors
          {filter === id ? 'bg-raised text-fg ring-1 ring-line' : 'text-mute hover:text-fg'}"
        onclick={() => (filter = id as Filter)}
      >
        {label}
        <span class="tabular text-[11px] {id === 'updates' && counts.updates ? 'text-ember' : filter === id ? 'text-dim' : 'text-mute'}">
          {id === "updates" ? `(${counts.updates})` : counts[id as Filter]}
        </span>
      </button>
    {/each}
    </div>
    <label class="ml-2 flex h-7 items-center gap-1.5 text-[12.5px] text-mute">
      <span class="sr-only">Category</span>
      <select class="field h-7 py-0 pr-7" aria-label="Category" bind:value={categoryFilter}>
        <option value="all">All categories</option>
        {#each app.categories as category (category.id)}
          <option value={String(category.id)}>{category.name}</option>
        {/each}
      </select>
    </label>
    {#if app.installedCollections.length}
      <label class="flex h-7 items-center gap-1.5 text-[12.5px] text-mute">
        <span class="sr-only">Collection</span>
        <select class="field h-7 py-0 pr-7" aria-label="Collection" bind:value={app.modsCollectionFilter}>
          <option value="all">All collections</option>
          {#each app.installedCollections as collection (collection.key)}
            <option value={collection.key}>{collection.name}</option>
          {/each}
        </select>
      </label>
    {/if}
    <button
      type="button"
      class="flex h-7 items-center rounded-md px-2.5 text-[12.5px] font-medium {groupBy ? 'bg-raised text-fg ring-1 ring-line' : 'text-mute hover:text-fg'}"
      aria-pressed={groupBy}
      onclick={() => (groupBy = !groupBy)}
    >
      Group by category
    </button>
    <button type="button" class="btn btn-ghost h-7" onclick={openCategoryManager}>
      <Tags size={14} /> Categories
    </button>
    {#if app.modUpdateHistory.length && !notice}
      <button type="button" class="btn btn-ghost h-7" aria-haspopup="dialog" onclick={() => (app.modUpdateHistoryOpen = true)}>
        <History size={14} /> Update history
      </button>
    {/if}
    {#if counts.updates > 0 || app.modUpdateRunning}
      <button class="btn btn-ghost ml-auto h-7 text-ember" disabled={app.modUpdateRunning} onclick={() => app.startModUpdates(null)}>
        <ArrowDownToLine size={14} /> {app.modUpdateRunning ? "Updating…" : "Update all"}
      </button>
    {/if}
  </div>

  {#if progress}
    <div class="mx-6 mb-3 flex shrink-0 items-center gap-2.5 rounded-[10px] border border-line bg-panel px-3 py-2 text-[12.5px]">
      <LoaderCircle size={16} class="shrink-0 text-ember {paused ? '' : 'animate-spin'}" />
      <div class="flex min-w-0 flex-1 items-center gap-2" role="status" aria-atomic="true">
        <span class="shrink-0 font-medium tabular">{updateProgress(progress, paused)}</span>
        <span class="truncate text-dim">{progress.name}{progress.stage === "limited" && progress.resumesAt ? ` · continues at ${formatClock(progress.resumesAt)}` : ""}</span>
      </div>
      {#if progress.stage === "waiting"}
        <button class="btn btn-ghost h-7 text-ember" onclick={() => (app.view = "browse")}>Return to Nexus</button>
      {:else if progress.stage === "limited"}
        <button class="btn btn-ghost h-7" onclick={() => app.guard("Couldn't stop the updates", () => api.stopModUpdates())}>Stop</button>
      {:else if progress.stage === "downloading"}
        <button class="btn btn-ghost h-7 text-ember" onclick={() => (app.view = "downloads")}>View downloads</button>
      {/if}
    </div>
  {:else if notice}
    {@const summary = updateSummary(notice.run)}
    {@const single = notice.run.items.length === 1 ? notice.run.items[0] : null}
    <section aria-label="Latest mod update" class="mx-6 mb-3 flex shrink-0 items-center gap-2.5 rounded-[10px] border border-line bg-panel px-3 py-2 text-[12.5px]">
      {#if summary.kind === "ok"}
        <CircleCheck size={16} class="shrink-0 text-ok" />
      {:else if summary.kind === "error"}
        <CircleAlert size={16} class="shrink-0 text-bad" />
      {:else}
        <CircleMinus size={16} class="shrink-0 text-mute" />
      {/if}
      <span class="shrink-0 font-semibold tabular">{summary.text}</span>
      <span class="min-w-0 flex-1 truncate text-dim">
        {#if single}
          {single.name}{single.status === "updated" ? ` · ${updateDetail(single)}` : ""}
        {:else}
          {notice.run.items.map((item) => item.name).join(", ")}
        {/if}
      </span>
      <button class="btn btn-ghost h-7 shrink-0 text-ember" aria-haspopup="dialog" onclick={() => (app.modUpdateHistoryOpen = true)}>
        <History size={14} /> View results
      </button>
      <button class="btn btn-ghost h-7 w-7 shrink-0 p-0" aria-label="Dismiss update results" onclick={() => (app.modUpdateNotice = null)}>
        <X size={14} />
      </button>
    </section>
  {/if}

  {#if app.mods.length === 0}
    <div class="m-6 mt-2 grid flex-1 place-items-center rounded-[14px] border border-dashed border-line">
      <div class="max-w-sm text-center">
        <div class="mx-auto mb-4 grid h-14 w-14 place-items-center rounded-2xl bg-ember-lo text-ember">
          <PackagePlus size={26} />
        </div>
        <h2 class="font-display text-[17px] font-semibold">No mods yet</h2>
        <p class="mt-1.5 text-dim">
          Drop {app.game?.family === "baldurs_gate3" ? "a .pak file or an archive" :
            app.game?.family === "sims4" ? "a .package or .ts4script file or an archive" :
            app.game?.family === "oblivion_remastered" ? "a plugin, Unreal container, or archive" :
            app.game?.family === "re_engine" ? "a .pak file, a .lua script, or an archive" :
            "a .zip, .7z or .rar archive"} anywhere on this window, or click <b class="text-fg">Mod Manager Download</b> on a Nexus Mods page.
        </p>
        <button class="btn btn-outline mt-5" onclick={pickFiles}>Choose archives…</button>
      </div>
    </div>
  {:else}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions (Handles shortcuts from focused list controls.) -->
    <div class="mx-6 mb-4 flex min-h-0 flex-1 flex-col overflow-hidden rounded-[12px] border border-line bg-surface"
      role="group" aria-label="Installed mods" aria-keyshortcuts="Control+A Escape" onkeydown={onListKey}>
      <div class="grid grid-cols-[24px_28px_44px_minmax(0,1fr)_175px_120px_80px_84px_36px] items-center gap-2 border-b border-line px-2 py-2 text-[11px] font-semibold tracking-wider text-mute uppercase">
        <input type="checkbox" class="mod-checkbox" aria-label="Select all visible mods"
          bind:this={selectAll} checked={allSelected} indeterminate={selected.length > 0 && !allSelected}
          disabled={visibleMods.length === 0} onclick={() => {
            if (allSelected) clearSelection();
            else selectVisible();
          }} />
        <span></span><span></span><span>Name</span><span>Version</span><span>Conflicts</span><span class="text-right">Size</span><span class="text-right">Installed</span><span></span>
      </div>
      <div role="status" aria-live="polite" aria-atomic="true" class="sr-only">{selected.length} selected</div>
      {#if selected.length}
        <div class="flex shrink-0 flex-wrap items-center gap-2 border-b border-line bg-panel px-3 py-2"
          role="group" aria-label="Selected mod actions">
          <span class="mr-auto text-[12.5px] font-semibold" aria-hidden="true">{selected.length} selected</span>
          <button class="btn btn-outline h-7" disabled={bulkBusy} onclick={() => setSelectedEnabled(true)}>Turn on</button>
          <button class="btn btn-outline h-7" disabled={bulkBusy} onclick={() => setSelectedEnabled(false)}>Turn off</button>
          <button class="btn btn-outline h-7" disabled={bulkBusy} onclick={() => openSetCategory(selected.map((mod) => mod.id))}>Set category…</button>
          <button class="btn bg-bad text-on-accent h-7" disabled={bulkBusy} onclick={() => (removing = selected)}>Remove…</button>
          <button class="btn btn-ghost h-7" onclick={clearSelection}>Clear</button>
        </div>
      {/if}
      <div class="min-h-0 flex-1 overflow-y-auto" bind:this={list}>
        {#each displayGroups as group (groupBy ? group.id : "all")}
          {#if groupBy}
            <button
              type="button"
              class="col-span-full flex items-center gap-2 border-b border-line bg-panel px-3 py-2 text-left text-[12.5px] font-semibold"
              aria-expanded={!collapsed.includes(group.id)}
              onclick={() => (collapsed = collapsed.includes(group.id) ? collapsed.filter((id) => id !== group.id) : [...collapsed, group.id])}
            >
              <span class="text-mute">{collapsed.includes(group.id) ? "▸" : "▾"}</span>
              {group.name}
              <span class="text-[11px] font-medium text-mute">{group.mods.length}</span>
            </button>
          {/if}
          {#if !groupBy || !collapsed.includes(group.id)}
            {@const rowSelector = `[data-mod-reorder-group="${group.id}"]`}
            {@const draggingInGroup = group.mods.some((mod) => mod.id === reorder.dragging)}
            {#each group.mods as mod, i (mod.id)}
              {@const isDragging = reorder.dragging === mod.id}
              {@const isSelected = selectedIds.has(mod.id)}
              {@const update = app.currentModUpdates.get(mod.id)}
              {@const result = recent.get(mod.id)}
              {#if !groupBy && filter === "updates" && update?.collection && (i === 0 || !app.currentModUpdates.get(group.mods[i - 1].id)?.collection)}
                <div class="border-b border-line bg-panel px-3 py-2 text-[12px] font-semibold text-dim">In collections</div>
              {/if}
              <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (Focus a mod to use its keyboard commands.) -->
              <div
                id="mod-{mod.id}"
                data-reorder-row
                data-mod-reorder-group={group.id}
                role="group"
                aria-labelledby="mod-name-{mod.id}"
                aria-describedby={canReorder ? "mod-reorder-help" : undefined}
                aria-keyshortcuts={canReorder ? "Alt+ArrowUp Alt+ArrowDown ArrowRight" : "ArrowRight"}
                title="Right arrow opens row controls"
                tabindex="0"
                oncontextmenu={(e) => {
                  const trigger = e.currentTarget.querySelector<HTMLButtonElement>("[data-mod-menu-trigger]");
                  if (trigger) {
                    e.preventDefault();
                    openMenu(mod, trigger, e);
                  }
                }}
                onclick={(event) => onRowClick(event, mod)}
                onkeydown={(e) => onRowKey(e, mod, group.mods)}
                class="focus-inset group relative grid grid-cols-[24px_28px_44px_minmax(0,1fr)_175px_120px_80px_84px_36px] items-center gap-2 border-b border-line-soft px-2 py-[7px] last:border-b-0 hover:bg-hover/60 focus-visible:bg-hover
                  {isSelected ? 'bg-hover' : ''} {isDragging ? 'opacity-40' : ''} {!mod.enabled ? 'text-mute' : ''} {assistant.highlightMod === mod.id ? 'ring-2 ring-ember ring-inset' : ''}"
              >
                {#if draggingInGroup && reorder.over === i}
                  <div class="pointer-events-none absolute -top-px right-2 left-2 h-0.5 rounded-full bg-ember"></div>
                {/if}
                {#if draggingInGroup && reorder.over === group.mods.length && i === group.mods.length - 1}
                  <div class="pointer-events-none absolute right-2 -bottom-px left-2 h-0.5 rounded-full bg-ember"></div>
                {/if}
                <input type="checkbox" class="mod-checkbox" checked={isSelected} aria-label="Select {mod.name}"
                  onclick={(event) => {
                    selectRow(event, mod);
                    // A Shift range can keep this checkbox selected after its native click toggled it.
                    event.currentTarget.checked = selectedIds.has(mod.id);
                  }} />
                {#if canReorder}
                  <span data-mod-grip class="grid h-7 w-6 cursor-grab place-items-center rounded text-mute hover:text-fg"
                    aria-hidden="true" title="Reorder (Alt+Up or Alt+Down)"
                    onpointerdown={(e) => list && !keyboardReordering && reorder.start(e, mod.id, group.mods.map((m) => m.id), list, rowSelector)}>
                    <GripVertical size={14} />
                  </span>
                {:else}
                  <span></span>
                {/if}
                <Toggle checked={mod.enabled} label="Enable {mod.name}" onchange={(v) => app.setEnabled(mod, v)} />
                <div class="min-w-0">
                  <div class="truncate font-medium {mod.enabled ? 'text-fg' : ''}">
                    <span id="mod-name-{mod.id}">{mod.name}</span>
                    {#if mod.target === "game_root"}
                      <span class="ml-1.5 rounded bg-info-lo px-1.5 py-px align-middle text-[10.5px] font-semibold text-info">ROOT</span>
                    {/if}
                  </div>
                  <div class="mt-0.5 flex min-w-0 items-center gap-1.5">
                    <span
                      class="inline-flex max-w-full truncate rounded bg-raised px-1.5 py-px text-[10.5px] font-semibold text-dim"
                      title={mod.categoryPending ? "Nexus category not loaded yet" : mod.categoryName}
                    >{mod.categoryName}</span>
                    {#if mod.author}<span class="truncate text-[11.5px] text-mute">{mod.author}</span>{/if}
                  </div>
                  {#each app.health.filter((i) => i.modIds?.includes(mod.id) ?? i.modId === mod.id).slice(0, 1) as issue (issue.id)}
                    <button
                      class="mt-0.5 flex max-w-full items-center gap-1 truncate text-[11.5px] {issue.severity === 'error' ? 'text-bad' : issue.severity === 'warning' ? 'text-warn' : 'text-info'} hover:underline"
                      onclick={(e) => { e.stopPropagation(); app.healthOpen = true; }}
                    >
                      <TriangleAlert size={11} class="shrink-0" /> {issue.title}
                    </button>
                  {/each}
                </div>
                <div class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 tabular text-[12.5px] text-dim">
                  <span class="truncate">
                    {mod.version ?? "—"}{#if update?.version} <span class={update.collection ? "text-mute" : "text-ember"}>→ {update.version}</span>{/if}
                  </span>
                  {#if update?.collection}
                    <button class="inline-flex h-5 shrink-0 items-center gap-1 rounded-md bg-raised px-1.5 text-[11px] font-semibold text-dim hover:text-fg hover:ring-1 hover:ring-line disabled:opacity-60"
                      title="Installed by {update.collection.name}; it was tested with {update.collection.testedVersion ?? 'the version selected for the collection'}"
                      aria-label="Newer version for {mod.name}" disabled={app.modUpdateRunning} onclick={() => app.startModUpdates(mod.id)}>
                      <ArrowDownToLine size={11} /> Newer version
                    </button>
                  {:else if update}
                    <button class="inline-flex h-5 shrink-0 items-center gap-1 rounded-md bg-ember-lo px-1.5 text-[11px] font-semibold text-ember hover:ring-1 hover:ring-ember/50 disabled:opacity-60"
                      aria-label="Update {mod.name}" disabled={app.modUpdateRunning} onclick={() => app.startModUpdates(mod.id)}>
                      <ArrowDownToLine size={11} /> Update
                    </button>
                  {:else if result?.status === "updated" && result.fileId === mod.nexus?.fileId}
                    <span class="inline-flex items-center gap-1 rounded-md bg-ok-lo px-1.5 py-0.5 text-[11px] font-semibold text-ok"
                      title={updateDetail(result)}>
                      <CircleCheck size={11} /> Updated
                    </span>
                  {/if}
                </div>
                <div class="flex items-center text-[12px] tabular">
                  {#if mod.overwrites || mod.overwrittenBy}
                    <button type="button" class="-mx-1.5 flex h-6 items-center gap-2.5 rounded-md px-1.5 hover:bg-raised"
                      aria-haspopup="dialog" title="Show which files and mods"
                      onclick={() => (conflictsFor = mod.id)}>
                      <span class="sr-only">Show conflicts for {mod.name}:</span>
                      {#if mod.overwrites}
                        <span class="flex items-center gap-1 text-ok" title="Overrides {mod.overwrites} file(s) from mods above">
                          <ArrowUpFromLine size={13} />{mod.overwrites}<span class="sr-only">&nbsp;files it overrides</span>
                        </span>
                      {/if}
                      {#if mod.overwrittenBy}
                        <span class="flex items-center gap-1 text-warn" title="{mod.overwrittenBy} file(s) overridden by mods below">
                          <ArrowDownToLine size={13} />{mod.overwrittenBy}<span class="sr-only">&nbsp;files overridden</span>
                        </span>
                      {/if}
                    </button>
                  {:else}<span class="text-mute">—</span>{/if}
                </div>
                <div class="text-right text-[12px] text-dim tabular">{formatBytes(mod.sizeBytes)}</div>
                <div class="text-right text-[12px] text-mute tabular">{timeAgo(mod.installedAt)}</div>
                <button class="grid h-7 w-7 place-items-center rounded-md text-mute opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 hover:bg-raised hover:text-fg"
                  data-mod-menu-trigger aria-label="Actions for {mod.name}" aria-haspopup="menu"
                  aria-expanded={menuFor?.mod.id === mod.id} aria-controls={menuFor?.mod.id === mod.id ? "mod-action-menu" : undefined}
                  onclick={(e) => menuFor?.mod.id === mod.id ? closeMenu() : openMenu(mod, e.currentTarget)}>
                  <MoreHorizontal size={15} />
                </button>
              </div>
            {/each}
          {/if}
        {/each}
        {#if shown.length === 0}
          <div class="p-10 text-center text-mute">
            {filter === "updates" && !app.currentModUpdates.size ? "No pending mod updates." : "Nothing matches."}
          </div>
        {/if}
      </div>
    </div>
  {/if}
</section>

{#if menuFor}
  {@const m = menuFor.mod}
  {#key m.id}
    <div id="mod-action-menu" data-mod-menu class="fixed z-40 w-52 rounded-[10px] border border-line bg-raised p-1 shadow-[var(--shadow-pop)]"
      style="left: {menuFor.x}px; top: {menuFor.y}px; animation: rise 110ms ease-out"
      role="menu" aria-label="Actions for {m.name}" use:menuKeyboard={{ trigger: menuFor.trigger, close: () => closeMenu() }}>
      <button role="menuitem" tabindex="-1" class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-hover" onclick={() => chooseMenuAction((mod) => api.openModFolder(mod.id))}>
        <FolderOpen size={14} class="text-mute" /> Open folder
      </button>
      <button role="menuitem" tabindex="-1" class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-hover" onclick={() => chooseMenuAction((mod) => (renaming = { mod, name: mod.name }))}>
        <Pencil size={14} class="text-mute" /> Rename
      </button>
      <button role="menuitem" tabindex="-1" class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-hover" onclick={() => chooseMenuAction((mod) => openSetCategory([mod.id]))}>
        <Tags size={14} class="text-mute" /> Set category
      </button>
      {#if nexusUrl(m)}
        <button role="menuitem" tabindex="-1" class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-hover" onclick={() => chooseMenuAction((mod) => api.openUrl(nexusUrl(mod)!))}>
          <ExternalLink size={14} class="text-mute" /> View on Nexus Mods
        </button>
      {/if}
      <div role="separator" class="my-1 h-px bg-line"></div>
      <button role="menuitem" tabindex="-1" class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-bad hover:bg-bad-lo" onclick={() => chooseMenuAction((mod) => (removing = [mod]))}>
        <Trash2 size={14} /> Remove
      </button>
    </div>
  {/key}
{/if}

<ConflictDetails modId={conflictsFor} onclose={() => (conflictsFor = null)}
  onmove={(mod, direction, button) => moveMod(mod, app.mods, direction, button)} />

<Modal open={renaming !== null} onclose={() => (renaming = null)} labelledby="rename-mod-title" width="420px">
  {#if renaming}
    <form class="p-5" onsubmit={(e) => { e.preventDefault(); if (renaming && renaming.name.trim()) app.renameMod(renaming.mod, renaming.name.trim()); renaming = null; }}>
      <h2 id="rename-mod-title" class="font-display text-[16px] font-semibold">Rename mod</h2>
      <!-- svelte-ignore a11y_autofocus -->
      <input class="field mt-4 w-full" bind:value={renaming.name} autofocus aria-label="Mod name" />
      <div class="mt-5 flex justify-end gap-2">
        <button type="button" class="btn btn-ghost" onclick={() => (renaming = null)}>Cancel</button>
        <button class="btn btn-primary">Save</button>
      </div>
    </form>
  {/if}
</Modal>

<Modal open={categorizing !== null} onclose={() => (categorizing = null)} labelledby="set-category-title" width="420px">
  {#if categorizing}
    <form class="p-5" onsubmit={(e) => { e.preventDefault(); applyCategory(); }}>
      <h2 id="set-category-title" class="font-display text-[16px] font-semibold">Set category</h2>
      <p class="mt-1 text-[13px] text-dim">{categorizing.length === 1 ? "Move this mod to a category." : `Move ${categorizing.length} mods to a category.`}</p>
      <label class="mt-4 block text-[12.5px] font-medium" for="set-category-choice">Category</label>
      <select id="set-category-choice" class="field mt-1.5 w-full" bind:value={categoryChoice}>
        {#each app.categories as category (category.id)}
          <option value={String(category.id)}>{category.name}</option>
        {/each}
      </select>
      <div class="mt-5 flex justify-end gap-2">
        <button type="button" class="btn btn-ghost" onclick={() => (categorizing = null)}>Cancel</button>
        <button class="btn btn-primary" disabled={!categoryChoice}>Save</button>
      </div>
    </form>
  {/if}
</Modal>

<Modal open={managingCategories} onclose={closeCategoryManager} labelledby="manage-categories-title" width="460px">
  {#if deletingCategory}
    {@const category = deletingCategory}
    {@const count = app.mods.filter((mod) => mod.categoryId === category.id).length}
    <div class="p-5">
      <h2 id="manage-categories-title" class="font-display text-[16px] font-semibold">Delete {category.name}?</h2>
      <p class="mt-2 text-dim">
        {count ? `${count === 1 ? "The 1 mod" : `The ${count} mods`} in it ${count === 1 ? "moves" : "move"} to Uncategorized.` : "No mods are in it."}
        Nothing is uninstalled.
      </p>
      <div class="mt-5 flex justify-end gap-2">
        <!-- svelte-ignore a11y_autofocus (Start on the safe action in the confirmation.) -->
        <button type="button" class="btn btn-ghost" autofocus disabled={deletingCategoryBusy} onclick={closeCategoryManager}>Cancel</button>
        <button type="button" class="btn bg-bad text-on-accent" disabled={deletingCategoryBusy} onclick={() => deleteCategory(category)}>
          {deletingCategoryBusy ? "Deleting…" : "Delete category"}
        </button>
      </div>
    </div>
  {:else}
  <div class="p-5">
    <h2 id="manage-categories-title" class="font-display text-[16px] font-semibold">Categories</h2>
    <p class="mt-1 text-[13px] text-dim">Rename a Nexus category or add your own. Renaming keeps your name when the Nexus list refreshes. Categories you add can be deleted.</p>
    <ul class="mt-4 max-h-72 space-y-2 overflow-y-auto">
      {#each app.categories as category (category.id)}
        <li class="flex items-center gap-2">
          <input class="field min-w-0 flex-1" aria-label="Name for {category.name}" bind:value={categoryRenames[category.id]} />
          <button type="button" class="btn btn-ghost h-8" onclick={() => saveCategoryName(category.id)}>Rename</button>
          {#if category.kind === "user"}
            <button type="button" class="btn btn-ghost h-8 px-2 text-bad hover:bg-bad-lo hover:text-bad" aria-label="Delete {category.name}" title="Delete category" onclick={() => (deletingCategory = category)}>
              <Trash2 size={15} />
            </button>
          {/if}
        </li>
      {/each}
    </ul>
    <form class="mt-4 flex gap-2" onsubmit={(e) => { e.preventDefault(); addCategory(); }}>
      <input id="new-category" class="field min-w-0 flex-1" placeholder="New category" aria-label="New category" bind:value={newCategoryName} />
      <button class="btn btn-primary">Add</button>
    </form>
    <div class="mt-5 flex justify-end">
      <button type="button" class="btn btn-ghost" onclick={() => (managingCategories = false)}>Close</button>
    </div>
  </div>
  {/if}
</Modal>

<Modal open={confirmDisableAll} onclose={() => (confirmDisableAll = false)} labelledby="disable-all-title" width="460px">
  {#if confirmDisableAll}
    <div class="p-5">
      <h2 id="disable-all-title" class="font-display text-[16px] font-semibold">Turn off all {counts.enabled} mods?</h2>
      <p class="mt-2 text-dim">
        Your game will start without mods, which is a quick way to check whether a problem comes from a mod.
        Firefellow remembers which mods were on, so <b class="text-fg">Restore</b> turns exactly those back on. Nothing is uninstalled.
      </p>
      <div class="mt-5 flex justify-end gap-2">
        <button class="btn btn-ghost" onclick={() => (confirmDisableAll = false)}>Cancel</button>
        <button class="btn btn-primary" onclick={() => { confirmDisableAll = false; app.disableAllMods(); }}>
          <PowerOff size={15} /> Turn all off
        </button>
      </div>
    </div>
  {/if}
</Modal>

<Modal open={removing !== null} onclose={closeRemove} labelledby="remove-mod-title" width="460px">
  {#if removing}
    <div class="min-h-0 overflow-y-auto p-5">
      {#if removalResult}
        <h2 id="remove-mod-title" class="font-display text-[16px] font-semibold">Removed {removalResult.removed.length} of {removing.length} mods</h2>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (Long lists can be scrolled from the keyboard.) -->
        <ul class="my-3 max-h-48 space-y-2 overflow-y-auto rounded-md border border-line p-3 text-dim" tabindex="0" aria-label="Mods that couldn't be removed">
          {#each removalResult.failures as failure (failure.modId)}
            <li class="break-words"><strong class="text-fg">{removalNames.get(failure.modId) ?? failure.modId}</strong><br />{failure.reason}</li>
            {/each}
        </ul>
        <div class="flex justify-end"><button id="remove-mod-done" class="btn btn-outline" onclick={closeRemove}>Done</button></div>
      {:else}
        <h2 id="remove-mod-title" class="font-display text-[16px] font-semibold">Remove {removing.length === 1 ? removing[0].name : `${removing.length} mods`}?</h2>
        <p class="mt-2 text-dim">Firefellow removes the files it deployed to the game and deletes the installed mod files from Firefellow. Any downloaded archives stay in Downloads so you can reinstall.</p>
        {#if removing.length > 1}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex (Long lists can be scrolled from the keyboard.) -->
          <ul class="mt-3 max-h-40 space-y-1 overflow-y-auto rounded-md border border-line p-3" tabindex="0" aria-label="Mods to remove">
            {#each removing as mod (mod.id)}
              <li class="break-words">{mod.name}</li>
            {/each}
          </ul>
        {/if}
        <div class="mt-5 flex justify-end gap-2">
          <!-- svelte-ignore a11y_autofocus (Start on the safe action in the confirmation dialog.) -->
          <button class="btn btn-ghost" autofocus disabled={removingMods} onclick={closeRemove}>Cancel</button>
          <button class="btn bg-bad text-on-accent" disabled={removingMods} onclick={() => confirmRemove(removing!)}>{removingMods ? "Removing…" : "Remove"}</button>
        </div>
      {/if}
    </div>
  {/if}
</Modal>

<style>
  .mod-checkbox {
    width: 1rem;
    height: 1rem;
    justify-self: center;
    accent-color: var(--color-ember);
    cursor: pointer;
  }
</style>

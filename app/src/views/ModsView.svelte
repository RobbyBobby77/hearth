<script lang="ts">
  import {
    ArrowDownToLine,
    ArrowUpFromLine,
    ExternalLink,
    FolderOpen,
    GripVertical,
    MoreHorizontal,
    PackagePlus,
    Pencil,
    PowerOff,
    Undo2,
    RefreshCw,
    Search,
    Trash2,
    TriangleAlert,
  } from "@lucide/svelte";
  import { tick } from "svelte";
  import { api, isTauri, type ModView, type RemoveModsResult } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import Toggle from "../lib/components/Toggle.svelte";
  import { menuKeyboard } from "../lib/components/menuKeyboard";
  import { nudge, Reorder } from "../lib/reorder.svelte";
  import { assistant } from "../lib/assistant.svelte";
  import { app, formatBytes, timeAgo } from "../lib/state.svelte";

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

  const counts = $derived({
    all: app.mods.length,
    enabled: app.mods.filter((m) => m.enabled).length,
    disabled: app.mods.filter((m) => !m.enabled).length,
    conflicts: app.mods.filter((m) => m.overwrites || m.overwrittenBy).length,
    updates: app.bulkModUpdateCount,
  });

  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    const matching = app.mods.filter((m) => {
      if (filter === "enabled" && !m.enabled) return false;
      if (filter === "disabled" && m.enabled) return false;
      if (filter === "conflicts" && !(m.overwrites || m.overwrittenBy)) return false;
      if (filter === "updates" && !app.currentModUpdates.has(m.id)) return false;
      return !q || m.name.toLowerCase().includes(q) || m.author?.toLowerCase().includes(q);
    });
    if (filter !== "updates") return matching;
    return [
      ...matching.filter((m) => !app.currentModUpdates.get(m.id)?.collection),
      ...matching.filter((m) => app.currentModUpdates.get(m.id)?.collection),
    ];
  });

  const selected = $derived(shown.filter((mod) => selectedIds.has(mod.id)));
  const allSelected = $derived(shown.length > 0 && selected.length === shown.length);
  const removalNames = $derived(new Map(removing?.map((mod) => [mod.id, mod.name])));

  $effect(() => {
    // Filtered-out and uninstalled mods no longer take part in bulk actions.
    if (selected.length !== selectedIds.size) selectedIds = new Set(selected.map((mod) => mod.id));
    if (selectionAnchor !== undefined && !shown.some((mod) => mod.id === selectionAnchor)) selectionAnchor = undefined;
  });

  function selectRow(event: MouseEvent, mod: ModView) {
    const anchor = shown.findIndex((item) => item.id === selectionAnchor);
    if (event.shiftKey && anchor !== -1) {
      const end = shown.findIndex((item) => item.id === mod.id);
      const range = shown.slice(Math.min(anchor, end), Math.max(anchor, end) + 1);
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
    selectedIds = new Set(shown.map((mod) => mod.id));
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

  // Reordering only makes sense on the full, unfiltered list: priority is global.
  const canReorder = $derived(filter === "all" && !query.trim());
  const reorder = new Reorder<number>((ids) => app.reorder(ids));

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
    const y = Math.max(0, Math.min(point?.clientY ?? rect.bottom, window.innerHeight - 190));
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

  async function moveMod(mod: ModView, direction: -1 | 1, focused: HTMLElement) {
    if (keyboardReordering || reorder.dragging !== null) return;
    const next = nudge(app.mods.map((m) => m.id), mod.id, direction);
    if (!next) {
      reorderAnnouncement = `${mod.name} is already ${direction < 0 ? "first" : "last"}.`;
      return;
    }
    keyboardReordering = true;
    try {
      const saved = app.reorder(next);
      await tick();
      if (document.activeElement === document.body && focused.isConnected) focused.focus();
      await saved;
      await tick();
      if (document.activeElement === document.body && focused.isConnected) focused.focus();
      const index = app.mods.findIndex((item) => item.id === mod.id);
      if (index === next.indexOf(mod.id)) {
        reorderAnnouncement = `${mod.name} moved to position ${index + 1} of ${app.mods.length}.`;
      }
    } finally {
      keyboardReordering = false;
    }
  }

  function onRowKey(e: KeyboardEvent, mod: ModView) {
    if (canReorder && e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown") && e.target instanceof HTMLElement) {
      e.preventDefault();
      void moveMod(mod, e.key === "ArrowUp" ? -1 : 1, e.target);
      return;
    }
    if (e.target !== e.currentTarget) return;
    if (e.key === " " || e.key === "Enter") {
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
  <p id="mod-reorder-help" class="sr-only">Press Alt plus Up or Down to change priority.</p>
  <header class="flex flex-wrap items-center gap-3 px-6 pt-5 pb-4">
    <div class="mr-auto">
      <h1 class="font-display text-[22px] leading-tight font-semibold">Mods</h1>
      <p class="mt-0.5 text-[12.5px] text-mute">
        {counts.enabled} of {counts.all} enabled · lower in the list wins conflicts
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
    {#if counts.updates > 0 || app.modUpdateRunning}
      <button class="btn btn-ghost ml-auto h-7 text-ember" disabled={app.modUpdateRunning} onclick={() => app.startModUpdates(null)}>
        <ArrowDownToLine size={14} /> {app.modUpdateRunning ? "Updating…" : "Update all"}
      </button>
    {/if}
  </div>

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
          disabled={shown.length === 0} onclick={() => {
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
          <button class="btn bg-bad text-on-accent h-7" disabled={bulkBusy} onclick={() => (removing = selected)}>Remove…</button>
          <button class="btn btn-ghost h-7" onclick={clearSelection}>Clear</button>
        </div>
      {/if}
      <div class="min-h-0 flex-1 overflow-y-auto" bind:this={list}>
        {#each shown as mod, i (mod.id)}
          {@const isDragging = reorder.dragging === mod.id}
          {@const update = app.currentModUpdates.get(mod.id)}
          {@const isSelected = selectedIds.has(mod.id)}
          {#if filter === "updates" && update?.collection && (i === 0 || !app.currentModUpdates.get(shown[i - 1].id)?.collection)}
            <div class="border-b border-line bg-panel px-3 py-2 text-[12px] font-semibold text-dim">In collections</div>
          {/if}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (Focus a mod to use its keyboard commands.) -->
          <div
            id="mod-{mod.id}"
            data-reorder-row
            role="group"
            aria-labelledby="mod-name-{mod.id}"
            aria-describedby={canReorder ? "mod-reorder-help" : undefined}
            aria-keyshortcuts={canReorder ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
            tabindex="0"
            oncontextmenu={(e) => {
              const trigger = e.currentTarget.querySelector<HTMLButtonElement>("[data-mod-menu-trigger]");
              if (trigger) {
                e.preventDefault();
                openMenu(mod, trigger, e);
              }
            }}
            onclick={(event) => onRowClick(event, mod)}
            onkeydown={(e) => onRowKey(e, mod)}
            class="focus-inset group relative grid grid-cols-[24px_28px_44px_minmax(0,1fr)_175px_120px_80px_84px_36px] items-center gap-2 border-b border-line-soft px-2 py-[7px] last:border-b-0 hover:bg-hover/60 focus-visible:bg-hover
              {isSelected ? 'bg-hover' : ''} {isDragging ? 'opacity-40' : ''} {!mod.enabled ? 'text-mute' : ''} {assistant.highlightMod === mod.id ? 'ring-2 ring-ember ring-inset' : ''}"
          >
            {#if reorder.over === i && reorder.dragging !== null}
              <div class="pointer-events-none absolute -top-px right-2 left-2 h-0.5 rounded-full bg-ember"></div>
            {/if}
            {#if reorder.over === shown.length && i === shown.length - 1 && reorder.dragging !== null}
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
                onpointerdown={(e) => list && !keyboardReordering && reorder.start(e, mod.id, app.mods.map((m) => m.id), list)}>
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
              {#if mod.author}<div class="truncate text-[11.5px] text-mute">{mod.author}</div>{/if}
              {#each app.health.filter((i) => i.modId === mod.id).slice(0, 1) as issue (issue.id)}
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
              {/if}
            </div>
            <div class="flex items-center gap-2.5 text-[12px] tabular">
              {#if mod.overwrites}
                <span class="flex items-center gap-1 text-ok" title="Overrides {mod.overwrites} file(s) from mods above">
                  <ArrowUpFromLine size={13} />{mod.overwrites}
                </span>
              {/if}
              {#if mod.overwrittenBy}
                <span class="flex items-center gap-1 text-warn" title="{mod.overwrittenBy} file(s) overridden by mods below">
                  <ArrowDownToLine size={13} />{mod.overwrittenBy}
                </span>
              {/if}
              {#if !mod.overwrites && !mod.overwrittenBy}<span class="text-mute">—</span>{/if}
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
        {#if shown.length === 0}
          <div class="p-10 text-center text-mute">Nothing matches.</div>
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

<Modal open={confirmDisableAll} onclose={() => (confirmDisableAll = false)} labelledby="disable-all-title" width="460px">
  {#if confirmDisableAll}
    <div class="p-5">
      <h2 id="disable-all-title" class="font-display text-[16px] font-semibold">Turn off all {counts.enabled} mods?</h2>
      <p class="mt-2 text-dim">
        Your game will start without mods, which is a quick way to check whether a problem comes from a mod.
        Hearth remembers which mods were on, so <b class="text-fg">Restore</b> turns exactly those back on. Nothing is uninstalled.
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
        <p class="mt-2 text-dim">Hearth removes the files it deployed to the game and deletes the installed mod files from Hearth. Any downloaded archives stay in Downloads so you can reinstall.</p>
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

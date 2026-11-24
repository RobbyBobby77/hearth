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
    RefreshCw,
    Search,
    Trash2,
    TriangleAlert,
  } from "@lucide/svelte";
  import { api, isTauri, type ModView } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import Toggle from "../lib/components/Toggle.svelte";
  import { nudge, Reorder } from "../lib/reorder.svelte";
  import { app, formatBytes, timeAgo } from "../lib/state.svelte";

  type Filter = "all" | "enabled" | "disabled" | "conflicts" | "updates";
  let filter = $state<Filter>("all");
  let query = $state("");
  let menuFor = $state<{ mod: ModView; x: number; y: number } | null>(null);
  let renaming = $state<{ mod: ModView; name: string } | null>(null);
  let removing = $state<ModView | null>(null);
  let list = $state<HTMLElement>();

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
      ] }],
    });
    if (picked) await app.installFiles(Array.isArray(picked) ? picked : [picked]);
  }

  function openMenu(e: MouseEvent, mod: ModView) {
    e.preventDefault();
    e.stopPropagation();
    const x = Math.min(e.clientX, window.innerWidth - 220);
    const y = Math.min(e.clientY, window.innerHeight - 190);
    menuFor = { mod, x, y };
  }

  function onRowKey(e: KeyboardEvent, mod: ModView) {
    if (e.target !== e.currentTarget) return;
    if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      app.setEnabled(mod, !mod.enabled);
    } else if (canReorder && e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
      e.preventDefault();
      const next = nudge(app.mods.map((m) => m.id), mod.id, e.key === "ArrowUp" ? -1 : 1);
      if (next) app.reorder(next).then(() => document.getElementById(`mod-${mod.id}`)?.focus());
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const el = e.currentTarget as HTMLElement;
      const sibling = e.key === "ArrowDown" ? "nextElementSibling" : "previousElementSibling";
      let row = el[sibling];
      while (row && !row.hasAttribute("data-reorder-row")) row = row[sibling];
      if (row instanceof HTMLElement) row.focus();
    } else if (e.key === "Delete") {
      removing = mod;
    }
  }

  function nexusUrl(m: ModView) {
    return m.nexus ? `https://www.nexusmods.com/${m.nexus.domain}/mods/${m.nexus.modId}` : null;
  }
</script>

<svelte:window onclick={() => (menuFor = null)} onblur={() => (menuFor = null)} />

<section class="flex min-h-0 flex-1 flex-col">
  <header class="flex flex-wrap items-center gap-3 px-6 pt-5 pb-4">
    <div class="mr-auto">
      <h1 class="font-display text-[22px] leading-tight font-semibold">Mods</h1>
      <p class="mt-0.5 text-[12.5px] text-mute">
        {counts.enabled} of {counts.all} enabled · lower in the list wins conflicts
      </p>
    </div>
    <label class="relative">
      <Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-mute" />
      <input class="field w-60 pl-8" placeholder="Search mods" bind:value={query} aria-label="Search mods" />
    </label>
    <button class="btn btn-ghost" disabled={app.checkingModUpdates} onclick={() => app.checkModUpdates()}>
      <RefreshCw size={15} class={app.checkingModUpdates ? "animate-spin" : ""} />
      {app.checkingModUpdates ? "Checking…" : "Check for updates"}
    </button>
    <button class="btn btn-primary" onclick={pickFiles}>
      <PackagePlus size={15} /> Install from file
    </button>
  </header>

  <div class="flex flex-wrap items-center gap-1 px-6 pb-3">
    <div class="flex flex-wrap items-center gap-1" role="tablist" aria-label="Filter mods">
    {#each [["all", "All"], ["enabled", "Enabled"], ["disabled", "Disabled"], ["conflicts", "Conflicts"], ["updates", "Updates"]] as [id, label] (id)}
      <button
        role="tab"
        aria-selected={filter === id}
        class="flex h-7 items-center gap-1.5 rounded-md px-2.5 text-[12.5px] font-medium transition-colors
          {filter === id ? 'bg-raised text-fg ring-1 ring-line' : 'text-mute hover:text-fg'}"
        onclick={() => (filter = id as Filter)}
      >
        {label}
        <span class="tabular text-[11px] {id === 'updates' && counts.updates ? 'text-ember' : filter === id ? 'text-dim' : 'text-mute/80'}">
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
            "a .zip, .7z or .rar archive"} anywhere on this window, or click <b class="text-fg">Mod Manager Download</b> on a Nexus Mods page.
        </p>
        <button class="btn btn-outline mt-5" onclick={pickFiles}>Choose archives…</button>
      </div>
    </div>
  {:else}
    <div class="mx-6 mb-4 flex min-h-0 flex-1 flex-col overflow-hidden rounded-[12px] border border-line bg-surface">
      <div class="grid grid-cols-[28px_44px_minmax(0,1fr)_175px_120px_80px_84px_36px] items-center gap-2 border-b border-line px-2 py-2 text-[11px] font-semibold tracking-wider text-mute uppercase">
        <span></span><span></span><span>Name</span><span>Version</span><span>Conflicts</span><span class="text-right">Size</span><span class="text-right">Installed</span><span></span>
      </div>
      <div class="min-h-0 flex-1 overflow-y-auto" bind:this={list} role="listbox" aria-label="Installed mods">
        {#each shown as mod, i (mod.id)}
          {@const isDragging = reorder.dragging === mod.id}
          {@const update = app.currentModUpdates.get(mod.id)}
          {#if filter === "updates" && update?.collection && (i === 0 || !app.currentModUpdates.get(shown[i - 1].id)?.collection)}
            <div class="border-b border-line bg-panel px-3 py-2 text-[12px] font-semibold text-dim">In collections</div>
          {/if}
          <div
            id="mod-{mod.id}"
            data-reorder-row
            role="option"
            aria-selected={mod.enabled}
            tabindex="0"
            oncontextmenu={(e) => openMenu(e, mod)}
            onkeydown={(e) => onRowKey(e, mod)}
            class="group relative grid grid-cols-[28px_44px_minmax(0,1fr)_175px_120px_80px_84px_36px] items-center gap-2 border-b border-line-soft px-2 py-[7px] outline-none last:border-b-0 hover:bg-hover/60 focus-visible:bg-hover
              {isDragging ? 'opacity-40' : ''} {!mod.enabled ? 'text-mute' : ''}"
          >
            {#if reorder.over === i && reorder.dragging !== null}
              <div class="pointer-events-none absolute -top-px right-2 left-2 h-0.5 rounded-full bg-ember"></div>
            {/if}
            {#if reorder.over === shown.length && i === shown.length - 1 && reorder.dragging !== null}
              <div class="pointer-events-none absolute right-2 -bottom-px left-2 h-0.5 rounded-full bg-ember"></div>
            {/if}
            <button
              class="grid h-7 w-6 place-items-center rounded text-mute/60 hover:text-fg disabled:invisible
                {canReorder ? 'cursor-grab' : ''}"
              aria-label="Drag to reorder {mod.name}"
              tabindex="-1"
              disabled={!canReorder}
              onpointerdown={(e) => list && reorder.start(e, mod.id, app.mods.map((m) => m.id), list)}
            >
              <GripVertical size={14} />
            </button>
            <Toggle checked={mod.enabled} label="Enable {mod.name}" onchange={(v) => app.setEnabled(mod, v)} />
            <div class="min-w-0">
              <div class="truncate font-medium {mod.enabled ? 'text-fg' : ''}">
                {mod.name}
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
              {#if !mod.overwrites && !mod.overwrittenBy}<span class="text-mute/60">—</span>{/if}
            </div>
            <div class="text-right text-[12px] text-dim tabular">{formatBytes(mod.sizeBytes)}</div>
            <div class="text-right text-[12px] text-mute tabular">{timeAgo(mod.installedAt)}</div>
            <button class="grid h-7 w-7 place-items-center rounded-md text-mute opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100 hover:bg-raised hover:text-fg" aria-label="Actions for {mod.name}" onclick={(e) => openMenu(e, mod)}>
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
  <div class="fixed z-40 w-52 rounded-[10px] border border-line bg-raised p-1 shadow-[var(--shadow-pop)]" style="left: {menuFor.x}px; top: {menuFor.y}px; animation: rise 110ms ease-out" role="menu">
    <button role="menuitem" class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-hover" onclick={() => api.openModFolder(m.id)}>
      <FolderOpen size={14} class="text-mute" /> Open folder
    </button>
    <button role="menuitem" class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-hover" onclick={() => (renaming = { mod: m, name: m.name })}>
      <Pencil size={14} class="text-mute" /> Rename
    </button>
    {#if nexusUrl(m)}
      <button role="menuitem" class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left hover:bg-hover" onclick={() => api.openUrl(nexusUrl(m)!)}>
        <ExternalLink size={14} class="text-mute" /> View on Nexus Mods
      </button>
    {/if}
    <div class="my-1 h-px bg-line"></div>
    <button role="menuitem" class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-bad hover:bg-bad-lo" onclick={() => (removing = m)}>
      <Trash2 size={14} /> Remove
    </button>
  </div>
{/if}

<Modal open={renaming !== null} onclose={() => (renaming = null)} label="Rename mod" width="420px">
  {#if renaming}
    <form class="p-5" onsubmit={(e) => { e.preventDefault(); if (renaming && renaming.name.trim()) app.renameMod(renaming.mod, renaming.name.trim()); renaming = null; }}>
      <h2 class="font-display text-[16px] font-semibold">Rename mod</h2>
      <!-- svelte-ignore a11y_autofocus -->
      <input class="field mt-4 w-full" bind:value={renaming.name} autofocus aria-label="Mod name" />
      <div class="mt-5 flex justify-end gap-2">
        <button type="button" class="btn btn-ghost" onclick={() => (renaming = null)}>Cancel</button>
        <button class="btn btn-primary">Save</button>
      </div>
    </form>
  {/if}
</Modal>

<Modal open={removing !== null} onclose={() => (removing = null)} label="Remove mod" width="440px">
  {#if removing}
    <div class="p-5">
      <h2 class="font-display text-[16px] font-semibold">Remove {removing.name}?</h2>
      <p class="mt-2 text-dim">Its files are removed from the game and deleted from Hearth's mod folder. The downloaded archive is kept, so you can reinstall it.</p>
      <div class="mt-5 flex justify-end gap-2">
        <button class="btn btn-ghost" onclick={() => (removing = null)}>Cancel</button>
        <button class="btn bg-bad text-white hover:brightness-110" onclick={() => { const m = removing!; removing = null; app.removeMod(m); }}>Remove</button>
      </div>
    </div>
  {/if}
</Modal>

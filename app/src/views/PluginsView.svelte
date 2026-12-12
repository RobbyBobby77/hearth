<script lang="ts">
  import { CircleAlert, GripVertical, Lock, Search, Sparkles } from "@lucide/svelte";
  import type { PluginView } from "../lib/api";
  import Toggle from "../lib/components/Toggle.svelte";
  import { nudge, Reorder } from "../lib/reorder.svelte";
  import { app } from "../lib/state.svelte";

  let query = $state("");
  let sorting = $state(false);
  let list = $state<HTMLElement>();

  const cp = $derived(app.game?.family === "red_engine");
  const kcd = $derived(app.game?.family === "kingdom_come");
  const er = $derived(app.game?.family === "elden_ring");
  const hl = $derived(app.game?.family === "hogwarts_legacy");
  const ordered = $derived(cp || kcd || er || hl);
  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return app.plugins;
    return app.plugins.filter((p) => p.name.toLowerCase().includes(q) || (ordered && (p.group ?? "").toLowerCase().includes(q)));
  });
  const canReorder = $derived(!query.trim());
  const active = $derived(app.plugins.filter((p) => p.active));
  const bg3 = $derived(app.game?.family === "baldurs_gate3");
  const starfield = $derived(app.game?.id === "starfield");
  const fullCount = $derived(active.filter((p) => !p.isLight && !p.isMedium).length);
  const lightCount = $derived(active.filter((p) => p.isLight).length);
  const mediumCount = $derived(active.filter((p) => p.isMedium).length);
  const problems = $derived(app.plugins.filter((p) => p.active && p.missingMasters.length).length);

  const reorder = new Reorder<string>((names) => app.setPluginOrder(names));
  const key = (p: PluginView) => p.key ?? p.name;
  const movable = (p: PluginView) => !p.locked && (!bg3 || p.active);

  async function sort() {
    sorting = true;
    await app.sortPlugins();
    sorting = false;
  }

  function overrideLine(p: PluginView): string {
    const rows = p.overrides ?? [];
    const what = er || hl ? "file" : kcd ? "pak" : "archive";
    if (rows.length === 0) return p.unreadable ? `Couldn't read this ${what}` : "";
    const parts = rows.map((row) => `${row.count} ${row.count === 1 ? "file" : "files"} from ${row.name}`);
    return `overrides ${parts.join(" and ")}`;
  }

  /** The row commands `onKey` handles, for assistive technology. */
  function shortcuts(p: PluginView): string | undefined {
    const keys: string[] = [];
    if (!ordered && !p.locked) keys.push("Space", "Enter");
    if (canReorder && movable(p)) keys.push("Alt+ArrowUp", "Alt+ArrowDown");
    return keys.join(" ") || undefined;
  }

  function onKey(e: KeyboardEvent, p: PluginView) {
    if (!ordered && (e.key === " " || e.key === "Enter") && !p.locked) {
      e.preventDefault();
      app.setPluginActive(key(p), !p.active);
    } else if (canReorder && movable(p) && e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
      e.preventDefault();
      const next = nudge(app.plugins.map(key), key(p), e.key === "ArrowUp" ? -1 : 1);
      if (next) app.setPluginOrder(next);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const el = e.currentTarget as HTMLElement;
      ((e.key === "ArrowDown" ? el.nextElementSibling : el.previousElementSibling) as HTMLElement | null)?.focus();
    }
  }
</script>

<section class="flex min-h-0 flex-1 flex-col">
  <header class="flex flex-wrap items-center gap-3 px-6 pt-5 pb-4">
    <div class="mr-auto">
      <h1 class="font-display text-[22px] leading-tight font-semibold">Load order</h1>
      <p class="mt-0.5 text-[12.5px] text-mute tabular">
        {#if cp}
          {app.plugins.length} archives · the first one to load wins
        {:else if kcd || hl}
          {app.plugins.length} mods · the last one to load wins
        {:else if er}
          {app.plugins.length} mods · the first one to load wins
        {:else if bg3}
          {active.filter((p) => !p.locked).length} active mods
        {:else}
          {fullCount}/{255 - Number(lightCount > 0) - Number(mediumCount > 0)} full
          {#if starfield || lightCount} · {lightCount}/4096 light{/if}
          {#if starfield} · {mediumCount}/256 medium{/if}
        {/if}
        {#if problems && !ordered}<span class="ml-2 text-bad">· {problems} with {bg3 ? "missing requirements" : "missing masters"}</span>{/if}
      </p>
    </div>
    <label class="relative">
      <Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-mute" />
      <input class="field w-56 pl-8" placeholder={kcd || er || hl ? "Search mods" : cp ? "Search archives" : bg3 ? "Search mods" : "Search plugins"} bind:value={query} aria-label={kcd || er || hl ? "Search mods" : cp ? "Search archives" : bg3 ? "Search mods" : "Search plugins"} />
    </label>
    {#if !bg3 && !ordered}
      <button class="btn btn-outline" disabled={sorting} onclick={sort}>
        <Sparkles size={15} class={sorting ? "animate-pulse text-ember" : "text-ember"} />
        {sorting ? "Sorting…" : "Sort with LOOT"}
      </button>
    {/if}
  </header>

  <div class="mx-6 mb-4 flex min-h-0 flex-1 flex-col overflow-hidden rounded-[12px] border border-line bg-surface">
    {#if ordered}
      <div class="grid grid-cols-[28px_56px_minmax(0,1.1fr)_minmax(0,0.8fr)_minmax(0,1.3fr)] items-center gap-2 border-b border-line px-2 py-2 text-[11px] font-semibold tracking-wider text-mute uppercase">
        <span></span><span>Index</span><span>{er || hl ? "Mod folder" : kcd ? "Mod id" : "Archive"}</span><span>Mod</span><span>Conflicts</span>
      </div>
    {:else}
    <div class="grid grid-cols-[28px_44px_64px_minmax(0,1fr)_120px] items-center gap-2 border-b border-line px-2 py-2 text-[11px] font-semibold tracking-wider text-mute uppercase">
      <span></span><span></span><span>Index</span><span>{bg3 ? "Mod" : "Plugin"}</span><span>{bg3 ? "" : "Flags"}</span>
    </div>
    {/if}
    <!-- Rows are groups, not listbox options: they hold a drag handle and a switch. -->
    <div class="min-h-0 flex-1 overflow-y-auto" bind:this={list} role="group" aria-label={kcd || er || hl ? "Mods" : cp ? "Archives" : bg3 ? "Mods" : "Plugins"}>
      {#if ordered}
        {#each shown as p, i (key(p))}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (Focus a row to use its keyboard commands.) -->
          <div
            data-reorder-row
            role="group"
            aria-label={p.name}
            aria-keyshortcuts={shortcuts(p)}
            tabindex="0"
            onkeydown={(e) => onKey(e, p)}
            class="group relative grid grid-cols-[28px_56px_minmax(0,1.1fr)_minmax(0,0.8fr)_minmax(0,1.3fr)] items-center gap-2 border-b border-line-soft px-2 py-[6px] outline-none last:border-b-0 hover:bg-hover/60 focus-visible:bg-hover
              {reorder.dragging === key(p) ? 'opacity-40' : ''}"
          >
            {#if reorder.over === i && reorder.dragging !== null}
              <div class="pointer-events-none absolute -top-px right-2 left-2 h-0.5 rounded-full bg-ember"></div>
            {/if}
            {#if reorder.over === shown.length && i === shown.length - 1 && reorder.dragging !== null}
              <div class="pointer-events-none absolute right-2 -bottom-px left-2 h-0.5 rounded-full bg-ember"></div>
            {/if}
            <button
              class="grid h-7 w-6 cursor-grab place-items-center rounded text-mute/60 hover:text-fg disabled:invisible"
              tabindex="-1"
              aria-label="Drag to reorder {p.name}"
              disabled={!canReorder}
              onpointerdown={(e) => list && reorder.start(e, key(p), app.plugins.map(key), list)}
            >
              <GripVertical size={14} />
            </button>
            <span class="font-mono text-[12px] text-mute tabular">{p.loadIndex ?? ""}</span>
            <div class="min-w-0 truncate text-fg">{p.name}</div>
            <div class="min-w-0 truncate text-dim">{p.group ?? ""}</div>
            <div class="min-w-0 truncate text-[12px] {(p.overrides ?? []).length ? 'text-warn' : 'text-mute'}">{overrideLine(p)}</div>
          </div>
        {/each}
      {:else}
      {#each shown as p, i (key(p))}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (Focus a row to use its keyboard commands.) -->
        <div
          data-reorder-row
          role="group"
          aria-label={p.name}
          aria-keyshortcuts={shortcuts(p)}
          tabindex="0"
          onkeydown={(e) => onKey(e, p)}
          class="group relative grid grid-cols-[28px_44px_64px_minmax(0,1fr)_120px] items-center gap-2 border-b border-line-soft px-2 py-[6px] outline-none last:border-b-0 hover:bg-hover/60 focus-visible:bg-hover
            {reorder.dragging === key(p) ? 'opacity-40' : ''} {!p.active ? 'text-mute' : ''}"
        >
          {#if reorder.over === i && reorder.dragging !== null}
            <div class="pointer-events-none absolute -top-px right-2 left-2 h-0.5 rounded-full bg-ember"></div>
          {/if}
          {#if reorder.over === shown.length && i === shown.length - 1 && reorder.dragging !== null}
            <div class="pointer-events-none absolute right-2 -bottom-px left-2 h-0.5 rounded-full bg-ember"></div>
          {/if}
          {#if p.locked}
            <span class="grid h-7 w-6 place-items-center text-mute/60" title="Loaded by the game automatically"><Lock size={12} /></span>
          {:else}
            <button
              class="grid h-7 w-6 cursor-grab place-items-center rounded text-mute/60 hover:text-fg disabled:invisible"
              tabindex="-1"
              aria-label="Drag to reorder {p.name}"
              disabled={!canReorder || !movable(p)}
              onpointerdown={(e) => list && reorder.start(e, key(p), app.plugins.map(key), list)}
            >
              <GripVertical size={14} />
            </button>
          {/if}
          <Toggle checked={p.active} disabled={p.locked} label="Activate {p.name}" onchange={(v) => app.setPluginActive(key(p), v)} />
          <span class="font-mono text-[12px] text-mute tabular">{p.loadIndex ?? ""}</span>
          <div class="min-w-0">
            <div class="truncate {p.active ? 'text-fg' : ''}">{p.name}</div>
            {#if p.missingMasters.length}
              <div class="flex items-center gap-1 truncate text-[11.5px] text-bad">
                <CircleAlert size={12} class="shrink-0" /> Missing: {p.missingMasters.join(", ")}
              </div>
            {/if}
            {#if p.unreadable}
              <div class="flex items-center gap-1 truncate text-[11.5px] text-warn">
                <CircleAlert size={12} class="shrink-0" /> Couldn't read this plugin file. Close any tool that has it open, or reinstall the mod it came from.
              </div>
            {/if}
          </div>
          <div class="flex gap-1">
            {#if p.isMaster}<span class="rounded bg-raised px-1.5 py-px text-[10.5px] font-semibold text-dim ring-1 ring-line">ESM</span>{/if}
            {#if p.isLight}<span class="rounded bg-info-lo px-1.5 py-px text-[10.5px] font-semibold text-info">ESL</span>{/if}
            {#if p.isMedium}<span class="rounded bg-info-lo px-1.5 py-px text-[10.5px] font-semibold text-info" title="Medium master">Medium</span>{/if}
          </div>
        </div>
      {/each}
      {/if}
      {#if shown.length === 0}
        <div class="p-10 text-center text-mute">{app.plugins.length ? "Nothing matches." : kcd ? "Install and deploy a mod to see it here." : cp ? "Install and deploy a mod with a .archive file to see it here." : bg3 ? "Install and deploy a mod with a .pak file to see it here." : "No plugins found. Install and enable mods that include .esp, .esm or .esl files."}</div>
      {/if}
    </div>
  </div>
</section>

<script lang="ts">
  // Which files a mod shares with other enabled mods and whose copy the game
  // gets, from the last deployment plan. Opened from the Mods list's
  // Conflicts column.
  import { ArrowDown, ArrowDownToLine, ArrowUp, ArrowUpFromLine, Layers } from "@lucide/svelte";
  import { tick, untrack } from "svelte";
  import { api, type ModConflictGroup, type ModView } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import { app } from "../lib/state.svelte";

  let {
    modId,
    onclose,
    onmove,
  }: {
    modId: number | null;
    onclose: () => void;
    /** Moves the mod one place in the list; resolves once the order is saved. */
    onmove: (mod: ModView, direction: -1 | 1, button: HTMLElement) => Promise<void>;
  } = $props();

  let groups = $state<ModConflictGroup[] | null>(null);
  let loadedFor = $state<number | null>(null);
  let moving = $state(false);
  let upButton = $state<HTMLButtonElement>();
  let downButton = $state<HTMLButtonElement>();

  const mod = $derived(modId === null ? null : app.mods.find((m) => m.id === modId) ?? null);
  const position = $derived(mod ? app.mods.indexOf(mod) : -1);
  const updating = $derived(app.deploying || app.deployDirty);

  $effect(() => {
    const id = modId;
    // Deploys and reorders refresh the mod list; the conflicts change with it.
    void app.mods;
    if (id === null) {
      groups = null;
      loadedFor = null;
      return;
    }
    if (untrack(() => loadedFor) !== id) groups = null;
    let stale = false;
    void untrack(() => app.guard("Couldn't load the conflicts", () => api.modConflicts(id))).then((result) => {
      if (stale) return;
      groups = result ?? [];
      loadedFor = id;
    });
    return () => {
      stale = true;
    };
  });

  async function move(direction: -1 | 1) {
    const button = direction < 0 ? upButton : downButton;
    if (!mod || moving || !button) return;
    // Reaching the top or bottom switches this button off, and a disabled
    // button drops focus to the page until the save finishes. Move focus first.
    const other = direction < 0 ? downButton : upButton;
    const reachesEdge = direction < 0 ? position <= 1 : position >= app.mods.length - 2;
    if (reachesEdge && other && !other.disabled) other.focus();
    moving = true;
    try {
      await onmove(mod, direction, button);
    } finally {
      moving = false;
    }
    // At the top or bottom the button switches off; keep focus in the dialog.
    await tick();
    if (button.disabled) (direction < 0 ? downButton : upButton)?.focus();
  }

  const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;
</script>

<Modal open={modId !== null} {onclose} labelledby="conflict-details-title" width="620px">
  {#if mod}
    <div class="flex shrink-0 items-center gap-3 border-b border-line px-5 py-4">
      <div class="grid h-9 w-9 shrink-0 place-items-center rounded-lg {mod.overwrittenBy ? 'bg-warn-lo text-warn' : 'bg-ok-lo text-ok'}">
        <Layers size={18} />
      </div>
      <div class="min-w-0 flex-1">
        <h2 id="conflict-details-title" class="truncate font-display text-[16px] font-semibold">Conflicts for {mod.name}</h2>
        <p class="text-[12.5px] text-mute">When mods share a file, the one lower in the list wins and the game uses its copy.</p>
      </div>
    </div>

    <!-- svelte-ignore a11y_no_noninteractive_tabindex (Allow keyboard scrolling through long file lists.) -->
    <div class="focus-inset min-h-[200px] flex-1 overflow-y-auto p-5" role="region" aria-label="Shared files" tabindex="0">
      {#if groups === null}
        <p class="text-dim">Loading…</p>
      {:else if groups.length === 0}
        <div class="grid h-40 place-items-center text-center text-dim">
          <p>{updating ? "Firefellow is applying your changes. The list updates when it's done." : "This mod doesn't share any files with other enabled mods."}</p>
        </div>
      {:else}
        {#if updating}
          <p class="mb-3 text-[12.5px] text-mute">Firefellow is applying your changes. The list updates when it's done.</p>
        {/if}
        <ul class="flex flex-col gap-2">
          {#each groups as group (`${group.otherId}-${group.wins}`)}
            <li class="rounded-[10px] border border-line bg-surface p-3" data-conflict-group={group.wins ? "wins" : "loses"}>
              <div class="flex items-center gap-2">
                {#if group.wins}
                  <ArrowUpFromLine size={14} class="shrink-0 text-ok" />
                  <span class="min-w-0 flex-1 truncate">Wins over <span class="font-medium">{group.otherName}</span></span>
                {:else}
                  <ArrowDownToLine size={14} class="shrink-0 text-warn" />
                  <span class="min-w-0 flex-1 truncate">Overwritten by <span class="font-medium">{group.otherName}</span></span>
                {/if}
                <span class="shrink-0 text-[12px] text-mute tabular">{plural(group.total, "file")}</span>
              </div>
              <ul class="mt-2 space-y-0.5 font-mono text-[12px] text-dim select-text" aria-label="Files shared with {group.otherName}">
                {#each group.files as file (file)}
                  <li class="break-all">{file}</li>
                {/each}
                {#if group.total > group.files.length}
                  <li class="font-sans text-mute">and {plural(group.total - group.files.length, "more file")}</li>
                {/if}
              </ul>
            </li>
          {/each}
        </ul>
      {/if}
    </div>

    <div class="flex shrink-0 items-center gap-2 border-t border-line p-4">
      <button bind:this={upButton} class="btn btn-outline h-8" disabled={position <= 0} onclick={() => move(-1)}>
        <ArrowUp size={14} /> Move up
      </button>
      <button bind:this={downButton} class="btn btn-outline h-8" disabled={position < 0 || position >= app.mods.length - 1} onclick={() => move(1)}>
        <ArrowDown size={14} /> Move down
      </button>
      <span class="text-[12.5px] text-mute tabular" role="status">Position {position + 1} of {app.mods.length}</span>
      <!-- svelte-ignore a11y_autofocus (Start on Close, like other Hearth dialogs start on a safe action; the file list stays a Tab stop.) -->
      <button class="btn btn-ghost ml-auto" autofocus onclick={onclose}>Close</button>
    </div>
  {/if}
</Modal>

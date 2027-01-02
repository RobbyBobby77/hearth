<script lang="ts">
  // Manage the active game's profiles: switch, rename, copy and delete.

  import { Check, Copy, Pencil, Plus, Trash2 } from "@lucide/svelte";
  import { tick } from "svelte";
  import type { ProfileView } from "../api";
  import { app } from "../state.svelte";
  import Modal from "./Modal.svelte";

  let { open, onclose }: { open: boolean; onclose: () => void } = $props();

  type Editing = { kind: "rename" | "copy"; id: number; name: string } | { kind: "new"; name: string };
  let editing = $state<Editing | null>(null);
  let deleting = $state<ProfileView | null>(null);
  let busy = $state(false);
  let list = $state<HTMLElement>();

  const game = $derived(app.game);
  const profiles = $derived(game?.profiles ?? []);
  const active = $derived(game?.activeProfile ?? null);
  /** Where Hearth goes if the active profile is deleted: the one above it, else below. */
  const fallback = $derived.by(() => {
    if (!deleting || deleting.id !== active) return null;
    const index = profiles.findIndex((p) => p.id === deleting!.id);
    return profiles[index > 0 ? index - 1 : index + 1] ?? null;
  });

  $effect(() => {
    if (!open) {
      editing = null;
      deleting = null;
    }
  });

  function modsOn(p: ProfileView) {
    const n = p.id === active ? app.mods.filter((m) => m.enabled).length : p.enabledMods;
    return n === 0 ? "No mods on" : `${n} mod${n === 1 ? "" : "s"} on`;
  }

  async function edit(next: Editing) {
    editing = next;
    await tick();
    const input = list?.querySelector<HTMLInputElement>("[data-profile-input]");
    input?.focus();
    input?.select();
  }

  function copyName(name: string) {
    const taken = new Set(profiles.map((p) => p.name.toLowerCase()));
    for (let i = 1; ; i++) {
      const candidate = i === 1 ? `${name} (copy)` : `${name} (copy ${i})`;
      if (!taken.has(candidate.toLowerCase())) return candidate;
    }
  }

  async function save() {
    if (!editing || !editing.name.trim() || busy) return;
    busy = true;
    const current = editing;
    try {
      const ok = current.kind === "rename" ? await app.renameProfile(current.id, current.name)
        : current.kind === "copy" ? await app.duplicateProfile(current.id, current.name)
        : (await app.createProfile(current.name), true);
      if (ok) editing = null;
    } finally {
      busy = false;
    }
  }

  async function confirmDelete() {
    if (!deleting || busy) return;
    busy = true;
    try {
      if (await app.deleteProfile(deleting.id)) deleting = null;
    } finally {
      busy = false;
    }
  }

  function switchTo(p: ProfileView) {
    onclose();
    app.switchProfile(p.id);
  }
</script>

<Modal {open} {onclose} labelledby="profiles-title" width="520px">
  {#if deleting}
    <div class="p-5">
      <h2 id="profiles-title" class="font-display text-[16px] font-semibold">Delete “{deleting.name}”?</h2>
      <p class="mt-2 text-dim">
        This forgets which mods the profile turns on and their order.
        {#if deleting.separateSettings} It also deletes this profile's game settings.{/if}
        <b class="text-fg">Your installed mods, downloads and saves stay.</b>
      </p>
      {#if deleting.localSavePath}
        <p class="mt-2 text-dim">
          Any saves in this profile's own folder will stay in
          <span class="break-all text-fg">{deleting.localSavePath}</span>.
        </p>
      {/if}
      {#if fallback}
        <p class="mt-2 text-dim">It's the profile you're using, so Firefellow switches to <b class="text-fg">{fallback.name}</b> and updates your game folder to match.</p>
      {/if}
      <div class="mt-5 flex justify-end gap-2">
        <button class="btn btn-ghost" disabled={busy} onclick={() => (deleting = null)}>Cancel</button>
        <button class="btn bg-bad text-on-accent" disabled={busy} onclick={confirmDelete}>
          <Trash2 size={15} /> {busy ? "Deleting…" : "Delete profile"}
        </button>
      </div>
    </div>
  {:else}
    <div class="min-h-0 overflow-y-auto p-5">
      <h2 id="profiles-title" class="font-display text-[16px] font-semibold">Profiles{game ? ` · ${game.name}` : ""}</h2>
      <p class="mt-1 text-[13px] text-dim">
        Each profile remembers which mods are on and their load order. Mods are installed once and shared, so switching is quick.
      </p>

      <ul bind:this={list} class="mt-4 space-y-1.5" aria-label="Profiles">
        {#each profiles as p (p.id)}
          {@const isActive = p.id === active}
          <li class="rounded-[10px] border p-2.5 {isActive ? 'border-ember/50 bg-ember-lo/40' : 'border-line bg-surface'}">
            {#if editing && editing.kind !== "new" && editing.id === p.id}
              <form class="flex items-center gap-2" onsubmit={(e) => { e.preventDefault(); save(); }}>
                <input data-profile-input class="field h-8 min-w-0 flex-1" maxlength="64" bind:value={editing.name}
                  aria-label={editing.kind === "rename" ? `New name for ${p.name}` : `Name for the copy of ${p.name}`}
                  onkeydown={(e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); editing = null; } }} />
                <button type="button" class="btn btn-ghost h-8" onclick={() => (editing = null)}>Cancel</button>
                <button class="btn btn-primary h-8" disabled={busy || !editing.name.trim()}>{editing.kind === "rename" ? "Save" : "Create copy"}</button>
              </form>
            {:else}
              <div class="flex items-center gap-3">
                <div class="min-w-0 flex-1">
                  <div class="flex items-center gap-2">
                    <span class="truncate font-medium">{p.name}</span>
                    {#if isActive}<span class="flex shrink-0 items-center gap-1 rounded bg-ember px-1.5 py-0.5 text-[10.5px] font-semibold text-on-accent"><Check size={11} strokeWidth={3} /> In use</span>{/if}
                  </div>
                  <div class="text-[12px] text-mute">{modsOn(p)}</div>
                </div>
                {#if !isActive}
                  <button class="btn btn-outline h-8" onclick={() => switchTo(p)}>Switch</button>
                {/if}
                <button class="btn btn-ghost h-8 px-2" aria-label="Rename {p.name}" title="Rename" onclick={() => edit({ kind: "rename", id: p.id, name: p.name })}><Pencil size={15} /></button>
                <button class="btn btn-ghost h-8 px-2" aria-label="Copy {p.name}" title="Make a copy" onclick={() => edit({ kind: "copy", id: p.id, name: copyName(p.name) })}><Copy size={15} /></button>
                <button class="btn btn-ghost h-8 px-2 text-bad hover:bg-bad-lo disabled:opacity-40" aria-label="Delete {p.name}"
                  title={profiles.length < 2 ? "A game needs at least one profile" : "Delete"} disabled={profiles.length < 2}
                  onclick={() => (deleting = p)}><Trash2 size={15} /></button>
              </div>
            {/if}
          </li>
        {/each}
        {#if editing?.kind === "new"}
          <li class="rounded-[10px] border border-dashed border-line p-2.5">
            <form class="flex items-center gap-2" onsubmit={(e) => { e.preventDefault(); save(); }}>
              <input data-profile-input class="field h-8 min-w-0 flex-1" maxlength="64" placeholder="Profile name" aria-label="New profile name" bind:value={editing.name}
                onkeydown={(e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); editing = null; } }} />
              <button type="button" class="btn btn-ghost h-8" onclick={() => (editing = null)}>Cancel</button>
              <button class="btn btn-primary h-8" disabled={busy || !editing.name.trim()}>Add</button>
            </form>
            <p class="mt-1.5 px-0.5 text-[12px] text-mute">A new profile starts with every mod off. To start from your current setup, copy a profile instead.</p>
          </li>
        {/if}
      </ul>

      <div class="mt-5 flex items-center justify-between gap-2">
        <button class="btn btn-ghost" disabled={editing?.kind === "new"} onclick={() => edit({ kind: "new", name: "" })}><Plus size={15} /> New profile</button>
        <button class="btn btn-outline" onclick={onclose}>Done</button>
      </div>
    </div>
  {/if}
</Modal>

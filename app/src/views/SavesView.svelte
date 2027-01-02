<script lang="ts">
  import { onDestroy } from "svelte";
  import { api, errorText, type SaveView } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import { app } from "../lib/state.svelte";

  let saves = $state<SaveView[]>([]);
  let loading = $state(true);
  let fault = $state<string | null>(null);
  let pendingDelete = $state<SaveView | null>(null);
  let acting = $state<string | null>(null);

  $effect(() => {
    app.savePrompt = pendingDelete !== null;
  });
  // An app event can switch views with the confirm open; it closes with the
  // view, so the flag must not keep the native browser hidden.
  onDestroy(() => (app.savePrompt = false));

  $effect(() => {
    const id = app.game?.id;
    const profile = app.game?.profiles.find((item) => item.id === app.game?.activeProfile);
    const deploying = app.deploying;
    // These reads are the reload signal: toggling either one changes where saves live.
    void profile?.separateSettings;
    void profile?.localSaves;
    if (!id || !profile || !app.game?.managesInis) {
      saves = [];
      loading = false;
      return;
    }
    if (deploying) return;
    let current = true;
    loading = true;
    api.listSaves().then((rows) => {
      if (!current) return;
      saves = rows;
      fault = null;
      loading = false;
    }).catch((error) => {
      if (!current) return;
      fault = errorText(error);
      loading = false;
    });
    return () => {
      current = false;
    };
  });

  function when(seconds: number | null): string {
    if (seconds == null) return "Unknown date";
    return new Date(seconds * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });
  }

  async function enable(save: SaveView) {
    const names = save.gaps.filter((gap) => gap.modId != null).map((gap) => gap.name);
    if (!names.length) return;
    acting = save.path;
    const rows = await app.enableSavePlugins(names);
    if (rows) saves = rows;
    acting = null;
  }

  async function backup(save: SaveView) {
    acting = save.path;
    const written = await app.guard("Couldn't back up that save", () => api.backupSave(save.path));
    if (written?.length) app.toast("ok", "Save backed up", written[0]);
    acting = null;
  }

  async function confirmDelete() {
    const save = pendingDelete;
    if (!save) return;
    acting = save.path;
    try {
      const note = await api.deleteSave(save.path, true);
      saves = saves.filter((row) => row.path !== save.path);
      pendingDelete = null;
      if (note) app.toast("info", "Save moved to the Recycle Bin, but not its co-save", note);
      else app.toast("ok", "Save moved to the Recycle Bin", save.fileName);
    } catch (error) {
      app.toast("error", "Couldn't move that save to the Recycle Bin", errorText(error));
    } finally {
      acting = null;
    }
  }
</script>

<section class="flex min-h-0 flex-1 flex-col">
  <header class="px-6 pt-5 pb-4">
    <h1 class="font-display text-[22px] leading-tight font-semibold">Saves</h1>
    <p class="mt-0.5 text-[12.5px] text-mute">
      {#if app.game}
        {app.game.name} · {app.game.profiles.find((profile) => profile.id === app.game?.activeProfile)?.name ?? "This profile"}
      {:else}
        Choose a game first.
      {/if}
    </p>
  </header>

  <div class="min-h-0 flex-1 overflow-y-auto px-6 pb-6">
    {#if !app.game?.managesInis}
      <p class="text-dim">This game doesn't have a save list.</p>
    {:else if loading && saves.length === 0}
      <p class="text-dim">Reading saves…</p>
    {:else if fault}
      <p class="text-bad" role="alert">{fault}</p>
    {:else if saves.length === 0}
      <p class="text-dim">No saves for this profile yet.</p>
    {:else}
      <ul class="grid gap-3">
        {#each saves as save (save.path)}
          <li class="flex gap-4 rounded-[12px] border border-line bg-surface p-3">
            <div class="grid h-20 w-32 shrink-0 place-items-center overflow-hidden rounded-lg bg-panel">
              {#if save.thumbnail}
                <img src={save.thumbnail} alt="Save screenshot" class="h-full w-full object-cover" />
              {:else}
                <span class="text-[11px] text-mute">No screenshot</span>
              {/if}
            </div>
            <div class="min-w-0 flex-1">
              <div class="flex flex-wrap items-baseline gap-x-2">
                <h2 class="font-display text-[16px] font-semibold">{save.character ?? save.fileName}</h2>
                {#if save.level != null}<span class="text-[12.5px] text-mute">Level {save.level}</span>{/if}
              </div>
              <p class="mt-0.5 text-[12.5px] text-dim">
                {save.location ?? "Unknown place"}
                · {save.playTime ?? "Play time unknown"}
                · {when(save.savedAt)}
              </p>
              <p class="mt-0.5 truncate text-[11.5px] text-mute">{save.fileName}</p>
              {#if !save.readable}
                <p class="mt-2 text-[12.5px] text-warn">{save.note ?? "This save couldn't be read."}</p>
              {:else if save.summary}
                <p class="mt-2 text-[12.5px]">{save.summary}</p>
                <ul class="mt-1 text-[12px] text-mute">
                  {#each save.gaps as gap (gap.name)}
                    <li>{gap.name} · {gap.kind === "missing" ? "not installed" : "turned off"}</li>
                  {/each}
                </ul>
              {/if}
            </div>
            <div class="flex shrink-0 flex-col items-stretch gap-1">
              {#if save.gaps.some((gap) => gap.modId != null)}
                <button class="btn btn-primary h-8" disabled={acting === save.path} onclick={() => enable(save)}>Enable</button>
              {/if}
              <button class="btn btn-outline h-8" disabled={acting === save.path} onclick={() => backup(save)}>Back up</button>
              <button class="btn btn-ghost h-8" disabled={acting === save.path} onclick={() => (pendingDelete = save)}>Delete</button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</section>

<Modal open={pendingDelete !== null} onclose={() => (pendingDelete = null)} labelledby="delete-save-title">
  <div class="p-5">
    <h2 id="delete-save-title" class="font-display text-[18px] font-semibold">Move this save to the Recycle Bin?</h2>
    <p class="mt-2 text-[13px] text-dim">
      {pendingDelete?.fileName} can be restored from the Recycle Bin. Firefellow will not delete it permanently.
      {#if pendingDelete?.character}{pendingDelete.character}{/if}
    </p>
    <div class="mt-5 flex justify-end gap-2">
      <button class="btn btn-ghost" onclick={() => (pendingDelete = null)}>Cancel</button>
      <button class="btn btn-primary" onclick={confirmDelete}>Move to Recycle Bin</button>
    </div>
  </div>
</Modal>

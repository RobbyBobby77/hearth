<script lang="ts">
  import { api, errorText, isTauri, type AuthoredExportView, type DraftModView, type DraftPluginView } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import { app } from "../lib/state.svelte";

  let {
    open,
    collectionId = null,
    onclose,
    onsaved,
  }: {
    open: boolean;
    collectionId?: number | null;
    onclose: () => void;
    onsaved: () => void;
  } = $props();

  const steps = ["Mods", "Sources", "Installer choices", "Order", "Details"];
  let step = $state(0);
  let loading = $state(false);
  let saving = $state(false);
  let mods = $state<DraftModView[]>([]);
  let plugins = $state<DraftPluginView[]>([]);
  let pluginsKnown = $state(true);
  let picked = $state<number[]>([]);
  let optional = $state<Record<number, boolean>>({});
  let notes = $state<Record<number, string>>({});
  let categoryFilter = $state("all");
  let name = $state("");
  let author = $state("");
  let summary = $state("");
  let version = $state("1.0.0");
  let imagePath = $state<string | null>(null);
  let exports = $state<AuthoredExportView[]>([]);

  const categories = $derived([...new Set(mods.map((mod) => mod.categoryName))].sort((a, b) => a.localeCompare(b)));
  const visible = $derived(mods.filter((mod) => categoryFilter === "all" || mod.categoryName === categoryFilter));
  const chosen = $derived(mods.filter((mod) => picked.includes(mod.id)));
  const bundled = $derived(chosen.filter((mod) => mod.source === "bundle"));
  const missing = $derived(chosen.filter((mod) => mod.source === "missing"));
  const withChoices = $derived(chosen.filter((mod) => mod.hasFomod));

  $effect(() => {
    if (!open) return;
    void load(collectionId ?? null);
  });

  async function load(id: number | null) {
    loading = true;
    step = 0;
    const draft = await app.guard("Couldn't read the current setup", () => api.collectionDraft());
    loading = false;
    if (!draft) return;
    mods = draft.mods;
    plugins = draft.plugins;
    pluginsKnown = draft.pluginsKnown;
    notes = Object.fromEntries(draft.mods.map((mod) => [mod.id, ""]));
    optional = Object.fromEntries(draft.mods.map((mod) => [mod.id, false]));
    const rows = id === null ? [] : await api.listAuthoredCollections().catch(() => []);
    const saved = rows.find((row) => row.id === id);
    if (saved) {
      name = saved.name;
      author = saved.author;
      summary = saved.summary;
      version = saved.version;
      imagePath = saved.imagePath;
      exports = saved.exports;
      picked = saved.mods.map((mod) => mod.modId).filter((modId) => draft.mods.some((mod) => mod.id === modId));
      for (const mod of saved.mods) {
        optional[mod.modId] = mod.optional;
        notes[mod.modId] = mod.instructions;
      }
    } else {
      name = "";
      author = "";
      summary = "";
      version = "1.0.0";
      imagePath = null;
      exports = [];
      picked = draft.mods.filter((mod) => mod.enabled).map((mod) => mod.id);
    }
  }

  function toggle(id: number, on: boolean) {
    picked = on ? [...new Set([...picked, id])] : picked.filter((item) => item !== id);
  }

  function sourceLabel(mod: DraftModView) {
    if (mod.source === "nexus" && mod.nexusModId && mod.nexusFileId) return `Nexus file ${mod.nexusModId} / ${mod.nexusFileId}`;
    if (mod.source === "bundle") return `Bundled · ${mod.archiveName ?? "archive"}`;
    return "Can't be shared";
  }

  async function pickImage() {
    if (!isTauri) {
      imagePath = "preview-image.png";
      return;
    }
    const { open: choose } = await import("@tauri-apps/plugin-dialog");
    const pickedFile = await choose({
      title: "Collection image",
      filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "gif"] }],
    });
    if (typeof pickedFile === "string") imagePath = pickedFile;
  }

  async function save() {
    if (!name.trim() || !version.trim() || chosen.length === 0 || missing.length > 0) return;
    saving = true;
    try {
      let destination = app.authoringSavePath;
      if (!destination) {
        if (!isTauri) destination = `${name.trim()}.zip`;
        else {
          const { save: choose } = await import("@tauri-apps/plugin-dialog");
          const pickedFile = await choose({
            title: "Save collection file",
            defaultPath: `${name.trim()}.zip`,
            filters: [{ name: "Collection archive", extensions: ["zip"] }],
          });
          if (typeof pickedFile !== "string") return;
          destination = pickedFile;
        }
      }
      const saved = await app.saveAuthoredCollection({
        collectionId,
        name: name.trim(),
        author: author.trim(),
        summary: summary.trim(),
        version: version.trim(),
        imagePath,
        destination,
        mods: chosen.map((mod) => ({
          modId: mod.id,
          optional: optional[mod.id] === true,
          instructions: notes[mod.id]?.trim() ?? "",
        })),
      });
      if (saved) {
        app.toast("ok", `Saved ${saved.name}`, `Revision ${saved.revision}. Upload the zip on the Nexus Mods website.`);
        onsaved();
        onclose();
      }
    } catch (e) {
      // The native save dialog can fail (for example without its permission); say so instead of doing nothing.
      app.toast("error", "Couldn't choose where to save the collection", `${errorText(e)} Try again, or restart Firefellow if this keeps happening.`);
    } finally {
      saving = false;
    }
  }
</script>

<Modal open={open} onclose={onclose} labelledby="author-collection-title" width="720px">
  <div class="flex min-h-0 flex-1 flex-col">
    <div class="border-b border-line px-5 pt-5 pb-4">
      <h2 id="author-collection-title" class="font-display text-[18px] font-semibold">
        {collectionId === null ? "New collection" : "Save collection again"}
      </h2>
      <p class="mt-1 text-[13px] text-dim">Test your collection in Vortex before you publish it.</p>
      <ol class="mt-3 flex flex-wrap gap-2" aria-label="Collection steps">
        {#each steps as label, index (label)}
          <li class="rounded-full px-2.5 py-1 text-[12px] {step === index ? 'bg-ember-lo font-medium text-ember' : 'text-mute'}">
            {index + 1}. {label}
          </li>
        {/each}
      </ol>
    </div>

    <div class="min-h-0 flex-1 overflow-y-auto px-5 py-4">
      {#if loading}
        <p class="text-dim">Reading your mods…</p>
      {:else if step === 0}
        <p class="text-[13px] text-dim">Enabled mods are included. Categories narrow the list. Priority order is kept.</p>
        <label class="mt-3 flex items-center gap-2 text-[12.5px] text-mute">
          <span class="sr-only">Filter by category</span>
          <select class="field h-8" aria-label="Filter by category" bind:value={categoryFilter}>
            <option value="all">All categories</option>
            {#each categories as category (category)}
              <option value={category}>{category}</option>
            {/each}
          </select>
        </label>
        <ul class="mt-3 max-h-80 space-y-1 overflow-y-auto">
          {#each visible as mod (mod.id)}
            <li>
              <label class="flex items-center gap-2 rounded-md px-2 py-1.5 hover:bg-hover">
                <input type="checkbox" checked={picked.includes(mod.id)} onchange={(e) => toggle(mod.id, e.currentTarget.checked)} />
                <span class="min-w-0 flex-1 truncate text-[13px]">{mod.name}</span>
                <span class="rounded-full bg-raised px-2 py-0.5 text-[11px] text-mute">{mod.categoryName}</span>
                {#if !mod.enabled}<span class="text-[11px] text-mute">Disabled</span>{/if}
              </label>
            </li>
          {/each}
        </ul>
      {:else if step === 1}
        {#if bundled.length}
          <p class="mb-3 rounded-lg border border-warn/30 bg-warn-lo px-3 py-2 text-[12.5px] text-fg">
            Bundled mods are copied into the collection file. Only include archives you have permission to redistribute. Nexus files are linked, not copied.
          </p>
        {/if}
        {#if missing.length}
          <p class="mb-3 rounded-lg border border-bad/30 bg-bad-lo px-3 py-2 text-[12.5px]">
            {missing.map((mod) => mod.name).join(", ")} can't be shared. Leave them out, or reinstall them from a file.
          </p>
        {/if}
        <ul class="space-y-3">
          {#each chosen as mod (mod.id)}
            <li class="rounded-lg border border-line px-3 py-2">
              <div class="flex flex-wrap items-center gap-2">
                <span class="font-medium">{mod.name}</span>
                <span class="text-[12px] text-mute">{sourceLabel(mod)}</span>
              </div>
              <div class="mt-2 flex gap-1" role="group" aria-label="Requirement for {mod.name}">
                <button type="button" class="btn h-7 {optional[mod.id] ? 'btn-ghost' : 'btn-primary'}" aria-pressed={!optional[mod.id]} onclick={() => (optional[mod.id] = false)}>Required</button>
                <button type="button" class="btn h-7 {optional[mod.id] ? 'btn-primary' : 'btn-ghost'}" aria-pressed={optional[mod.id] === true} onclick={() => (optional[mod.id] = true)}>Optional</button>
              </div>
              <label class="mt-2 block text-[12px] text-mute">
                Install note
                <textarea class="field mt-1 min-h-16 w-full" aria-label="Install note for {mod.name}" bind:value={notes[mod.id]}></textarea>
              </label>
            </li>
          {/each}
        </ul>
      {:else if step === 2}
        <p class="text-[13px] text-dim">Installer choices already saved for these mods are written into the collection. You don't pick them again.</p>
        <ul class="mt-3 space-y-1">
          {#each chosen as mod (mod.id)}
            <li class="flex items-center justify-between gap-3 text-[13px]">
              <span class="truncate">{mod.name}</span>
              <span class="text-mute">{mod.hasFomod ? "Saved choices included" : "No installer choices"}</span>
            </li>
          {/each}
        </ul>
        {#if withChoices.length === 0}
          <p class="mt-3 text-[12.5px] text-mute">None of the selected mods have saved installer choices.</p>
        {/if}
      {:else if step === 3}
        <h3 class="text-[13px] font-semibold">Mod order</h3>
        <p class="mt-1 text-[12.5px] text-dim">Lowest priority first, the same order as the Mods page. Groups inside a category don't change this.</p>
        <ol class="mt-2 list-decimal space-y-1 pl-5 text-[13px]">
          {#each chosen as mod (mod.id)}
            <li>{mod.name}{optional[mod.id] ? " · optional" : ""}</li>
          {/each}
        </ol>
        <h3 class="mt-4 text-[13px] font-semibold">Plugin load order</h3>
        {#if pluginsKnown}
          <ol class="mt-2 space-y-1 text-[13px]">
            {#each plugins as plugin (plugin.name)}
              <li class="flex justify-between gap-3"><span class="truncate">{plugin.name}</span><span class="text-mute">{plugin.enabled ? "Enabled" : "Disabled"}</span></li>
            {/each}
          </ol>
        {:else}
          <p class="mt-2 text-[12.5px] text-mute">This game has no plugin load order to capture.</p>
        {/if}
      {:else}
        <label class="block text-[12.5px] font-medium">Name
          <input class="field mt-1 w-full" bind:value={name} aria-label="Collection name" />
        </label>
        <label class="mt-3 block text-[12.5px] font-medium">
          Collection author (optional)
          <input class="field mt-1 w-full" bind:value={author} aria-label="Collection author" />
        </label>
        <label class="mt-3 block text-[12.5px] font-medium">Summary
          <textarea class="field mt-1 min-h-20 w-full" bind:value={summary} aria-label="Collection summary"></textarea>
        </label>
        <label class="mt-3 block text-[12.5px] font-medium">Version
          <input class="field mt-1 w-40" bind:value={version} aria-label="Collection version" />
        </label>
        <div class="mt-3 flex items-center gap-2">
          <button type="button" class="btn btn-outline h-8" onclick={pickImage}>Choose image</button>
          <span class="min-w-0 truncate text-[12px] text-mute">{imagePath ?? "No image"}</span>
        </div>
        <p class="mt-4 rounded-lg bg-surface px-3 py-2 text-[12.5px] text-dim">
          Firefellow can't upload collections to Nexus Mods yet. Save the file, then on the Nexus Mods website open your collections and upload that archive.
        </p>
        {#if exports.length}
          <h3 class="mt-4 text-[13px] font-semibold">Saved files</h3>
          <ul class="mt-2 space-y-1 text-[12.5px] text-mute">
            {#each exports as item (item.revision)}
              <li>Revision {item.revision}</li>
            {/each}
          </ul>
        {/if}
      {/if}
    </div>

    <div class="flex items-center justify-between gap-2 border-t border-line px-5 py-3">
      <button type="button" class="btn btn-ghost" onclick={onclose}>Cancel</button>
      <div class="flex gap-2">
        {#if step > 0}
          <button type="button" class="btn btn-outline" onclick={() => (step -= 1)}>Back</button>
        {/if}
        {#if step < steps.length - 1}
          <button type="button" class="btn btn-primary" disabled={chosen.length === 0 || (step === 1 && missing.length > 0)} onclick={() => (step += 1)}>Next</button>
        {:else}
          <button type="button" class="btn btn-primary" disabled={saving || !name.trim() || !version.trim() || chosen.length === 0 || missing.length > 0} onclick={save}>
            Save collection file
          </button>
        {/if}
      </div>
    </div>
  </div>
</Modal>

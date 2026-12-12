<script lang="ts">
  import { api, errorText, type IniFileView } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import { app } from "../lib/state.svelte";

  let files = $state<IniFileView[]>([]);
  let storage = $state("");
  let text = $state("");
  let saved = $state("");
  let fault = $state<string | null>(null);
  let busy = $state(false);

  const gameId = $derived(app.iniGame);

  $effect(() => {
    const id = gameId;
    if (!app.iniEditor || !id) return;
    let current = true;
    busy = true;
    fault = null;
    api.listGameInis(id).then((rows) => {
      if (!current) return;
      files = rows;
      const next = rows.find((file) => file.storage === storage) ?? rows[0];
      if (next) void load(id, next.storage);
      else {
        storage = "";
        text = "";
        saved = "";
        busy = false;
      }
    }).catch((error) => {
      if (current) {
        fault = errorText(error);
        busy = false;
      }
    });
    return () => {
      current = false;
    };
  });

  async function load(id: string, next: string) {
    storage = next;
    fault = null;
    busy = true;
    try {
      const body = await api.readGameIni(id, next);
      text = body;
      saved = body;
    } catch (error) {
      fault = errorText(error);
    } finally {
      busy = false;
    }
  }

  async function save() {
    const id = gameId;
    if (!id || !storage) return;
    fault = null;
    busy = true;
    try {
      await api.writeGameIni(id, storage, text);
      saved = text;
    } catch (error) {
      fault = errorText(error);
    } finally {
      busy = false;
    }
  }

  function close() {
    app.iniEditor = false;
  }
</script>

<Modal open={app.iniEditor} onclose={close} width="640px" labelledby="ini-editor-title">
  <div class="min-h-0 overflow-y-auto p-5">
    <div class="flex items-start gap-3">
      <div class="min-w-0 flex-1">
        <h2 id="ini-editor-title" class="font-display text-[18px] font-semibold">Game INI files</h2>
        <p class="mt-1 text-[12.5px] text-mute">Edits are checked as an INI before they are saved. A bad line is left unchanged.</p>
      </div>
      <button class="btn btn-ghost" onclick={close}>Close</button>
    </div>
    {#if files.length}
      <div class="mt-4 flex flex-wrap gap-1" role="tablist" aria-label="INI files">
        {#each files as file (file.storage)}
          <button
            class="btn h-8 {file.storage === storage ? 'btn-primary' : 'btn-outline'}"
            role="tab"
            aria-selected={file.storage === storage}
            disabled={busy}
            onclick={() => gameId && load(gameId, file.storage)}
          >{file.name}</button>
        {/each}
      </div>
    {/if}
    <label class="mt-3 block">
      <span class="sr-only">INI text</span>
      <textarea class="field min-h-72 w-full resize-y font-mono text-[12.5px] leading-relaxed" bind:value={text} spellcheck="false" aria-label="INI text" disabled={busy || !storage}></textarea>
    </label>
    {#if fault}
      <p class="mt-2 text-[12.5px] text-bad" role="alert">{fault}</p>
    {/if}
    <div class="mt-4 flex justify-end gap-2">
      <button class="btn btn-ghost" onclick={close}>Cancel</button>
      <button class="btn btn-primary" disabled={busy || !storage || text === saved} onclick={save}>Save</button>
    </div>
  </div>
</Modal>

<script lang="ts">
  import { api, errorText, type IniFileView } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import { app } from "../lib/state.svelte";

  let files = $state<IniFileView[]>([]);
  let storage = $state("");
  let text = $state("");
  let saved = $state("");
  // What the file looked like when it was read. Save sends it back, so an
  // edit never lands on a file the game or another program changed since.
  let revision = "";
  let fault = $state<string | null>(null);
  let busy = $state(false);
  // Bumped by every load and by a game change, so a late read can't land on
  // the wrong file or game.
  let request = 0;

  const gameId = $derived(app.iniGame);

  $effect(() => {
    const id = gameId;
    if (!app.iniEditor || !id) return;
    let current = true;
    const ticket = ++request;
    busy = true;
    fault = null;
    api.listGameInis(id).then((rows) => {
      if (!current || ticket !== request) return;
      const previous = storage;
      files = rows;
      const next = rows.find((file) => file.storage === previous) ?? rows[0];
      if (next) void load(id, next.storage);
      else {
        clear();
        busy = false;
      }
    }).catch((error) => {
      if (current && ticket === request) {
        clear();
        fault = errorText(error);
        busy = false;
      }
    });
    return () => {
      current = false;
    };
  });

  function clear() {
    storage = "";
    text = "";
    saved = "";
    revision = "";
  }

  // The file, its text and the saved baseline change together, and only after
  // a successful read. A failed read locks the editor so Save can't write one
  // file's text into another.
  async function load(id: string, next: string) {
    const ticket = ++request;
    fault = null;
    busy = true;
    try {
      const body = await api.readGameIni(id, next);
      if (ticket !== request || id !== gameId) return;
      storage = next;
      text = body.text;
      saved = body.text;
      revision = body.revision;
    } catch (error) {
      if (ticket !== request) return;
      clear();
      fault = errorText(error);
    } finally {
      if (ticket === request) busy = false;
    }
  }

  async function save() {
    const id = gameId;
    if (!id || !storage) return;
    fault = null;
    busy = true;
    const submitted = text;
    try {
      revision = await api.writeGameIni(id, storage, revision, submitted);
      saved = submitted;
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

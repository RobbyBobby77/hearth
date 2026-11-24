<script lang="ts">
  // First-run card for Ask Hearth. Shared by the side panel and Settings.
  // The clipboard is read only when the user clicks Paste & save.

  import { ExternalLink } from "@lucide/svelte";
  import { api } from "../api";
  import { assistant } from "../assistant.svelte";

  const KEYS_URL = "https://console.anthropic.com/settings/keys";

  let typed = $state("");
  let saving = $state(false);

  async function pasteSave() {
    if (saving) return;
    saving = true;
    const ok = await assistant.saveKey(typed);
    saving = false;
    if (ok) typed = "";
  }
</script>

<div class="rounded-[10px] border border-line bg-bg p-3.5">
  <p class="text-[13px] leading-relaxed text-dim">
    Answers come from Claude by Anthropic, using your own API key, and are billed to your Anthropic account.
  </p>
  <button class="mt-2 inline-flex items-center gap-1.5 text-[12.5px] text-ember hover:underline" onclick={() => api.openUrl(KEYS_URL)}>
    <ExternalLink size={13} /> Get an API key
  </button>
  {#if assistant.hasKey}
    <p class="mt-3 text-[12.5px] text-ok">Your key is saved on this PC.</p>
  {:else}
    <form class="mt-3 flex gap-2" onsubmit={(e) => { e.preventDefault(); pasteSave(); }}>
      <input
        class="field w-full font-mono text-[12px]"
        type="password"
        placeholder="Or paste a key here"
        autocomplete="off"
        spellcheck="false"
        bind:value={typed}
        aria-label="Anthropic API key"
      />
      <button class="btn btn-primary shrink-0" disabled={saving}>{saving ? "Saving…" : "Paste & save"}</button>
    </form>
    {#if assistant.error}<p class="mt-2 text-[12.5px] text-bad">{assistant.error}</p>{/if}
  {/if}
</div>

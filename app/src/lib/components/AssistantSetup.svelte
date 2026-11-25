<script lang="ts">
  import { ExternalLink } from "@lucide/svelte";
  import { api, type AssistantProvider } from "../api";
  import { assistant, assistantProviders } from "../assistant.svelte";

  const uid = $props.id();
  let typed = $state("");
  let base = $state("");
  let model = $state("");
  let provider = $derived(assistantProviders[assistant.provider]);
  let disabled = $derived(assistant.busy || assistant.configuring);

  $effect(() => {
    assistant.provider;
    base = assistant.customBase;
    typed = "";
  });

  $effect(() => {
    assistant.provider;
    model = assistant.model;
  });
</script>

<div class="space-y-3 rounded-[10px] border border-line bg-bg p-3.5">
  <div>
    <label class="block text-[12.5px] text-dim" for={uid + "-provider"}>Provider</label>
    <select
      id={uid + "-provider"}
      class="field mt-1 w-full"
      value={assistant.provider}
      {disabled}
      onchange={(e) => assistant.setProvider(e.currentTarget.value as AssistantProvider)}
    >
      {#each Object.entries(assistantProviders) as [id, option] (id)}
        <option value={id}>{option.label}</option>
      {/each}
    </select>
    <p class="mt-1.5 text-[12.5px] leading-relaxed text-dim">{provider.destination}</p>
    {#if assistant.local}
      <p class="mt-1 text-[12.5px] text-dim">Local models are often less reliable at using tools.</p>
    {/if}
  </div>

  {#if assistant.provider === "custom"}
    <form onsubmit={(e) => { e.preventDefault(); void assistant.setProvider("custom", base); }}>
      <label class="block text-[12.5px] text-dim" for={uid + "-base"}>Base URL</label>
      <div class="mt-1 flex flex-wrap gap-2">
        <input id={uid + "-base"} class="field min-w-40 flex-1 font-mono text-[12px]" type="url"
          placeholder="https://example.com/v1" bind:value={base} required {disabled} />
        <button class="btn btn-outline" disabled={disabled || base.trim() === assistant.customBase}>Save URL</button>
      </div>
    </form>
  {/if}

  {#if !assistant.local && (assistant.provider !== "custom" || assistant.customBase)}
    {#if assistant.hasKey}
      <div class="flex items-center justify-between gap-2">
        <p class="text-[12.5px] text-ok">Your key is saved on this PC.</p>
        <button class="btn btn-ghost" {disabled} onclick={() => assistant.removeKey()}>Remove key</button>
      </div>
    {:else}
      {#if provider.keys}
        <button class="inline-flex items-center gap-1.5 text-[12.5px] text-ember hover:underline" onclick={() => api.openUrl(provider.keys!)}>
          <ExternalLink size={13} /> Get an API key
        </button>
      {/if}
      <form onsubmit={async (e) => { e.preventDefault(); if (await assistant.saveKey(typed)) typed = ""; }}>
        <label class="block text-[12.5px] text-dim" for={uid + "-key"}>
          {assistant.provider === "anthropic" ? "Anthropic API key" : assistant.provider === "custom" ? "API key (optional)" : provider.label + " API key"}
        </label>
        <div class="mt-1 flex flex-wrap gap-2">
          <input
            id={uid + "-key"}
            class="field min-w-36 flex-1 font-mono text-[12px]"
            type="password"
            placeholder="Or paste a key here"
            autocomplete="off"
            spellcheck="false"
            bind:value={typed}
            {disabled}
          />
          <button class="btn btn-primary shrink-0" {disabled}>Paste &amp; save</button>
        </div>
      </form>
    {/if}
  {/if}

  {#if assistant.canChooseModel}
    <div class="space-y-2">
      {#if assistant.models.length}
        <div>
          <label class="block text-[12.5px] text-dim" for={uid + "-model-list"}>Model</label>
          <select id={uid + "-model-list"} class="field mt-1 w-full" value={assistant.model} {disabled}
            onchange={(e) => assistant.setModel(e.currentTarget.value)}>
            {#if !assistant.models.some((option) => option.id === assistant.model)}
              <option value={assistant.model} disabled>{assistant.model || "Choose a model"}</option>
            {/if}
            {#each assistant.models as option (option.id)}
              <option value={option.id}>{option.id}{option.blurb ? " · " + option.blurb : ""}</option>
            {/each}
          </select>
        </div>
      {/if}
      <form onsubmit={(e) => { e.preventDefault(); void assistant.setModel(model); }}>
        <label class="block text-[12.5px] text-dim" for={uid + "-model"}>Model ID</label>
        <div class="mt-1 flex flex-wrap gap-2">
          <input id={uid + "-model"} class="field min-w-36 flex-1 font-mono text-[12px]"
            placeholder="Enter a model ID" bind:value={model} required maxlength="256" {disabled} />
          <button class="btn btn-outline" disabled={disabled || model.trim() === assistant.model}>Save model</button>
          <button class="btn btn-outline" type="button" {disabled} onclick={() => assistant.fetchModels()}>Fetch models</button>
        </div>
      </form>
    </div>
  {/if}
  {#if assistant.error}<p role="status" class="text-[12.5px] text-bad">{assistant.error}</p>{/if}
</div>

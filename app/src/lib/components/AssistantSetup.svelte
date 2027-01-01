<script lang="ts">
  // Picks an AI service, connects it and chooses a model. The Ask Hearth panel
  // and Settings both use this, each with its own place in the steps.

  import {
    ArrowLeft, Check, ChevronRight, ClipboardCheck, ExternalLink, LoaderCircle, Lock, PlugZap, Search, Trash2,
  } from "@lucide/svelte";
  import { tick, untrack } from "svelte";
  import { api, errorText, type AssistantModel, type AssistantProvider } from "../api";
  import { assistant } from "../assistant.svelte";
  import { FIRST_CHOICES, providerInfo, providers, type ProviderInfo } from "../assistantProviders";
  import { app } from "../state.svelte";

  let { start = null, ondone }: {
    /** Open on this service instead of the list. */
    start?: AssistantProvider | null;
    /** A service and a model are in place. */
    ondone?: () => void;
  } = $props();

  const uid = $props.id();
  // More than this many models get a search box.
  const SHORT_LIST = 8;
  const SHOWN = 30;

  let viewing = $state<AssistantProvider | null>(untrack(() => start));
  let typed = $state("");
  let base = $state("");
  let query = $state("");
  let typedModel = $state("");
  let working = $state<"connect" | "models" | "remove" | string | null>(null);
  let error = $state<string | null>(null);
  let note = $state<string | null>(null);
  let heading = $state<HTMLElement>();

  const status = $derived(assistant.status);
  const info = $derived(viewing ? providerInfo(viewing) : null);
  const current = $derived(!!info && status.provider === info.id);
  const saved = $derived(!!info && status.saved.includes(info.id));
  const models = $derived(info && current ? assistant.models[info.id] : undefined);
  const matches = $derived.by(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return (models ?? []).filter((model) => {
      const text = `${model.name} ${model.id}`.toLowerCase();
      return words.every((word) => text.includes(word));
    });
  });
  const blocked = $derived(working !== null || assistant.busy);

  // Opened on a service that's already connected: its models are the point.
  untrack(() => {
    if (start) void open(start, false);
  });

  async function run(what: string, action: () => Promise<unknown>) {
    if (working) return false;
    working = what;
    error = null;
    try {
      await action();
      return true;
    } catch (e) {
      error = errorText(e);
      return false;
    } finally {
      working = null;
    }
  }

  async function open(id: AssistantProvider | null, focus = true) {
    viewing = id;
    typed = "";
    query = "";
    typedModel = "";
    base = status.customBase;
    error = null;
    note = null;
    if (id && status.provider === id && !assistant.models[id]) void run("models", () => assistant.loadModels(id));
    if (!focus) return;
    await tick();
    heading?.focus();
  }

  /** The key comes from the box, the clipboard, or the one already saved. */
  async function connect(id: AssistantProvider, from: "typed" | "clipboard" | "saved") {
    const key = from === "typed" ? typed : "";
    const connected = await run("connect", async () => {
      note = null;
      const connection = await assistant.connect(id, key, from === "clipboard", base);
      typed = "";
      note = connection.note;
      if (connection.status.ready && !connection.note) ondone?.();
    });
    if (!connected) return;
    // The form made way for the list of models.
    await tick();
    heading?.focus();
  }

  async function choose(model: string) {
    if (!info) return;
    const id = info.id;
    if (await run(model, () => assistant.setModel(id, model))) ondone?.();
  }

  async function forget(id: AssistantProvider) {
    if (await run("remove", () => assistant.disconnect(id))) await open(id);
  }

  const host = (url: string) => new URL(url).hostname.replace(/^www\./, "");
</script>

{#snippet tile(service: ProviderInfo)}
  <span class="grid h-9 w-9 shrink-0 place-items-center rounded-[10px] bg-ember-lo text-ember"><service.icon size={18} /></span>
{/snippet}

{#snippet badge(service: ProviderInfo)}
  {#if status.provider === service.id && status.ready}
    <span class="shrink-0 rounded-md bg-ok-lo px-1.5 py-0.5 text-[10.5px] leading-tight font-medium text-ok">In use</span>
  {:else if status.saved.includes(service.id)}
    <span class="shrink-0 rounded-md bg-raised px-1.5 py-0.5 text-[10.5px] leading-tight font-medium text-dim">Key saved</span>
  {/if}
{/snippet}

{#snippet step(number: number, title: string)}
  <span class="mt-px grid h-5 w-5 shrink-0 place-items-center rounded-full bg-ember text-[11px] font-bold text-on-accent" aria-hidden="true">{number}</span>
  <span class="sr-only">Step {number}:</span>
  <span class="font-medium">{title}</span>
{/snippet}

{#snippet modelRow(model: AssistantModel)}
  {@const chosen = status.model?.id === model.id}
  <button
    class="flex w-full items-center gap-3 rounded-[10px] border px-3 py-2 text-left transition-colors disabled:opacity-60
      {chosen ? 'border-ember bg-ember-lo' : 'border-line bg-surface hover:border-ember/60 hover:bg-hover'}"
    aria-pressed={chosen}
    disabled={blocked}
    onclick={() => choose(model.id)}
  >
    <span class="min-w-0 flex-1">
      <span class="flex items-center gap-2">
        <span class="truncate font-medium">{model.name}</span>
        {#if model.recommended}<span class="shrink-0 rounded-md bg-ember px-1.5 py-px text-[10.5px] font-semibold text-on-accent">Suggested</span>{/if}
      </span>
      {#if model.hint}<span class="block truncate text-[12px] {chosen ? 'text-fg' : 'text-dim'}">{model.hint}</span>{/if}
    </span>
    {#if working === model.id}<LoaderCircle size={15} class="shrink-0 animate-spin text-ember" />
    {:else if chosen}<Check size={15} class="shrink-0 text-ember" />{/if}
  </button>
{/snippet}

<div class="@container">
  {#if !info}
    <div style="animation: rise 160ms ease-out">
      <h3 bind:this={heading} tabindex="-1" class="font-display text-[15px] font-semibold focus:outline-none">Choose an AI service</h3>
      <p class="mt-1 text-[12.5px] leading-relaxed text-dim">
        Ask Firefellow answers through your own account. Nothing is sent until you connect one and ask something.
      </p>

      <div class="mt-3 grid grid-cols-2 gap-2 @min-[600px]:grid-cols-4">
        {#each providers.slice(0, FIRST_CHOICES) as service (service.id)}
          <button
            class="relative flex min-w-0 flex-col items-start rounded-[12px] border border-line bg-surface p-3 text-left transition-all hover:-translate-y-0.5 hover:border-ember/70 hover:shadow-[0_10px_26px_-14px_var(--color-ember)]"
            onclick={() => open(service.id)}
          >
            {@render tile(service)}
            <span class="mt-2.5 font-display text-[14px] font-semibold">{service.label}</span>
            <span class="text-[12px] leading-snug text-dim">{service.blurb}</span>
            <!-- Last, so a screen reader says the service's name first. -->
            <span class="absolute top-3 right-3 flex">{@render badge(service)}</span>
          </button>
        {/each}
      </div>

      <h4 class="mt-4 mb-1.5 text-[11px] font-semibold tracking-wider text-mute uppercase">More services</h4>
      <ul class="overflow-hidden rounded-[12px] border border-line bg-surface">
        {#each providers.slice(FIRST_CHOICES) as service (service.id)}
          <li class="border-b border-line-soft last:border-b-0">
            <button class="focus-inset flex w-full items-center gap-3 px-3 py-2 text-left transition-colors hover:bg-hover" onclick={() => open(service.id)}>
              <service.icon size={16} class="shrink-0 text-ember" />
              <span class="min-w-0 flex-1">
                <span class="font-medium">{service.label}</span>
                <span class="ml-1.5 text-[12px] text-dim">{service.blurb}</span>
              </span>
              {@render badge(service)}
              <ChevronRight size={14} class="shrink-0 text-mute" />
            </button>
          </li>
        {/each}
      </ul>
    </div>
  {:else}
    <div style="animation: rise 160ms ease-out">
      <button class="btn btn-ghost -ml-2 h-7 px-2 text-[12px]" onclick={() => open(null)}><ArrowLeft size={14} /> All services</button>

      <div class="mt-2 flex items-center gap-3">
        {@render tile(info)}
        <div class="min-w-0 flex-1">
          <h3 bind:this={heading} tabindex="-1" class="font-display text-[15px] leading-tight font-semibold focus:outline-none">{info.label}</h3>
          <p class="text-[12px] text-dim">{info.blurb}</p>
        </div>
        {@render badge(info)}
      </div>

      {#if current && (saved || info.app || info.id === "custom")}
        <!-- Connected: choose a model. -->
        {#if note}<p class="mt-3 rounded-lg bg-warn-lo px-2.5 py-2 text-[12.5px] leading-relaxed text-warn" role="status">{note}</p>{/if}
        <div class="mt-4 flex items-center justify-between gap-2">
          <h4 class="text-[11px] font-semibold tracking-wider text-mute uppercase">Model</h4>
          {#if working === "models"}<span class="flex items-center gap-1.5 text-[12px] text-mute" role="status"><LoaderCircle size={12} class="animate-spin" /> Loading models…</span>{/if}
        </div>
        {#if (models?.length ?? 0) > SHORT_LIST}
          <div class="relative mt-1.5">
            <Search size={14} class="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-mute" />
            <input class="field w-full pl-8" type="search" placeholder="Search {models?.length} models" aria-label="Search models" bind:value={query} spellcheck="false" />
          </div>
        {/if}
        <div class="mt-1.5 flex flex-col gap-1.5" role="group" aria-label="Model">
          {#if status.model && !matches.some((model) => model.id === status.model?.id) && !query}{@render modelRow(status.model)}{/if}
          {#each matches.slice(0, SHOWN) as model (model.id)}{@render modelRow(model)}{/each}
          {#if models && !matches.length && (query || !status.model)}
            <p class="rounded-[10px] border border-dashed border-line px-3 py-2.5 text-[12.5px] text-dim">
              {query ? "No model matches that." : info.app ? `${info.label} has no models yet. Download one there, then select Check again.` : "No models to show. Enter a model ID below."}
            </p>
          {/if}
          {#if matches.length > SHOWN}<p class="px-1 text-[12px] text-mute">{matches.length - SHOWN} more. Search to find them.</p>{/if}
        </div>

        <details class="mt-3 text-[12.5px]">
          <summary class="cursor-pointer rounded text-dim select-none hover:text-fg">Use a model that isn't listed</summary>
          <form class="mt-2 flex gap-2" onsubmit={(e) => { e.preventDefault(); void choose(typedModel.trim()); }}>
            <input class="field min-w-0 flex-1 font-mono text-[12px]" placeholder="Model ID" aria-label="Model ID" bind:value={typedModel} maxlength="256" spellcheck="false" autocomplete="off" />
            <button class="btn btn-outline" disabled={blocked || !typedModel.trim()}>Use it</button>
          </form>
        </details>

        {#if info.tip}<p class="mt-3 rounded-lg bg-info-lo px-2.5 py-2 text-[12.5px] leading-relaxed text-fg">{info.tip}</p>{/if}

        <div class="mt-4 flex flex-wrap gap-2 border-t border-line-soft pt-3">
          <button class="btn btn-ghost h-8" disabled={blocked} onclick={() => run("models", () => assistant.loadModels(info.id))}>Check again</button>
          <button class="btn btn-ghost ml-auto h-8 text-bad hover:text-bad" disabled={blocked} onclick={() => forget(info.id)}>
            <Trash2 size={13} /> {saved ? "Remove key" : "Disconnect"}
          </button>
        </div>
      {:else if saved}
        <!-- A key is saved, but another service is in use. -->
        <p class="mt-4 text-[12.5px] leading-relaxed text-dim">Your key for {info.label} is still saved on this PC.</p>
        <div class="mt-3 flex flex-wrap gap-2">
          <button class="btn btn-primary" disabled={blocked} onclick={() => connect(info.id, "saved")}>
            {#if working === "connect"}<LoaderCircle size={14} class="animate-spin" /> Connecting…{:else}<PlugZap size={14} /> Use {info.label}{/if}
          </button>
          <button class="btn btn-ghost text-bad hover:text-bad" disabled={blocked} onclick={() => forget(info.id)}><Trash2 size={13} /> Remove key</button>
        </div>
      {:else}
        <ol class="mt-4 flex flex-col gap-4">
          {#if info.keys}
            <li class="flex flex-wrap items-start gap-x-2.5">
              {@render step(1, "Get a key")}
              <div class="mt-1 w-full pl-[30px]">
                <p class="text-[12.5px] leading-relaxed text-dim">{info.keys.steps}</p>
                <button class="btn btn-outline mt-2" onclick={() => app.guard("Couldn't open the page", () => api.openUrl(info.keys!.url))}>
                  <ExternalLink size={14} /> Open {host(info.keys.url)}
                </button>
              </div>
            </li>
            <li class="flex flex-wrap items-start gap-x-2.5">
              {@render step(2, "Bring it here")}
              <form class="mt-1 w-full pl-[30px]" onsubmit={(e) => { e.preventDefault(); void connect(info.id, typed.trim() ? "typed" : "clipboard"); }}>
                <p class="text-[12.5px] leading-relaxed text-dim">Copy the key, then select Paste &amp; connect. You can also paste it into the box.</p>
                <div class="mt-2 flex flex-wrap gap-2">
                  <input
                    class="field min-w-36 flex-1 font-mono text-[12px]"
                    type="password"
                    aria-label="{info.label} API key"
                    placeholder="Paste a key"
                    autocomplete="off"
                    spellcheck="false"
                    bind:value={typed}
                    disabled={working !== null}
                  />
                  <button class="btn btn-primary shrink-0" disabled={blocked}>
                    {#if working === "connect"}<LoaderCircle size={14} class="animate-spin" /> Checking…
                    {:else if typed.trim()}<PlugZap size={14} /> Connect
                    {:else}<ClipboardCheck size={14} /> Paste &amp; connect{/if}
                  </button>
                </div>
              </form>
            </li>
          {:else if info.app}
            <li class="flex flex-wrap items-start gap-x-2.5">
              {@render step(1, `Get ${info.label} ready`)}
              <div class="mt-1 w-full pl-[30px]">
                <p class="text-[12.5px] leading-relaxed text-dim">{info.app.steps}</p>
                <button class="btn btn-outline mt-2" onclick={() => app.guard("Couldn't open the page", () => api.openUrl(info.app!.url))}>
                  <ExternalLink size={14} /> Open {host(info.app.url)}
                </button>
              </div>
            </li>
            <li class="flex flex-wrap items-start gap-x-2.5">
              {@render step(2, "Connect")}
              <div class="mt-1 w-full pl-[30px]">
                <p class="text-[12.5px] leading-relaxed text-dim">No key needed. Models on this PC make more mistakes than the big services do.</p>
                <button class="btn btn-primary mt-2" disabled={blocked} onclick={() => connect(info.id, "saved")}>
                  {#if working === "connect"}<LoaderCircle size={14} class="animate-spin" /> Looking for {info.label}…{:else}<PlugZap size={14} /> Connect to {info.label}{/if}
                </button>
              </div>
            </li>
          {:else}
            <li>
              <form class="flex flex-col gap-3" onsubmit={(e) => { e.preventDefault(); void connect(info.id, "typed"); }}>
                <div>
                  <label class="text-[12.5px] font-medium" for={uid + "-base"}>Address</label>
                  <input id={uid + "-base"} class="field mt-1 w-full font-mono text-[12px]" type="url" placeholder="https://example.com/v1" bind:value={base} required spellcheck="false" disabled={working !== null} />
                </div>
                <div>
                  <label class="text-[12.5px] font-medium" for={uid + "-key"}>API key <span class="font-normal text-mute">(if it needs one)</span></label>
                  <input id={uid + "-key"} class="field mt-1 w-full font-mono text-[12px]" type="password" autocomplete="off" spellcheck="false" bind:value={typed} disabled={working !== null} />
                </div>
                <button class="btn btn-primary self-start" disabled={blocked || !base.trim()}>
                  {#if working === "connect"}<LoaderCircle size={14} class="animate-spin" /> Connecting…{:else}<PlugZap size={14} /> Connect{/if}
                </button>
              </form>
            </li>
          {/if}
        </ol>
        {#if info.cost}<p class="mt-4 text-[12.5px] leading-relaxed text-dim">{info.cost}</p>{/if}
        {#if info.tip}<p class="mt-2 rounded-lg bg-info-lo px-2.5 py-2 text-[12.5px] leading-relaxed text-fg">{info.tip}</p>{/if}
        {#if !info.app}
          <p class="mt-3 flex gap-2 text-[12px] leading-relaxed text-mute">
            <Lock size={13} class="mt-0.5 shrink-0" />
            <span>The key is kept in {app.state?.linux ? "your system's keyring" : "Windows Credential Manager"} on this PC. Firefellow sends it to {info.to} and nowhere else.</span>
          </p>
        {/if}
      {/if}

      {#if error}<p class="mt-3 rounded-lg bg-bad-lo px-2.5 py-2 text-[12.5px] leading-relaxed text-bad" role="alert">{error}</p>{/if}
    </div>
  {/if}
</div>

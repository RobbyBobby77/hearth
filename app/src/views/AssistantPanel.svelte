<script lang="ts">
  // Side panel chat. It overlays the page; it does not replace it.

  import { Sparkles, X } from "@lucide/svelte";
  import { untrack } from "svelte";
  import AssistantSetup from "../lib/components/AssistantSetup.svelte";
  import { assistant, assistantProviders, segments } from "../lib/assistant.svelte";
  import { app } from "../lib/state.svelte";

  let draft = $state("");

  // A question offered from an error or a health issue.
  $effect(() => {
    const suggestion = assistant.suggestion;
    if (!suggestion || !assistant.ready) return;
    untrack(() => {
      draft = suggestion;
      assistant.suggestion = "";
    });
  });
  let scroller = $state<HTMLDivElement | null>(null);
  let panel = $state<HTMLElement | null>(null);

  // Same tab cycle as Modal. A dialog element would center itself and dim the window.
  function tabbables(root: HTMLElement, shift: boolean) {
    const stops = [...root.querySelectorAll<HTMLElement>("button, input, select, textarea, a[href], [tabindex]")]
      .filter((element) => element.tabIndex >= 0 && !element.matches(":disabled") && element.getClientRects().length > 0);
    return stops.filter((element) => {
      if (!(element instanceof HTMLInputElement) || element.type !== "radio" || !element.name) return true;
      const group = stops.filter((other): other is HTMLInputElement => other instanceof HTMLInputElement
        && other.type === "radio" && other.name === element.name && other.form === element.form);
      return element === (group.find((radio) => radio.checked) ?? (shift ? group.at(-1) : group[0]));
    });
  }

  function onPanelKey(event: KeyboardEvent) {
    if (!assistant.open || !panel) return;
    if (event.key === "Escape") {
      event.preventDefault();
      assistant.setOpen(false);
      return;
    }
    if (event.key !== "Tab" || event.defaultPrevented) return;
    const items = tabbables(panel, event.shiftKey);
    const first = items[0];
    const last = items.at(-1);
    const inside = document.activeElement instanceof Node && panel.contains(document.activeElement);
    if (!first || !inside || (event.shiftKey ? document.activeElement === first : document.activeElement === last)) {
      event.preventDefault();
      (event.shiftKey ? last : first)?.focus();
    }
  }

  $effect(() => {
    if (!assistant.open || !panel) return;
    const root = panel;
    const opener = document.activeElement instanceof HTMLElement && !root.contains(document.activeElement)
      ? document.activeElement
      : null;
    const pullBack = (event: FocusEvent) => {
      if (event.target instanceof Node && root.contains(event.target)) return;
      tabbables(root, false)[0]?.focus();
    };
    document.addEventListener("focusin", pullBack);
    tabbables(root, false)[0]?.focus();
    return () => {
      document.removeEventListener("focusin", pullBack);
      if (opener?.isConnected && document.activeElement !== opener) opener.focus();
    };
  });

  $effect(() => {
    const game = app.game?.id;
    app.game?.activeProfile;
    if (assistant.open && game) untrack(() => void assistant.refresh());
  });

  $effect(() => {
    assistant.transcript;
    assistant.draftText;
    assistant.draftThinking;
    assistant.busy;
    queueMicrotask(() => scroller?.scrollTo({ top: scroller.scrollHeight }));
  });

  function send() {
    const text = draft;
    if (!text.trim() || assistant.busy || assistant.pending) return;
    draft = "";
    void assistant.send(text);
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      send();
    }
  }
</script>

<svelte:window onkeydown={onPanelKey} />

{#if assistant.open}
  <!-- svelte-ignore a11y_no_noninteractive_element_to_interactive_role (side panel, not a centered dialog) -->
  <div
    bind:this={panel}
    class="fixed top-12 right-0 bottom-7 z-30 flex w-[400px] max-w-full flex-col border-l border-line bg-panel shadow-[var(--shadow-pop)]"
    style="animation: assistant-in 160ms ease-out"
    role="dialog"
    aria-modal="true"
    aria-label="Ask Hearth"
    tabindex="-1"
  >
    <div class="flex h-12 shrink-0 items-center gap-2 border-b border-line-soft px-3">
      <Sparkles size={15} class="text-ember" />
      <h2 class="flex-1 font-display text-[14px] font-semibold">Ask Hearth</h2>
      <button class="btn btn-ghost h-7 px-2 text-[12px]" disabled={assistant.busy || assistant.configuring} onclick={() => assistant.newChat()}>New chat</button>
      <button class="grid h-7 w-7 place-items-center rounded-md text-dim hover:bg-hover hover:text-fg" aria-label="Close Ask Hearth" onclick={() => assistant.setOpen(false)}>
        <X size={15} />
      </button>
    </div>

    <div class="min-h-0 flex-1 overflow-y-auto px-3 py-3" bind:this={scroller}>
      {#if !assistant.ready}
        <AssistantSetup />
      {:else if assistant.transcript.length === 0 && !assistant.busy}
        <p class="px-1 text-[13px] leading-relaxed text-dim">
          Ask why the game crashes, what a health warning means, which mods conflict, or which mod to install.
        </p>
      {/if}

      {#if assistant.ready}
        <div class="flex flex-col gap-2.5">
          {#each assistant.transcript as item, i (i)}
            {#if item.kind === "user"}
              <p class="ml-8 rounded-[10px] bg-raised px-3 py-2 text-[13px] whitespace-pre-wrap text-fg">{item.text}</p>
            {:else if item.kind === "thinking"}
              <details class="text-[12px] text-mute">
                <summary class="cursor-pointer select-none">Thinking…</summary>
                <p class="mt-1 whitespace-pre-wrap pl-3 text-dim">{item.text}</p>
              </details>
            {:else if item.kind === "tool"}
              <span class="w-fit rounded-full bg-raised px-2 py-0.5 text-[11.5px] text-dim ring-1 ring-line">{item.text}</span>
            {:else if item.kind === "notice"}
              <p class="text-[12.5px] text-warn">{item.text}</p>
            {:else if item.kind === "confirm"}
              <div class="rounded-[10px] border border-line bg-surface p-3">
                <p class="text-[13px] font-medium">{item.text}</p>
                {#if item.decision === "pending" || !item.decision}
                  <div class="mt-2 flex gap-2">
                    <button class="btn btn-primary h-8" disabled={assistant.busy || assistant.configuring} onclick={() => assistant.decide(item.toolUseId ?? "", true)}>
                      {item.button ?? "Run"}
                    </button>
                    <button class="btn btn-ghost h-8" disabled={assistant.busy || assistant.configuring} onclick={() => assistant.decide(item.toolUseId ?? "", false)}>Cancel</button>
                  </div>
                {:else}
                  <p class="mt-1.5 text-[12px] text-mute">{item.decision === "approved" ? "Confirmed" : "Cancelled"}</p>
                {/if}
              </div>
            {:else}
              <div class="text-[13px] leading-relaxed whitespace-pre-wrap text-fg">
                {#each segments(item.text) as part, j (j)}
                  {#if part.kind === "text"}{part.text}
                  {:else if part.kind === "mod"}
                    <button class="mx-0.5 inline rounded-full bg-ember-lo px-1.5 py-px text-[12px] font-medium text-ember ring-1 ring-ember/30" onclick={() => assistant.showMod(part.id)}>{part.label}</button>
                  {:else}
                    <button class="mx-0.5 inline rounded-full bg-warn-lo px-1.5 py-px text-[12px] font-medium text-warn ring-1 ring-warn/30" onclick={() => assistant.showIssue(part.id)}>{part.label}</button>
                  {/if}
                {/each}
              </div>
              {#if item.provider && item.model}
                <p class="text-[11px] text-mute">{assistantProviders[item.provider].label} &middot; {item.model}</p>
              {/if}
            {/if}
          {/each}

          {#if assistant.busy && (assistant.draftThinking || assistant.draftText || assistant.draftTool)}
            {#if assistant.draftThinking}
              <details open class="text-[12px] text-mute">
                <summary class="cursor-pointer">Thinking…</summary>
                <p class="mt-1 whitespace-pre-wrap pl-3 text-dim">{assistant.draftThinking}</p>
              </details>
            {/if}
            {#if assistant.draftTool}
              <span class="w-fit rounded-full bg-raised px-2 py-0.5 text-[11.5px] text-dim ring-1 ring-line">{assistant.draftTool}</span>
            {/if}
            {#if assistant.draftText}
              <p class="text-[13px] leading-relaxed whitespace-pre-wrap">{assistant.draftText}</p>
            {/if}
          {/if}
        </div>
      {/if}
      {#if assistant.error && assistant.ready}<p class="mt-3 text-[12.5px] text-bad">{assistant.error}</p>{/if}
    </div>

    {#if assistant.ready}
      <form class="shrink-0 border-t border-line-soft p-3" onsubmit={(e) => { e.preventDefault(); send(); }}>
        <textarea
          class="field max-h-36 min-h-16 w-full resize-none text-[13px]"
          rows="2"
          placeholder={assistant.pending ? "Confirm or cancel the step above" : "Ask about a crash, a warning, or a mod"}
          bind:value={draft}
          disabled={assistant.busy || assistant.pending}
          onkeydown={onKey}
          aria-label="Message Ask Hearth"
        ></textarea>
        <div class="mt-2 flex items-center justify-between">
          <span class="text-[11px] text-mute">Enter to send</span>
          {#if assistant.busy}
            <button type="button" class="btn btn-outline h-8" onclick={() => assistant.stop()}>Stop response</button>
          {:else}
            <button class="btn btn-primary h-8" disabled={assistant.pending || !draft.trim()}>Send</button>
          {/if}
        </div>
      </form>
    {/if}
  </div>
{/if}

<style>
  @keyframes assistant-in {
    from { transform: translateX(12px); opacity: 0; }
    to { transform: none; opacity: 1; }
  }
</style>

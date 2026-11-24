<script lang="ts">
  // Side panel chat. It overlays the page; it does not replace it.

  import { Sparkles, X } from "@lucide/svelte";
  import AssistantSetup from "../lib/components/AssistantSetup.svelte";
  import { assistant, segments } from "../lib/assistant.svelte";
  import { app } from "../lib/state.svelte";

  let draft = $state("");
  let scroller = $state<HTMLDivElement | null>(null);

  $effect(() => {
    const game = app.game?.id;
    if (assistant.open && game) void assistant.refresh();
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

{#if assistant.open}
  <aside
    class="fixed top-12 right-0 bottom-7 z-30 flex w-[400px] max-w-full flex-col border-l border-line bg-panel shadow-[var(--shadow-pop)]"
    style="animation: assistant-in 160ms ease-out"
    aria-label="Ask Hearth"
  >
    <header class="flex h-12 shrink-0 items-center gap-2 border-b border-line-soft px-3">
      <Sparkles size={15} class="text-ember" />
      <h2 class="flex-1 font-display text-[14px] font-semibold">Ask Hearth</h2>
      <button class="btn btn-ghost h-7 px-2 text-[12px]" disabled={assistant.busy} onclick={() => assistant.newChat()}>New chat</button>
      <button class="grid h-7 w-7 place-items-center rounded-md text-dim hover:bg-hover hover:text-fg" aria-label="Close Ask Hearth" onclick={() => assistant.setOpen(false)}>
        <X size={15} />
      </button>
    </header>

    <div class="min-h-0 flex-1 overflow-y-auto px-3 py-3" bind:this={scroller}>
      {#if !assistant.hasKey}
        <AssistantSetup />
      {:else if assistant.transcript.length === 0 && !assistant.busy}
        <p class="px-1 text-[13px] leading-relaxed text-dim">
          Ask why the game crashes, what a health warning means, which mods conflict, or which mod to install.
        </p>
      {/if}

      {#if assistant.hasKey}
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
                    <button class="btn btn-primary h-8" disabled={assistant.busy} onclick={() => assistant.decide(item.toolUseId ?? "", true)}>
                      {item.button ?? "Run"}
                    </button>
                    <button class="btn btn-ghost h-8" disabled={assistant.busy} onclick={() => assistant.decide(item.toolUseId ?? "", false)}>Cancel</button>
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
      {#if assistant.error && assistant.hasKey}<p class="mt-3 text-[12.5px] text-bad">{assistant.error}</p>{/if}
    </div>

    {#if assistant.hasKey}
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
          <button class="btn btn-primary h-8" disabled={assistant.busy || assistant.pending || !draft.trim()}>Send</button>
        </div>
      </form>
    {/if}
  </aside>
{/if}

<style>
  @keyframes assistant-in {
    from { transform: translateX(12px); opacity: 0; }
    to { transform: none; opacity: 1; }
  }
</style>

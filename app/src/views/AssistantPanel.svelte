<script lang="ts">
  // The Ask Hearth side panel. With room to spare, and always next to the
  // Nexus page, it sits beside the page and both stay usable. Otherwise it
  // lies over the page's right side and keeps the keyboard until it closes.

  import {
    ArrowLeft, ArrowRight, ArrowUp, BookOpen, Bug, Check, ChevronDown, CircleAlert, Gamepad2, GitCompare,
    ShieldAlert, Square, SquarePen, X,
  } from "@lucide/svelte";
  import { tick, untrack } from "svelte";
  import type { AssistantItem } from "../lib/api";
  import { assistant } from "../lib/assistant.svelte";
  import { providerInfo } from "../lib/assistantProviders";
  import { draftText } from "../lib/assistantText";
  import AssistantCard from "../lib/components/AssistantCard.svelte";
  import AssistantSetup from "../lib/components/AssistantSetup.svelte";
  import AssistantText from "../lib/components/AssistantText.svelte";
  import FirefellowLogo from "../lib/components/FirefellowLogo.svelte";
  import { app } from "../lib/state.svelte";

  type Work = { kind: "work"; steps: { text: string; skill?: boolean }[]; thinking: string };
  type Row = Exclude<AssistantItem, { kind: "tool" | "thinking" }> | Work;

  let scroller = $state<HTMLDivElement>();
  let panel = $state<HTMLElement>();
  let box = $state<HTMLTextAreaElement>();
  /** Follow new text, unless the player scrolled up to read. */
  let follow = true;

  const status = $derived(assistant.status);
  const setup = $derived(!status.ready || assistant.choosing);
  const over = $derived(assistant.open && !app.assistantDocked);
  const rows = $derived(inRows(assistant.items));
  const draft = $derived(inRows(assistant.draft));
  const writing = $derived(assistant.draft.at(-1)?.kind === "assistant");
  const goesTo = $derived.by(() => {
    if (!status.provider) return "";
    if (status.provider === "ollama" && status.model?.id.endsWith("cloud")) return "Goes to Ollama's cloud";
    const info = providerInfo(status.provider);
    return info.app ? "Stays on this PC" : `Goes to ${info.to}`;
  });
  const ideas = $derived([
    { icon: Gamepad2, label: "Set up a game Firefellow doesn't support", question: "Set up a game for me: ", show: true },
    { icon: Bug, label: "Find out why my game crashes", question: "My game crashes when ", show: !!app.game },
    {
      icon: ShieldAlert, label: "Explain my health warnings", show: !!app.game && app.health.some((issue) => issue.severity !== "info"),
      question: "What do my health warnings mean, and which one should I fix first?",
    },
    {
      icon: GitCompare, label: "Check my mod conflicts", show: !!app.game && app.mods.some((mod) => mod.overwrittenBy > 0),
      question: "Which of my mods conflict, and does it matter?",
    },
  ].filter((idea) => idea.show));

  /** Folds what the model did between two answers into one block. */
  function inRows(items: AssistantItem[]): Row[] {
    const out: Row[] = [];
    for (const item of items) {
      if (item.kind !== "tool" && item.kind !== "thinking") {
        out.push(item);
        continue;
      }
      let work = out.at(-1);
      if (work?.kind !== "work") {
        work = { kind: "work", steps: [], thinking: "" };
        out.push(work);
      }
      if (item.kind === "tool") work.steps.push(item);
      else work.thinking += (work.thinking ? "\n\n" : "") + item.text;
    }
    return out;
  }

  // ---- keyboard focus ------------------------------------------------------

  // Same tab cycle as Modal. A dialog element would center itself and dim the window.
  function tabbables(root: HTMLElement) {
    return [...root.querySelectorAll<HTMLElement>("button, input, select, textarea, summary, a[href], [tabindex]")]
      .filter((element) => element.tabIndex >= 0 && !element.matches(":disabled") && element.getClientRects().length > 0);
  }

  function onKey(event: KeyboardEvent) {
    if (!assistant.open || !panel || event.defaultPrevented || document.querySelector("dialog[open]")) return;
    const inside = document.activeElement instanceof Node && panel.contains(document.activeElement);
    if (event.key === "Escape" && (over || inside)) {
      event.preventDefault();
      assistant.setOpen(false);
      return;
    }
    if (event.key !== "Tab" || !over) return;
    const items = tabbables(panel);
    const edge = event.shiftKey ? items[0] : items.at(-1);
    if (!inside || document.activeElement === edge) {
      event.preventDefault();
      (event.shiftKey ? items.at(-1) : items[0])?.focus();
    }
  }

  // Opening moves the keyboard in, closing gives it back.
  $effect(() => {
    if (!assistant.open || !panel) return;
    const root = panel;
    const opener = document.activeElement instanceof HTMLElement && !root.contains(document.activeElement) ? document.activeElement : null;
    untrack(() => (box ?? tabbables(root)[0])?.focus());
    return () => {
      if (opener?.isConnected && (document.activeElement === document.body || root.contains(document.activeElement))) opener.focus();
    };
  });

  $effect(() => {
    if (!over || !panel) return;
    const root = panel;
    const pullBack = (event: FocusEvent) => {
      if (event.target instanceof Element && (root.contains(event.target) || event.target.closest("dialog"))) return;
      tabbables(root)[0]?.focus();
    };
    document.addEventListener("focusin", pullBack);
    return () => document.removeEventListener("focusin", pullBack);
  });

  // A question came from somewhere else in the app, or a new chat started.
  $effect(() => {
    if (!assistant.focusRequest) return;
    void tick().then(() => {
      box?.focus();
      box?.setSelectionRange(box.value.length, box.value.length);
    });
  });

  // ---- chat ---------------------------------------------------------------

  $effect(() => {
    // The chat belongs to the open game and its profile.
    void app.game?.id;
    void app.game?.activeProfile;
    if (assistant.open) untrack(() => void assistant.refresh());
  });

  $effect(() => {
    void rows;
    void draft;
    void draft.at(-1);
    void (writing && assistant.draft.at(-1));
    void assistant.error;
    if (follow) void tick().then(() => scroller?.scrollTo({ top: scroller.scrollHeight }));
  });

  function onScroll() {
    if (scroller) follow = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 48;
  }

  function send() {
    follow = true;
    void assistant.send();
  }

  function onBoxKey(event: KeyboardEvent) {
    if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
    event.preventDefault();
    send();
  }

  function suggest(question: string) {
    assistant.question = question;
    assistant.focusRequest++;
  }

  function finishSetup() {
    assistant.choosing = false;
    assistant.focusRequest++;
  }
</script>

<svelte:window onkeydown={onKey} />

{#snippet work(row: Work, busy: boolean)}
  <div class="flex flex-col gap-1.5">
    {#if row.steps.length}
      <ul class="flex flex-col gap-1 text-[12px] text-dim">
        {#each row.steps as step, i (i)}
          <li class="flex items-center gap-2">
            {#if step.skill}<BookOpen size={13} class="shrink-0 text-ember" />{:else}<Check size={13} class="shrink-0 text-ok" />{/if}
            {step.text}
          </li>
        {/each}
      </ul>
    {/if}
    {#if row.thinking}
      <details class="text-[12px]">
        <summary class="w-fit cursor-pointer rounded text-mute select-none hover:text-dim">{busy ? "What it's thinking" : "How it got there"}</summary>
        <p class="mt-1 border-l border-line pl-3 leading-relaxed whitespace-pre-wrap text-dim select-text">{row.thinking}</p>
      </details>
    {/if}
  </div>
{/snippet}

{#snippet line(row: Row, live: boolean)}
  {#if row.kind === "user"}
    <p class="ml-9 self-end rounded-[12px] rounded-br-[4px] bg-ember-lo px-3 py-2 text-[13px] leading-relaxed break-words whitespace-pre-wrap select-text">{row.text}</p>
  {:else if row.kind === "work"}
    {@render work(row, live)}
  {:else if row.kind === "notice"}
    <p class="flex gap-2 text-[12.5px] leading-relaxed text-warn"><CircleAlert size={14} class="mt-0.5 shrink-0" /> <span class="min-w-0">{row.text}</span></p>
  {:else if row.kind === "card"}
    <AssistantCard card={row.card} />
  {:else if row.kind === "game"}
    {@const open = app.game?.id === row.id}
    <div class="flex items-center gap-3 rounded-[12px] border border-ok/40 bg-ok-lo p-3">
      <Gamepad2 size={18} class="shrink-0 text-ok" />
      <div class="min-w-0 flex-1">
        <div class="truncate font-medium">{row.name}</div>
        <div class="text-[12px] text-dim">{open ? "Open in Firefellow now" : "Set up and ready to open"}</div>
      </div>
      {#if !open}
        <button class="btn btn-primary h-8 shrink-0" disabled={assistant.busy || app.switchingGame} onclick={() => assistant.openGame(row.id, row.path)}>
          Open game <ArrowRight size={14} />
        </button>
      {/if}
    </div>
  {:else if row.kind === "assistant"}
    <div>
      <AssistantText text={live ? draftText(row.text) : row.text} />
      {#if row.by}<p class="mt-1 text-[11px] text-mute">{row.by}</p>{/if}
    </div>
  {/if}
{/snippet}

{#if assistant.open}
  <div
    bind:this={panel}
    data-assistant
    class="flex w-[400px] max-w-full shrink-0 flex-col border-l border-line bg-panel
      {over ? 'absolute inset-y-0 right-0 z-30 shadow-[var(--shadow-pop)]' : 'relative'}"
    style="animation: assistant-in 160ms ease-out"
    role={over ? "dialog" : "complementary"}
    aria-modal={over || undefined}
    aria-label="Ask Firefellow"
  >
    <div class="flex h-12 shrink-0 items-center gap-1 border-b border-line-soft pr-2 pl-3">
      <FirefellowLogo variant="mark" size={20} interactive={true} />
      <h2 class="ml-1.5 shrink-0 font-display text-[14px] font-semibold">Ask Firefellow</h2>
      <div class="flex min-w-0 flex-1 justify-end">
        {#if !setup && status.model}
          <button
            class="btn btn-ghost h-7 min-w-0 px-2 text-[12px]"
            title="Change the AI service or model"
            disabled={assistant.busy}
            onclick={() => (assistant.choosing = true)}
          >
            <span class="sr-only">Change the model. Now using</span>
            <span class="truncate">{status.model.name}</span> <ChevronDown size={13} class="shrink-0" />
          </button>
        {/if}
      </div>
      {#if !setup}
        <button class="grid h-8 w-8 shrink-0 place-items-center rounded-lg text-dim hover:bg-hover hover:text-fg disabled:opacity-45"
          title="New chat" aria-label="New chat" disabled={assistant.busy || !assistant.items.length} onclick={() => assistant.newChat()}>
          <SquarePen size={15} />
        </button>
      {/if}
      <button class="grid h-8 w-8 shrink-0 place-items-center rounded-lg text-dim hover:bg-hover hover:text-fg" title="Close" aria-label="Close Ask Firefellow" onclick={() => assistant.setOpen(false)}>
        <X size={16} />
      </button>
    </div>

    {#if setup}
      <div class="min-h-0 flex-1 overflow-y-auto p-4">
        {#if status.ready}
          <button class="btn btn-ghost mb-2 -ml-2 h-7 px-2 text-[12px]" onclick={finishSetup}><ArrowLeft size={14} /> Back to the chat</button>
        {/if}
        <AssistantSetup start={status.ready ? status.provider : null} ondone={finishSetup} />
      </div>
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex (Lets the keyboard scroll a long chat.) -->
      <div class="focus-inset min-h-0 flex-1 overflow-y-auto" bind:this={scroller} onscroll={onScroll} role="log" aria-label="Chat" aria-busy={assistant.busy} tabindex="0">
        {#if !rows.length && !draft.length}
          <div class="relative flex min-h-full flex-col justify-center px-5 py-8">
            <div class="pointer-events-none absolute inset-x-0 top-0 h-64 opacity-70" style="background: radial-gradient(70% 100% at 50% 0%, var(--color-ember-lo), transparent 72%)"></div>
            <div class="relative text-center" style="animation: rise 240ms ease-out">
              <div class="mx-auto grid h-14 w-14 place-items-center rounded-2xl border border-ember/30 bg-ember-lo shadow-[0_0_36px_-8px_var(--color-ember)]">
                <FirefellowLogo variant="mark" size={34} interactive={true} />
              </div>
              <h3 class="mt-4 font-display text-[18px] font-semibold">What can I help with?</h3>
              <p class="mx-auto mt-1 max-w-[290px] text-[12.5px] leading-relaxed text-dim">
                I can look at your games, mods and warnings. I always ask before I change anything.
              </p>
            </div>
            <div class="relative mt-6 flex flex-col gap-2">
              {#each ideas as idea, i (idea.label)}
                <button
                  class="group flex items-center gap-3 rounded-[12px] border border-line bg-surface px-3 py-2.5 text-left transition-all hover:border-ember/70 hover:bg-hover"
                  style="animation: rise 260ms ease-out {60 + i * 45}ms backwards"
                  onclick={() => suggest(idea.question)}
                >
                  <idea.icon size={16} class="shrink-0 text-ember" />
                  <span class="min-w-0 flex-1 text-[13px]">{idea.label}</span>
                  <ArrowRight size={14} class="shrink-0 text-mute transition-transform group-hover:translate-x-0.5" />
                </button>
              {/each}
            </div>
          </div>
        {:else}
          <div class="flex flex-col gap-3.5 px-4 py-4">
            {#each rows as row, i (i)}{@render line(row, false)}{/each}
            {#each draft as row, i (i)}{@render line(row, true)}{/each}
            {#if assistant.busy && !writing}
              <p class="flex w-fit items-center gap-2 text-[12.5px] font-medium">
                <span class="ff-thinking-mark inline-grid shrink-0 place-items-center" aria-hidden="true">
                  <FirefellowLogo variant="mark" size={18} />
                </span>
                <span class="thinking">Working on it…</span>
              </p>
            {/if}
          </div>
        {/if}
      </div>

      {#if assistant.error}
        <p class="mx-3 mb-2 flex shrink-0 gap-2 rounded-lg bg-bad-lo px-2.5 py-2 text-[12.5px] leading-relaxed text-bad" role="alert">
          <CircleAlert size={14} class="mt-0.5 shrink-0" /> <span class="min-w-0">{assistant.error}</span>
        </p>
      {/if}

      <form class="shrink-0 px-3 pb-3" onsubmit={(event) => { event.preventDefault(); send(); }}>
        <div class="rounded-[12px] border border-mute bg-surface transition-colors focus-within:border-ember focus-within:ring-1 focus-within:ring-ember">
          <textarea
            bind:this={box}
            bind:value={assistant.question}
            class="block max-h-40 min-h-[52px] w-full resize-none bg-transparent px-3 pt-2.5 text-[13px] leading-relaxed [field-sizing:content] placeholder:text-mute focus-visible:outline-hidden!"
            rows="2"
            placeholder={assistant.pending ? "Or say what should be different" : "Ask about a crash, a warning, a mod or a new game"}
            onkeydown={onBoxKey}
            aria-label="Message Ask Firefellow"
          ></textarea>
          <div class="flex items-center gap-2 pr-2 pb-2 pl-3">
            <span class="min-w-0 flex-1 truncate text-[11px] text-mute">{goesTo}</span>
            {#if assistant.busy}
              <button type="button" class="btn btn-outline h-8" onclick={() => assistant.stop()}><Square size={11} fill="currentColor" /> Stop</button>
            {:else}
              <button class="btn btn-primary h-8" disabled={!assistant.question.trim()}><ArrowUp size={14} /> Send</button>
            {/if}
          </div>
        </div>
      </form>
    {/if}
  </div>
{/if}

<style>
  @keyframes assistant-in {
    from { transform: translateX(14px); opacity: 0; }
    to { transform: none; opacity: 1; }
  }

  /* A soft light runs across the words while the model works. */
  .thinking {
    color: transparent;
    background: linear-gradient(90deg, var(--color-dim) 35%, var(--color-ember) 50%, var(--color-dim) 65%) 0 0 / 200% 100%;
    background-clip: text;
    animation: shimmer 1.8s linear infinite reverse;
  }

  .ff-thinking-mark {
    animation: ff-think-pulse 1.5s ease-in-out infinite;
  }

  @keyframes ff-think-pulse {
    0%, 100% { transform: scale(1); filter: drop-shadow(0 0 4px color-mix(in srgb, var(--color-ember) 45%, transparent)); }
    50% { transform: scale(1.12); filter: drop-shadow(0 0 9px color-mix(in srgb, var(--color-warn) 70%, transparent)); }
  }

  @media (prefers-reduced-motion: reduce) {
    .ff-thinking-mark {
      animation: none;
    }
    .thinking {
      color: var(--color-dim);
      background: none;
    }
  }
</style>

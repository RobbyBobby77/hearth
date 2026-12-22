<script lang="ts">
  // A question only the player can answer. Nothing changes until they do.

  import { Check, FileArchive, FolderOpen, TriangleAlert, X } from "@lucide/svelte";
  import type { AssistantCard } from "../api";
  import { assistant } from "../assistant.svelte";

  let { card }: { card: AssistantCard } = $props();
  const uid = $props.id();
  const waiting = $derived(card.state === "pending");

  /** Folders are long: let them wrap after a slash instead of inside a name. */
  const wrappable = (value: string) => value.split(/(?<=[\\/])/);
</script>

<section
  class="rounded-[12px] border bg-surface p-3.5 {waiting ? 'border-ember/60 shadow-[0_0_28px_-12px_var(--color-ember)]' : 'border-line'}"
  aria-labelledby={uid + "-title"}
>
  <h3 id={uid + "-title"} class="font-display text-[14px] leading-snug font-semibold break-words">{card.title}</h3>

  {#if card.details.length}
    <dl class="mt-2.5 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-[12.5px]">
      {#each card.details as row (row.label)}
        <dt class="text-mute">{row.label}</dt>
        <dd class="break-words select-text">{#each wrappable(row.value) as part, i (i)}{part}<wbr />{/each}</dd>
      {/each}
    </dl>
  {/if}

  {#if card.why}
    <p class="mt-2.5 border-l-2 border-ember/40 pl-2.5 text-[12.5px] leading-relaxed text-dim">{card.why}</p>
  {/if}

  {#if card.warning}
    <p class="mt-2.5 flex gap-2 rounded-lg bg-warn-lo px-2.5 py-2 text-[12.5px] leading-relaxed text-warn">
      <TriangleAlert size={14} class="mt-0.5 shrink-0" /> <span class="min-w-0">{card.warning}</span>
    </p>
  {/if}

  {#if waiting}
    <div class="mt-3 flex flex-wrap gap-2">
      <button class="btn btn-primary" disabled={assistant.busy} onclick={() => assistant.approve(card)}>
        {#if card.pick === "folder"}<FolderOpen size={14} />{:else if card.pick === "archive"}<FileArchive size={14} />{/if}
        {card.button}
      </button>
      <button class="btn btn-ghost" disabled={assistant.busy} onclick={() => assistant.decline(card)}>Not now</button>
    </div>
  {:else}
    <p class="mt-2.5 flex items-center gap-1.5 text-[12px] {card.state === 'approved' ? 'text-ok' : 'text-mute'}">
      {#if card.state === "approved"}<Check size={13} /> You said yes
      {:else if card.state === "declined"}<X size={13} /> You said no
      {:else}Not answered in time. Ask again if you still want this.{/if}
    </p>
  {/if}
</section>

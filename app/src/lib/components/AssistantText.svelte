<script lang="ts">
  // One answer, with buttons for the mods, warnings and searches it names.

  import { Search } from "@lucide/svelte";
  import { assistant } from "../assistant.svelte";
  import { textBlocks, type Span } from "../assistantText";

  let { text }: { text: string } = $props();
  const blocks = $derived(textBlocks(text));
  const chip = "mx-px inline-flex max-w-full items-center gap-1 rounded-md px-1.5 py-px align-baseline text-[12px] font-medium ring-1 transition-colors";
</script>

<!-- Kept on one line: a space between these would show up in the text. -->
{#snippet words(spans: Span[])}{#each spans as span, i (i)}{#if span.kind === "text"}{#if span.code}<code class="rounded bg-raised px-1 py-px font-mono text-[12px] break-all">{span.text}</code>{:else if span.bold}<strong class="font-semibold">{span.text}</strong>{:else}{span.text}{/if}{:else if span.kind === "mod"}<button class="{chip} bg-ember-lo text-ember ring-ember/30 hover:ring-ember" onclick={() => assistant.showMod(span.id)}><span class="truncate">{span.label}</span></button>{:else if span.kind === "issue"}<button class="{chip} bg-warn-lo text-warn ring-warn/30 hover:ring-warn" onclick={() => assistant.showIssue(span.id)}><span class="truncate">{span.label}</span></button>{:else}<button class="{chip} bg-raised text-fg ring-line hover:ring-ember" title="Search Nexus Mods" onclick={() => assistant.searchNexus(span.words)}><Search size={11} class="shrink-0 text-ember" /><span class="truncate">{span.label}</span></button>{/if}{/each}{/snippet}

<div class="flex flex-col gap-2 text-[13px] leading-relaxed break-words select-text">
  {#each blocks as block, i (i)}
    {#if block.kind === "code"}
      <pre class="overflow-x-auto rounded-lg bg-raised px-3 py-2 font-mono text-[12px]">{block.text}</pre>
    {:else if block.kind === "heading"}
      <p class="font-semibold">{@render words(block.spans)}</p>
    {:else if block.kind === "paragraph"}
      <p class="whitespace-pre-line">{@render words(block.spans)}</p>
    {:else if block.ordered}
      <ol class="flex flex-col gap-1.5">
        {#each block.items as item, j (j)}
          <li class="flex gap-2.5">
            <span class="tabular mt-px grid h-[18px] min-w-[18px] shrink-0 place-items-center rounded-full bg-raised px-1 text-[10.5px] font-semibold text-dim">{block.start + j}</span>
            <span class="min-w-0 flex-1 whitespace-pre-line">{@render words(item)}</span>
          </li>
        {/each}
      </ol>
    {:else}
      <ul class="flex flex-col gap-1">
        {#each block.items as item, j (j)}
          <li class="flex gap-2.5">
            <span aria-hidden="true" class="mt-[8px] h-1 w-1 shrink-0 rounded-full bg-mute"></span>
            <span class="min-w-0 flex-1 whitespace-pre-line">{@render words(item)}</span>
          </li>
        {/each}
      </ul>
    {/if}
  {/each}
</div>

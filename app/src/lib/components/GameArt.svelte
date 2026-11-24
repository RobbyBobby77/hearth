<script lang="ts">
  // A game's Steam header art, or its initials on an accent tile when there's
  // no Steam art (or it can't load, e.g. offline).
  import { initials } from "../state.svelte";

  let {
    name,
    steamAppId = null,
    class: cls = "",
    text = "text-[13px]",
  }: { name: string; steamAppId?: number | null; class?: string; text?: string } = $props();

  let failed = $state(false);
  const src = $derived(
    steamAppId && !failed ? `https://cdn.cloudflare.steamstatic.com/steam/apps/${steamAppId}/header.jpg` : null,
  );
</script>

<div class="relative overflow-hidden bg-ember-lo {cls}" aria-hidden="true">
  {#if src}
    <img {src} alt="" class="absolute inset-0 h-full w-full object-cover" draggable="false" onerror={() => (failed = true)} />
  {:else}
    <div class="grid h-full w-full place-items-center font-display font-bold text-ember {text}">{initials(name)}</div>
  {/if}
</div>

<script lang="ts">
  // A game's Steam header art, or its initials on an accent tile when there's
  // no Steam art (or it can't load, e.g. offline).
  import { initials } from "../state.svelte";

  let {
    name,
    steamAppId = null,
    lazy = false,
    class: cls = "",
    text = "text-[13px]",
  }: { name: string; steamAppId?: number | null; lazy?: boolean; class?: string; text?: string } = $props();

  // Remember which game's art failed, so switching games tries again.
  let failedId = $state<number | null>(null);
  const src = $derived(
    steamAppId && steamAppId !== failedId ? `https://cdn.cloudflare.steamstatic.com/steam/apps/${steamAppId}/header.jpg` : null,
  );
</script>

<div class="relative overflow-hidden bg-ember-lo {cls}" aria-hidden="true">
  {#if src}
    <img {src} loading={lazy ? "lazy" : "eager"} alt="" class="absolute inset-0 h-full w-full object-cover" draggable="false" onerror={() => (failedId = steamAppId)} />
  {:else}
    <div class="grid h-full w-full place-items-center font-display font-bold text-ember {text}">{initials(name)}</div>
  {/if}
</div>

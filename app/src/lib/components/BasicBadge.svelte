<script lang="ts">
  import type { GameView } from "../api";

  let { support }: { support: GameView["support"] } = $props();
</script>

{#if support === "basic"}
  <span
    class="inline-flex shrink-0 rounded-md border border-line bg-raised px-1.5 py-0.5 text-[11px] leading-tight font-medium text-dim"
    title="Installs and deploys mods. No health checks or load order yet."
  >Basic</span>
{/if}

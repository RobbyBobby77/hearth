<script lang="ts">
  import type { GameView } from "../api";

  let { support }: { support: GameView["support"] } = $props();
</script>

{#if support !== "full"}
  <span
    class="inline-flex shrink-0 rounded-md border border-line bg-raised px-1.5 py-0.5 text-[11px] leading-tight font-medium text-dim"
    title={support === "experimental" ? "Still being tested. Try one mod first."
      : support === "community" ? "Uses a community game definition. Check the mod’s requirements before playing."
      : "Installs and deploys mods with limited game-specific support."}
  >{support === "experimental" ? "Experimental" : support === "community" ? "Community" : "Basic"}</span>
{/if}

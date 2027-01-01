<script lang="ts">
  import type { GameView } from "../api";

  let { support, custom = false }: { support: GameView["support"]; custom?: boolean } = $props();
</script>

{#if custom}
  <span
    class="inline-flex shrink-0 rounded-md border border-ember/40 bg-ember-lo px-1.5 py-0.5 text-[11px] leading-tight font-medium text-fg"
    title="Set up with Ask Firefellow. It isn't one of the games Firefellow is tested with, so try one mod first."
  >Experimental</span>
{:else if support !== "full"}
  <span
    class="inline-flex shrink-0 rounded-md border border-line bg-raised px-1.5 py-0.5 text-[11px] leading-tight font-medium text-dim"
    title={support === "beta" ? "Still being tested with the real game. Try one mod first."
      : support === "community" ? "Uses a community game definition. Check the mod’s requirements before playing."
      : "Installs and deploys mods with limited game-specific support."}
  >{support === "beta" ? "Beta" : support === "community" ? "Community" : "Basic"}</span>
{/if}

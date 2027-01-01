<script lang="ts">
  // Mods, Collections and Load order with no game set up (after "Skip for
  // now" on the welcome screen): point to Games instead of an empty list.

  import { ArrowRight, Gamepad2 } from "@lucide/svelte";
  import { app } from "../lib/state.svelte";
</script>

<section class="grid flex-1 place-items-center p-8">
  <div class="max-w-sm text-center" style="animation: rise 200ms ease-out">
    <div class="mx-auto grid h-12 w-12 place-items-center rounded-xl bg-raised text-mute"><Gamepad2 size={22} /></div>
    <h1 class="mt-4 font-display text-[18px] font-semibold">No game set up yet</h1>
    <p class="mt-1.5 text-[13px] text-dim">Choose a game in Games and Firefellow will manage its mods here.</p>
    <button class="btn btn-primary mx-auto mt-5" onclick={() => (app.view = "games")}>Choose a game <ArrowRight size={14} /></button>
  </div>
</section>

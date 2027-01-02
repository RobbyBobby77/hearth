<script lang="ts">
  import { CircleAlert, CircleCheck, CircleMinus, History, X } from "@lucide/svelte";
  import Modal from "../lib/components/Modal.svelte";
  import { updateDetail, updateSummary } from "../lib/modUpdates";
  import { app } from "../lib/state.svelte";

  function close() {
    app.modUpdateHistoryOpen = false;
  }
</script>

<Modal open={app.modUpdateHistoryOpen} onclose={close} labelledby="update-history-title" width="600px">
  <header class="flex items-center gap-3 border-b border-line px-5 py-4">
    <History size={19} class="text-ember" />
    <h2 class="flex-1 font-display text-[17px] font-semibold" id="update-history-title">Mod update history</h2>
    <button class="btn btn-ghost h-7 w-7 p-0" aria-label="Close update history" onclick={close}>
      <X size={16} />
    </button>
  </header>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex (Allow keyboard scrolling through long batches.) -->
  <div class="focus-inset min-h-0 overflow-y-auto px-5" tabindex="0" role="region" aria-label="Recent mod updates">
    {#each app.modUpdateHistory as { run, errors, saved }}
      {@const game = app.state?.games.find((g) => g.id === run.game)}
      <section class="border-b border-line py-4 last:border-b-0">
        <div class="mb-2 flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
          <h3 class="text-[14px] font-semibold">{updateSummary(run).text}</h3>
          <span class="text-[11.5px] text-mute tabular">{new Date(run.finishedAt * 1000).toLocaleString()}</span>
        </div>
        <div class="mb-2 text-[12px] text-dim">{game?.name ?? run.game}</div>
        {#if !saved}
          <p class="mb-2 text-[12px] text-warn">Firefellow couldn’t save these results. They’re available until you close the app.</p>
        {/if}
        <ul class="rounded-[10px] border border-line-soft bg-surface">
          {#each run.items as item}
            {@const failed = item.status === "installFailed" || item.status === "downloadFailed"}
            <li class="flex items-start gap-2.5 border-b border-line-soft px-3 py-2.5 last:border-b-0">
              {#if item.status === "updated"}
                <CircleCheck size={16} class="mt-0.5 shrink-0 text-ok" />
              {:else if failed}
                <CircleAlert size={16} class="mt-0.5 shrink-0 text-bad" />
              {:else}
                <CircleMinus size={16} class="mt-0.5 shrink-0 text-mute" />
              {/if}
              <div class="min-w-0 flex-1 break-words">
                <div class="font-medium">{item.name}</div>
                <div class="mt-0.5 text-[12px] text-dim tabular">{updateDetail(item, errors[item.modId])}</div>
              </div>
              <span class="text-[11.5px] font-medium {failed ? 'text-bad' : item.status === 'updated' ? 'text-ok' : 'text-mute'}">
                {item.status === "updated" ? "Updated" : failed ? "Failed" : item.status === "skipped" ? "Skipped" : "Cancelled"}
              </span>
            </li>
          {/each}
        </ul>
      </section>
    {/each}
  </div>
  <footer class="border-t border-line px-5 py-3 text-[12px] text-mute">Firefellow keeps the last 10 update runs across all games.</footer>
</Modal>

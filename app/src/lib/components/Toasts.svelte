<script lang="ts">
  import { CircleAlert, CircleCheck, Info, X } from "@lucide/svelte";
  import { assistant } from "../assistant.svelte";
  import { app, type Toast } from "../state.svelte";

  function ask(toast: Toast) {
    app.dismiss(toast.id);
    assistant.askAbout(`Firefellow said: "${toast.title}${toast.body ? `. ${toast.body}` : ""}" What does that mean, and what should I do?`);
  }
</script>

<!-- Beside the Ask Hearth panel while it's open, so they never cover its message box. -->
<section aria-label="Notifications" class="pointer-events-none fixed bottom-10 z-50 w-[340px] {app.assistantOpen ? 'right-[416px]' : 'right-4'}">
  <div class="flex flex-col gap-2" role="status" aria-live="polite" aria-atomic="false">
    {#each app.toasts as t (t.id)}
      <div
        class="pointer-events-auto flex gap-3 rounded-[10px] border border-line bg-raised p-3 shadow-[var(--shadow-pop)]"
        style="animation: rise 180ms ease-out"
      >
        <div class="mt-px shrink-0">
          {#if t.kind === "ok"}
            <CircleCheck size={17} class="text-ok" />
          {:else if t.kind === "error"}
            <CircleAlert size={17} class="text-bad" />
          {:else}
            <Info size={17} class="text-info" />
          {/if}
        </div>
        <div class="min-w-0 flex-1">
          <div class="break-words font-medium">{t.title}</div>
          {#if t.body}<div class="mt-0.5 text-[12.5px] break-words text-dim">{t.body}</div>{/if}
          {#if t.updateResults}
            <button type="button" class="mt-1 mr-3 text-[12px] font-medium text-ember underline-offset-2 hover:underline"
              onclick={() => { app.dismiss(t.id); app.modUpdateHistoryOpen = true; }}>
              View update history
            </button>
          {/if}
          {#if t.kind === "error"}
            <button type="button" class="mt-1 text-[12px] font-medium text-ember underline-offset-2 hover:underline" onclick={() => app.openReport()}>
              Report
            </button>
            <button type="button" class="mt-1 ml-3 text-[12px] font-medium text-ember underline-offset-2 hover:underline" onclick={() => ask(t)}>
              Ask Firefellow
            </button>
          {/if}
        </div>
        <button class="btn-ghost -m-1 h-6 shrink-0 rounded-md px-1" aria-label="Dismiss notification" onclick={() => app.dismiss(t.id)}>
          <X size={14} />
        </button>
      </div>
    {/each}
  </div>
</section>

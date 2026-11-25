<script lang="ts">
  import { CircleAlert, CircleCheck, Info, X } from "@lucide/svelte";
  import { assistant } from "../assistant.svelte";
  import { app } from "../state.svelte";

  function askAbout(title: string, body?: string) {
    const detail = body ? ` (${body})` : "";
    assistant.askAbout(`Hearth showed this error: "${title}"${detail}. What does it mean, and how do I fix it?`);
  }
</script>

<section aria-label="Notifications" class="pointer-events-none fixed right-4 bottom-10 z-50 w-[340px]">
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
          <div class="font-medium">{t.title}</div>
          {#if t.body}<div class="mt-0.5 text-[12.5px] break-words text-dim">{t.body}</div>{/if}
          {#if t.kind === "error"}
            <button type="button" class="mt-1 text-[12px] font-medium text-ember underline-offset-2 hover:underline" onclick={() => app.openReport()}>
              Report
            </button>
            {#if app.game}
              <button type="button" class="mt-1 ml-3 text-[12px] font-medium text-ember underline-offset-2 hover:underline" onclick={() => askAbout(t.title, t.body)}>
                Ask Hearth
              </button>
            {/if}
          {/if}
        </div>
        <button class="btn-ghost -m-1 h-6 shrink-0 rounded-md px-1" aria-label="Dismiss notification" onclick={() => app.dismiss(t.id)}>
          <X size={14} />
        </button>
      </div>
    {/each}
  </div>
</section>

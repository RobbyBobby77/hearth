<script lang="ts">
  import Modal from "./Modal.svelte";
  import { app } from "../state.svelte";
</script>

<Modal open={app.report !== null} onclose={() => (app.report = null)} label="Report a problem" width="560px">
  {#if app.report}
    <div class="p-5">
      <h2 class="font-display text-[16px] font-semibold">Report a problem</h2>
      <p class="mt-2 text-dim">Firefellow redacts known personal details and keys. Review the text before sharing the report.</p>
      <ul class="mt-4 flex flex-col gap-2">
        {#each app.report.items as item (item.name)}
          <li class="flex flex-col gap-0.5 text-[13px]">
            <span class="font-mono text-[12px]">{item.name}</span>
            <span class="text-dim">{item.summary}</span>
          </li>
        {/each}
      </ul>
      <details class="mt-4 rounded-[8px] border border-line bg-raised">
        <summary class="cursor-pointer px-3 py-2 text-[12.5px] text-dim">Show the redacted text</summary>
        <pre class="max-h-56 overflow-auto border-t border-line-soft px-3 py-2 font-mono text-[11px] leading-relaxed break-words whitespace-pre-wrap text-dim">{app.report.text}</pre>
      </details>
      <div class="mt-5 flex justify-end gap-2">
        <button type="button" class="btn btn-ghost" onclick={() => (app.report = null)}>Cancel</button>
        <button type="button" class="btn btn-primary" disabled={app.reportSaving} onclick={() => app.saveReport()}>
          Save report
        </button>
      </div>
    </div>
  {/if}
</Modal>

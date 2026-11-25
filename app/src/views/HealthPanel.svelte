<script lang="ts">
  import { CircleAlert, Info, ShieldCheck, Sparkles, TriangleAlert, Wrench } from "@lucide/svelte";
  import { assistant } from "../lib/assistant.svelte";
  import type { IssueView } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import { app } from "../lib/state.svelte";

  let fixing = $state<string | null>(null);

  const modName = (id: number | null) => (id === null ? null : app.mods.find((m) => m.id === id)?.name ?? null);

  const groups = $derived([
    { key: "error", label: "Needs fixing", items: app.health.filter((i) => i.severity === "error") },
    { key: "warning", label: "Worth checking", items: app.health.filter((i) => i.severity === "warning") },
    { key: "info", label: "Good to know", items: app.health.filter((i) => i.severity === "info") },
  ].filter((g) => g.items.length));

  async function fix(i: IssueView) {
    fixing = i.id;
    await app.fixIssue(i);
    fixing = null;
  }
</script>

<Modal open={app.healthOpen} onclose={() => (app.healthOpen = false)} labelledby="health-title" width="620px">
  <div class="flex shrink-0 items-center gap-3 border-b border-line px-5 py-4">
    <div class="grid h-9 w-9 place-items-center rounded-lg {app.health.length ? 'bg-warn-lo text-warn' : 'bg-ok-lo text-ok'}">
      <ShieldCheck size={18} />
    </div>
    <div class="flex-1">
      <h2 id="health-title" class="font-display text-[16px] font-semibold">Setup health</h2>
      <p class="text-[12.5px] text-mute">
        {app.health.length ? "Hearth checks every install and deploy for common problems." : "Everything Hearth checks looks good."}
      </p>
    </div>
  </div>

  <!-- svelte-ignore a11y_no_noninteractive_tabindex (Allow keyboard scrolling when there are no fix buttons.) -->
  <div class="focus-inset min-h-[200px] flex-1 overflow-y-auto p-5" role="region" aria-label="Health check results" tabindex="0">
    {#if app.health.length === 0}
      <div class="grid h-40 place-items-center text-center text-dim">
        <div>
          <ShieldCheck size={28} class="mx-auto text-ok" />
          <p class="mt-2">No problems found.</p>
        </div>
      </div>
    {/if}
    {#each groups as g (g.key)}
      <h3 class="mb-2 text-[11px] font-semibold tracking-wider text-mute uppercase">{g.label}</h3>
      <ul class="mb-5 flex flex-col gap-2 last:mb-0">
        {#each g.items as i (i.id)}
          <li id="issue-{i.id}" class="flex gap-3 rounded-[10px] border border-line bg-surface p-3">
            <div class="mt-0.5 shrink-0">
              {#if i.severity === "error"}<CircleAlert size={16} class="text-bad" />
              {:else if i.severity === "warning"}<TriangleAlert size={16} class="text-warn" />
              {:else}<Info size={16} class="text-info" />{/if}
            </div>
            <div class="min-w-0 flex-1">
              <div class="font-medium">{i.title}</div>
              <p class="mt-0.5 text-[12.5px] text-dim select-text">{i.detail}</p>
              {#if modName(i.modId) || i.plugin}
                <div class="mt-1.5 flex flex-wrap gap-1.5 text-[11px]">
                  {#if modName(i.modId)}<span class="rounded bg-raised px-1.5 py-px text-dim ring-1 ring-line">{modName(i.modId)}</span>{/if}
                  {#if i.plugin}<span class="rounded bg-raised px-1.5 py-px font-mono text-dim ring-1 ring-line">{i.plugin}</span>{/if}
                </div>
              {/if}
            </div>
            <div class="flex shrink-0 flex-col items-end gap-1.5 self-center">
              {#if i.fixLabel}
                <button class="btn btn-outline h-8 text-[12.5px]" disabled={fixing !== null} onclick={() => fix(i)}>
                  <Wrench size={13} /> {fixing === i.id ? "Fixing…" : i.fixLabel}
                </button>
              {/if}
              <button
                class="btn btn-ghost h-7 text-[12px]"
                onclick={() => assistant.askAbout(`Hearth's health check says: "${i.title}". ${i.detail} What should I do?`)}
              >
                <Sparkles size={12} /> Ask Hearth about this
              </button>
            </div>
          </li>
        {/each}
      </ul>
    {/each}
  </div>

  <div class="flex shrink-0 justify-end border-t border-line p-4">
    <button class="btn btn-ghost" onclick={() => (app.healthOpen = false)}>Close</button>
  </div>
</Modal>

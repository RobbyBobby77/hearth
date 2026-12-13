<script lang="ts">
  import { CircleAlert, CircleCheck, Download, Pause, Play, RotateCcw, Trash2, X } from "@lucide/svelte";
  import { api, type DownloadView } from "../lib/api";
  import Progress from "../lib/components/Progress.svelte";
  import { app, formatBytes } from "../lib/state.svelte";

  function eta(d: DownloadView) {
    if (!d.total || !d.speed) return "";
    const s = Math.round((d.total - d.received) / d.speed);
    if (s < 60) return `${s}s left`;
    if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s left`;
    return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m left`;
  }

  // Anything that needs the user comes first: running, then ready to install,
  // then failed; installed ones sink to the bottom.
  const rank = (d: DownloadView) =>
    ({ downloading: 0, queued: 1, paused: 2, completed: d.installed ? 5 : 3, failed: 4, cancelled: 6 })[d.state];
  const sorted = $derived([...app.downloads].sort((a, b) => rank(a) - rank(b) || b.id - a.id));
  const clearable = $derived(app.downloads.filter((d) => (d.state === "completed" && d.installed) || d.state === "cancelled" || d.state === "failed"));
  const ready = $derived(app.downloads.filter((d) => d.state === "completed" && !d.installed && !d.modUpdate).length);

  async function act(fn: () => Promise<unknown>) {
    await app.guard("Download action failed", fn);
    await app.refreshDownloads();
  }

  async function clearInstalled() {
    const r = await app.guard("Couldn't clear downloads", () => api.clearInstalledDownloads());
    await app.refreshDownloads();
    if (r?.count) app.toast("ok", `Cleared ${r.count} download${r.count === 1 ? "" : "s"}`, r.bytes ? `Freed ${formatBytes(r.bytes)}. Your installed mods are untouched.` : undefined);
    if (r?.kept) {
      const many = r.kept !== 1;
      app.toast(
        "info",
        `Kept ${r.kept} older download${many ? "s" : ""}`,
        `Hearth can't confirm ${many ? "these files are" : "this file is"} unchanged without checking ${many ? "them" : "it"}. Use Remove on ${many ? "each one" : "it"} to check and delete ${many ? "them" : "it"}.`,
      );
    }
  }

  async function remove(d: DownloadView) {
    const note = await app.guard("Couldn't remove download", () => api.removeDownload(d.id));
    await app.refreshDownloads();
    if (note) app.toast("info", `Removed ${d.name} from Downloads`, note);
  }
</script>

<section class="flex min-h-0 flex-1 flex-col">
  <header class="flex items-center gap-3 px-6 pt-5 pb-4">
    <div class="mr-auto">
      <h1 class="font-display text-[22px] leading-tight font-semibold">Downloads</h1>
      <p class="mt-0.5 text-[12.5px] text-mute">
        {#if ready}
          <b class="text-dim">{ready} ready to install</b> · they're at the top.
        {:else}
          Click <b class="text-dim">Mod Manager Download</b> on any Nexus Mods file page to send it here.
        {/if}
      </p>
    </div>
    {#if clearable.length}
      <button
        class="btn btn-ghost"
        title="Deletes the downloaded archives of mods that are already installed (and failed downloads) to free disk space. Installed mods are not touched."
        onclick={clearInstalled}
      >
        <Trash2 size={14} /> Clear installed ({clearable.length})
      </button>
    {/if}
  </header>

  <div class="min-h-0 flex-1 overflow-y-auto px-6 pb-6">
    {#if sorted.length === 0}
      <div class="grid place-items-center rounded-[14px] border border-dashed border-line py-20 text-center">
        <div class="mb-3 grid h-12 w-12 place-items-center rounded-2xl bg-ember-lo text-ember"><Download size={22} /></div>
        <div class="font-display text-[15px] font-semibold">Nothing downloading</div>
        <p class="mt-1 max-w-sm text-dim">Downloads from Nexus Mods show up here and can be installed with one click.</p>
      </div>
    {:else}
      <div class="flex flex-col gap-2">
        {#each sorted as d (d.id)}
          <div class="rounded-[12px] border border-line bg-surface p-3.5">
            <div class="flex items-center gap-3">
              <div class="grid h-9 w-9 shrink-0 place-items-center rounded-lg
                {d.state === 'completed' ? 'bg-ok-lo text-ok' : d.state === 'failed' ? 'bg-bad-lo text-bad' : 'bg-raised text-dim'}">
                {#if d.state === "completed"}<CircleCheck size={17} />{:else if d.state === "failed"}<CircleAlert size={17} />{:else}<Download size={17} />{/if}
              </div>
              <div class="min-w-0 flex-1">
                <div class="flex min-w-0 items-baseline gap-2">
                  <span class="truncate font-medium">{d.name}</span>
                  {#if d.game}<span class="shrink-0 text-[11.5px] text-mute">for {d.game}</span>{/if}
                </div>
                <div class="text-[12px] text-mute tabular">
                  {#if d.state === "downloading"}
                    {formatBytes(d.received)}{d.total ? ` of ${formatBytes(d.total)}` : ""} · {formatBytes(d.speed)}/s · {eta(d)}
                  {:else if d.state === "completed"}
                    {formatBytes(d.total ?? d.received)} · {d.installed ? "Installed" : d.modUpdate ? "Mod update" : "Ready to install"}
                  {:else if d.state === "failed"}
                    <span class="text-bad">{d.error ?? "Failed"}</span>
                  {:else if d.state === "paused"}
                    Paused · {formatBytes(d.received)}{d.total ? ` of ${formatBytes(d.total)}` : ""}
                  {:else}
                    {d.state === "queued" ? "Waiting…" : "Cancelled"}
                  {/if}
                </div>
              </div>
              <div class="flex shrink-0 items-center gap-1">
                {#if d.state === "completed" && !d.installed && !d.modUpdate}
                  <button class="btn btn-primary" onclick={() => app.installDownload(d.id)}>Install</button>
                {/if}
                {#if d.state === "downloading" || d.state === "queued"}
                  <button class="btn btn-ghost h-8 px-2" aria-label="Pause {d.name}" onclick={() => act(() => api.pauseDownload(d.id))}><Pause size={15} /></button>
                {:else if d.state === "paused"}
                  <button class="btn btn-ghost h-8 px-2" aria-label="Resume {d.name}" onclick={() => act(() => api.resumeDownload(d.id))}><Play size={15} /></button>
                {:else if d.state === "failed"}
                  <button class="btn btn-ghost h-8 px-2" aria-label="Retry {d.name}" onclick={() => act(() => api.resumeDownload(d.id))}><RotateCcw size={15} /></button>
                {/if}
                {#if d.state === "downloading" || d.state === "queued" || d.state === "paused"}
                  <button class="btn btn-ghost h-8 px-2" aria-label="Cancel {d.name}" onclick={() => act(() => api.cancelDownload(d.id))}><X size={15} /></button>
                {:else}
                  <button class="btn btn-ghost h-8 px-2" aria-label="Remove {d.name}" onclick={() => remove(d)}><Trash2 size={15} /></button>
                {/if}
              </div>
            </div>
            {#if d.state === "downloading" || d.state === "paused" || d.state === "queued"}
              <div class="mt-3"><Progress label="Download progress for {d.name}" value={d.received} total={d.total} tone={d.state === "paused" ? "mute" : "ember"} /></div>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
  </div>
</section>

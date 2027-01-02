<script lang="ts">
  import { CircleAlert, CircleCheck, Download, Pause, Play, RotateCcw, Trash2, X } from "@lucide/svelte";
  import { api, type DownloadView } from "../lib/api";
  import Progress from "../lib/components/Progress.svelte";
  import { earlierUpdateAttempts } from "../lib/modUpdates";
  import { app, formatBytes } from "../lib/state.svelte";

  function eta(d: DownloadView) {
    if (!d.total || !d.speed) return "";
    const s = Math.round((d.total - d.received) / d.speed);
    if (s < 60) return `${s}s left`;
    if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s left`;
    return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m left`;
  }

  // What needs the player comes first. Don't count a downloaded update as
  // installed until its replacement has been committed.
  // Newest first within each group.
  const groups = [
    { key: "failed", label: "Failed" },
    { key: "notInstalled", label: "Updates not installed" },
    { key: "paused", label: "Paused" },
    { key: "ready", label: "Ready to install" },
    { key: "active", label: "Downloading" },
    { key: "installing", label: "Installing" },
    { key: "done", label: "Finished" },
  ] as const;
  type GroupKey = (typeof groups)[number]["key"];
  const earlier = $derived(earlierUpdateAttempts(app.downloads));
  const groupOf = (d: DownloadView): GroupKey => {
    if (earlier.has(d.id)) return "done";
    if (d.state === "failed" || d.state === "paused") return d.state;
    if (d.state === "completed" && d.modUpdate && !d.installed) {
      return app.modUpdateProgress?.downloadId === d.id ? "installing" : "notInstalled";
    }
    if (d.state === "completed" && !d.installed && !d.modUpdate) return "ready";
    return d.state === "downloading" || d.state === "queued" ? "active" : "done";
  };
  // Within a group: downloading before queued, installed before cancelled.
  const within = (d: DownloadView) => ({ queued: 1, cancelled: 1 } as Partial<Record<DownloadView["state"], number>>)[d.state] ?? 0;
  const sorted = $derived([...app.downloads].sort((a, b) => within(a) - within(b) || b.id - a.id));
  const sections = $derived(groups
    .map((group) => ({ ...group, items: sorted.filter((d) => groupOf(d) === group.key) }))
    .filter((group) => group.items.length));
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
        `Firefellow can't confirm ${many ? "these files are" : "this file is"} unchanged without checking ${many ? "them" : "it"}. Use Remove on ${many ? "each one" : "it"} to check and delete ${many ? "them" : "it"}.`,
      );
    }
  }

  async function remove(d: DownloadView) {
    const note = await app.guard("Couldn't remove download", () => api.removeDownload(d.id));
    await app.refreshDownloads();
    if (note) app.toast("info", `Removed ${label(d)} from Downloads`, note);
  }

  /** The mod's name when Nexus told us; otherwise the archive's file name. */
  const label = (d: DownloadView) => d.modName ?? d.name;

  /** What to do about a download the last session left unfinished. */
  function interruptedHint(d: DownloadView) {
    if (d.modUpdate) return "Start the update again from the Mods page.";
    return app.state?.nexus?.isPremium
      ? "Retry starts it over."
      : "Click \"Mod Manager Download\" on its Nexus Mods page to get it again.";
  }
</script>

<section class="flex min-h-0 flex-1 flex-col">
  <header class="flex items-center gap-3 px-6 pt-5 pb-4">
    <div class="mr-auto">
      <h1 class="font-display text-[22px] leading-tight font-semibold">Downloads</h1>
      <p class="mt-0.5 text-[12.5px] text-mute">
        {#if ready}
          <b class="text-dim">{ready} ready to install</b> · anything that needs you is listed first.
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
      {#each sections as section (section.key)}
        <section class="mb-5 last:mb-0" aria-labelledby="downloads-{section.key}" data-download-group={section.key}>
          <h2 id="downloads-{section.key}" class="mb-2 text-[11px] font-semibold tracking-wider text-mute uppercase">{section.label}</h2>
          <div class="flex flex-col gap-2">
            {#each section.items as d (d.id)}
              {@const needsUpdate = section.key === "notInstalled" || (d.modUpdate && section.key === "failed")}
              {@const complete = d.state === "completed" && (!d.modUpdate || d.installed)}
              {@const needsAction = needsUpdate || section.key === "failed"}
              <div class="rounded-[12px] border border-line bg-surface p-3.5">
                <div class="flex items-center gap-3">
                  <div class="grid h-9 w-9 shrink-0 place-items-center rounded-lg
                    {needsAction ? 'bg-bad-lo text-bad' : complete ? 'bg-ok-lo text-ok' : 'bg-raised text-dim'}">
                    {#if needsAction}<CircleAlert size={17} />{:else if complete}<CircleCheck size={17} />{:else}<Download size={17} />{/if}
                  </div>
                  <div class="min-w-0 flex-1">
                    <div class="flex min-w-0 items-baseline gap-2">
                      <span class="truncate font-medium">{label(d)}</span>
                      {#if d.game}<span class="shrink-0 text-[11.5px] text-mute">for {d.game}</span>{/if}
                      {#if d.modName && d.modName !== d.name}<span class="min-w-0 truncate text-[11.5px] text-mute" title={d.name}>{d.name}</span>{/if}
                    </div>
                    <div class="text-[12px] text-mute tabular">
                      {#if earlier.has(d.id)}
                        A later attempt installed this update.
                      {:else if d.state === "downloading"}
                        {formatBytes(d.received)}{d.total ? ` of ${formatBytes(d.total)}` : ""} · {formatBytes(d.speed)}/s · {eta(d)}
                      {:else if d.state === "completed"}
                        {formatBytes(d.total ?? d.received)} ·
                        {#if d.modUpdate}
                          {d.installed ? "Update installed" : needsUpdate ? "This download wasn’t installed. Check for updates in Mods." : "Installing update…"}
                        {:else}
                          {d.installed ? "Installed" : "Ready to install"}
                        {/if}
                      {:else if d.state === "failed"}
                        {#if d.interrupted}
                          <span class="text-bad">Interrupted when Firefellow closed.</span> {interruptedHint(d)}
                        {:else}
                          <span class="text-bad">{d.error ?? "Failed"}</span>
                        {/if}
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
                      <button class="btn btn-ghost h-8 px-2" aria-label="Pause {label(d)}" onclick={() => act(() => api.pauseDownload(d.id))}><Pause size={15} /></button>
                    {:else if d.state === "paused"}
                      <button class="btn btn-ghost h-8 px-2" aria-label="Resume {label(d)}" onclick={() => act(() => api.resumeDownload(d.id))}><Play size={15} /></button>
                    {:else if needsUpdate}
                      <button class="btn btn-ghost h-8 px-2" onclick={() => (app.view = "mods")}>Go to Mods</button>
                    {:else if section.key === "failed"}
                      <button class="btn btn-ghost h-8 px-2" aria-label="Retry {label(d)}" onclick={() => act(() => api.resumeDownload(d.id))}><RotateCcw size={15} /></button>
                    {/if}
                    {#if d.state === "downloading" || d.state === "queued" || d.state === "paused"}
                      <button class="btn btn-ghost h-8 px-2" aria-label="Cancel {label(d)}" onclick={() => act(() => api.cancelDownload(d.id))}><X size={15} /></button>
                    {:else}
                      <button class="btn btn-ghost h-8 px-2" aria-label="Remove {label(d)}" onclick={() => remove(d)}><Trash2 size={15} /></button>
                    {/if}
                  </div>
                </div>
                {#if d.state === "downloading" || d.state === "paused" || d.state === "queued"}
                  <div class="mt-3"><Progress label="Download progress for {label(d)}" value={d.received} total={d.total} tone={d.state === "paused" ? "mute" : "ember"} /></div>
                {/if}
              </div>
            {/each}
          </div>
        </section>
      {/each}
    {/if}
  </div>
</section>

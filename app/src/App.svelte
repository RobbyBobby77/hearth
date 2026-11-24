<script lang="ts">
  import { CircleCheck, LoaderCircle, PackagePlus, ShieldCheck, TriangleAlert } from "@lucide/svelte";
  import { onMount } from "svelte";
  import { isTauri } from "./lib/api";
  import Progress from "./lib/components/Progress.svelte";
  import Toasts from "./lib/components/Toasts.svelte";
  import TopBar from "./lib/components/TopBar.svelte";
  import { app } from "./lib/state.svelte";
  import { updates } from "./lib/updates.svelte";
  import BrowseView from "./views/BrowseView.svelte";
  import CollectionsView from "./views/CollectionsView.svelte";
  import DownloadsView from "./views/DownloadsView.svelte";
  import FomodWizard from "./views/FomodWizard.svelte";
  import GamesView from "./views/GamesView.svelte";
  import HealthPanel from "./views/HealthPanel.svelte";
  import ModsView from "./views/ModsView.svelte";
  import PluginsView from "./views/PluginsView.svelte";
  import RootPicker from "./views/RootPicker.svelte";
  import SettingsView from "./views/SettingsView.svelte";
  import Welcome from "./views/Welcome.svelte";

  let dropping = $state(false);

  onMount(() => {
    app.init().then(() => updates.start());
    if (!isTauri) return;
    let unlisten: (() => void) | undefined;
    import("@tauri-apps/api/webview").then(async ({ getCurrentWebview }) => {
      unlisten = await getCurrentWebview().onDragDropEvent((e) => {
        const t = e.payload.type;
        if (t === "enter" || t === "over") dropping = !!app.game;
        else if (t === "leave") dropping = false;
        else if (t === "drop") {
          dropping = false;
          const files = e.payload.paths.filter((p) => /\.(zip|7z|rar)$/i.test(p)
            || (app.game?.family === "baldurs_gate3" && /\.pak$/i.test(p))
            || (app.game?.family === "sims4" && /\.(package|ts4script)$/i.test(p)));
          if (app.game && files.length) {
            app.view = "mods";
            app.installFiles(files);
          } else if (app.game && e.payload.paths.length) {
            app.toast("error", "Unsupported mod file", app.game?.family === "baldurs_gate3"
              ? "Drop a .pak file or a .zip, .7z or .rar archive."
              : app.game?.family === "sims4" ? "Drop a .package or .ts4script file, or a .zip, .7z or .rar archive."
              : "Drop a .zip, .7z or .rar archive.");
          }
        }
      });
    });
    return () => unlisten?.();
  });

  // First run: no game set up yet. Only the welcome (and the Nexus connect
  // flow it can open) is shown, under a minimal top bar.
  const setup = $derived((app.state?.games.filter((g) => g.managed).length ?? 0) === 0);
  const busy = $derived(Object.values(app.progress)[0]);
</script>

<div class="flex h-full flex-col">
  <TopBar setup={!app.ready || setup} />

  {#if !app.ready}
    <div class="grid flex-1 place-items-center"><LoaderCircle class="animate-spin text-mute" /></div>
  {:else if setup && app.view !== "browse" && app.view !== "settings"}
    <Welcome />
  {:else}
    <main class="flex min-h-0 min-w-0 flex-1 flex-col bg-bg">
      {#if app.view === "browse"}<BrowseView />
      {:else if app.view === "games"}<GamesView />
      {:else if app.view === "mods"}<ModsView />
      {:else if app.view === "collections"}<CollectionsView />
      {:else if app.view === "plugins"}<PluginsView />
      {:else if app.view === "downloads"}<DownloadsView />
      {:else}<SettingsView />{/if}
    </main>
  {/if}

  <!-- Status bar (hidden on the welcome screen unless something is running) -->
  {#if !setup || busy}
  <footer class="flex h-7 shrink-0 items-center gap-4 border-t border-line-soft bg-panel px-3 text-[11.5px] text-mute">
    {#if busy}
      <span class="flex items-center gap-2 text-dim">
        <LoaderCircle size={12} class="animate-spin text-ember" />
        {busy.stage}{busy.detail ? ` · ${busy.detail}` : ""}
      </span>
      <span class="w-40"><Progress value={busy.done} total={busy.total} size="xs" /></span>
    {:else if app.deploying}
      <span class="flex items-center gap-2 text-dim"><LoaderCircle size={12} class="animate-spin text-ember" /> Deploying…</span>
    {:else if app.deployDirty}
      <span class="flex items-center gap-1.5 text-warn"><TriangleAlert size={12} /> Changes pending</span>
    {:else if app.lastDeploy}
      <span class="flex items-center gap-1.5 tabular">
        <CircleCheck size={12} class="text-ok" />
        Deployed {app.lastDeploy.files.toLocaleString()} files in {app.lastDeploy.durationMs < 1000 ? `${app.lastDeploy.durationMs} ms` : `${(app.lastDeploy.durationMs / 1000).toFixed(1)} s`}
      </span>
    {:else if app.game}
      <span>Ready</span>
    {/if}
    <span class="flex-1"></span>
    {#if app.game}
      {@const errors = app.health.filter((i) => i.severity === "error").length}
      {@const warnings = app.health.filter((i) => i.severity === "warning").length}
      <button
        class="flex items-center gap-1.5 rounded px-1.5 py-0.5 hover:bg-hover {errors ? 'text-bad' : warnings ? 'text-warn' : 'text-ok'}"
        onclick={() => (app.healthOpen = true)}
        title="Setup health"
      >
        <ShieldCheck size={12} />
        {errors ? `${errors} problem${errors > 1 ? "s" : ""}` : warnings ? `${warnings} to check` : "Healthy"}
      </button>
      <span class="max-w-[40%] truncate">{app.game.path}</span>
    {/if}
  </footer>
  {/if}
</div>

{#if dropping}
  <div class="pointer-events-none fixed inset-0 z-50 grid place-items-center bg-bg/70 backdrop-blur-[2px]">
    <div class="rounded-[18px] border-2 border-dashed border-ember px-14 py-10 text-center" style="animation: rise 120ms ease-out">
      <PackagePlus size={34} class="mx-auto text-ember" />
      <div class="mt-3 font-display text-[18px] font-semibold">Drop to install</div>
      <div class="mt-1 text-dim">into {app.game?.name}</div>
    </div>
  </div>
{/if}

<FomodWizard />
<HealthPanel />
<RootPicker />
<Toasts />

<script lang="ts">
  import { CircleCheck, FileArchive, LoaderCircle, PackagePlus, ShieldCheck, TriangleAlert } from "@lucide/svelte";
  import { onMount } from "svelte";
  import { isTauri } from "./lib/api";
  import { assistant } from "./lib/assistant.svelte";
  import Intro from "./lib/components/Intro.svelte";
  import Modal from "./lib/components/Modal.svelte";
  import Progress from "./lib/components/Progress.svelte";
  import ReportDialog from "./lib/components/ReportDialog.svelte";
  import Toasts from "./lib/components/Toasts.svelte";
  import TopBar from "./lib/components/TopBar.svelte";
  import { desktop } from "./lib/desktop.svelte";
  import { app } from "./lib/state.svelte";
  import { updates } from "./lib/updates.svelte";
  import AssistantPanel from "./views/AssistantPanel.svelte";
  import BrowseView from "./views/BrowseView.svelte";
  import CollectionsView from "./views/CollectionsView.svelte";
  import DownloadsView from "./views/DownloadsView.svelte";
  import FomodWizard from "./views/FomodWizard.svelte";
  import GamesView from "./views/GamesView.svelte";
  import HealthPanel from "./views/HealthPanel.svelte";
  import ModUpdateHistory from "./views/ModUpdateHistory.svelte";
  import ModsView from "./views/ModsView.svelte";
  import NoGame from "./views/NoGame.svelte";
  import PluginsView from "./views/PluginsView.svelte";
  import RootPicker from "./views/RootPicker.svelte";
  import IniEditor from "./views/IniEditor.svelte";
  import SavesView from "./views/SavesView.svelte";
  import SettingsView from "./views/SettingsView.svelte";
  import Welcome from "./views/Welcome.svelte";

  /** What a file held over the window would do: install, or answer Ask Hearth. */
  let dropping = $state<"install" | "ask" | null>(null);

  // Files dropped on the Ask Hearth panel are only for its own question about
  // a mod. They must never be installed into the game that happens to be open.
  function overAssistant(position: { x: number; y: number }) {
    const target = document.elementFromPoint(position.x / devicePixelRatio, position.y / devicePixelRatio);
    return !!target?.closest("[data-assistant]");
  }

  onMount(() => {
    app.init().then(() => {
      void desktop.init(!!app.state?.linux);
      updates.start();
    });
    if (!isTauri) return;
    let unlisten: (() => void) | undefined;
    import("@tauri-apps/api/webview").then(async ({ getCurrentWebview }) => {
      unlisten = await getCurrentWebview().onDragDropEvent((e) => {
        if (e.payload.type === "leave") {
          dropping = null;
          return;
        }
        const ask = overAssistant(e.payload.position);
        const card = assistant.card?.pick === "archive" && !assistant.busy ? assistant.card : null;
        if (e.payload.type !== "drop") dropping = ask ? (card ? "ask" : null) : app.game ? "install" : null;
        else if (ask) {
          dropping = null;
          const archive = e.payload.paths.find((p) => /\.(zip|7z|rar)$/i.test(p));
          if (card && archive) void assistant.approve(card, archive);
          else app.toast("info", card ? "Choose a .zip, .7z or .rar file" : "Ask Firefellow isn't waiting for a file", card ? undefined : "Drop mods on the rest of the window to install them.");
        } else {
          dropping = null;
          const files = e.payload.paths.filter((p) => /\.(zip|7z|rar)$/i.test(p)
            || (app.game?.family === "baldurs_gate3" && /\.pak$/i.test(p))
            || (app.game?.family === "sims4" && /\.(package|ts4script)$/i.test(p))
            || (app.game?.family === "oblivion_remastered" && /\.(esp|esm|bsa|pak|ucas|utoc)$/i.test(p))
            || (app.game?.family === "re_engine" && /\.(pak|lua)$/i.test(p)));
          if (app.game && files.length) {
            app.view = "mods";
            app.installFiles(files);
          } else if (app.game && e.payload.paths.length) {
            app.toast("error", "Unsupported mod file", app.game?.family === "baldurs_gate3"
              ? "Drop a .pak file or a .zip, .7z or .rar archive."
              : app.game?.family === "sims4" ? "Drop a .package or .ts4script file, or a .zip, .7z or .rar archive."
              : app.game?.family === "oblivion_remastered" ? "Drop a plugin, Unreal container, or .zip, .7z or .rar archive."
              : app.game?.family === "re_engine" ? "Drop a .pak or .lua file, or a .zip, .7z or .rar archive."
              : "Drop a .zip, .7z or .rar archive.");
          }
        }
      });
    });
    return () => unlisten?.();
  });

  // First run: no game set up yet. Only the welcome (and the Nexus connect
  // flow it can open) is shown, under a minimal top bar.
  // "Skip for now" on the welcome screen opens the full app without a game.
  const noGame = $derived((app.state?.games.filter((g) => g.managed).length ?? 0) === 0);
  const setup = $derived(noGame && !app.welcomeSkipped);
  const busy = $derived(Object.values(app.progress)[0]);
</script>

<div class="flex h-full flex-col">
  <TopBar setup={!app.ready || setup} />

  <div class="relative flex min-h-0 flex-1">
  {#if !app.ready}
    <div class="grid flex-1 place-items-center"><LoaderCircle class="animate-spin text-mute" /></div>
  {:else if setup && app.view !== "browse" && app.view !== "settings"}
    <Welcome />
  {:else}
    <main class="flex min-h-0 min-w-0 flex-1 flex-col bg-bg">
      {#if app.view === "browse"}<BrowseView />
      {:else if app.view === "games"}<GamesView />
      {:else if noGame && (app.view === "mods" || app.view === "collections" || app.view === "plugins")}<NoGame />
      {:else if app.view === "mods"}<ModsView />
      {:else if app.view === "collections"}<CollectionsView />
      {:else if app.view === "plugins"}<PluginsView />
      {:else if app.view === "downloads"}<DownloadsView />
      {:else if app.view === "saves"}<SavesView />
      {:else}<SettingsView />{/if}
    </main>
  {/if}
  <AssistantPanel />
  </div>

  <!-- Status bar (hidden on the welcome screen unless something is running) -->
  {#if !setup || busy}
  <footer class="flex h-7 shrink-0 items-center gap-4 border-t border-line-soft bg-panel px-3 text-[11.5px] text-mute">
    {#if busy}
      <span class="flex items-center gap-2 text-dim">
        <LoaderCircle size={12} class="animate-spin text-ember" />
        {busy.stage}{busy.detail ? ` · ${busy.detail}` : ""}
      </span>
      <span class="w-40"><Progress label={busy.stage} value={busy.done} total={busy.total} size="xs" /></span>
    {:else if app.deploying}
      <span class="flex items-center gap-2 text-dim"><LoaderCircle size={12} class="animate-spin text-ember" /> Deploying…</span>
    {:else if app.deployDirty}
      <span class="flex items-center gap-1.5 text-warn"><TriangleAlert size={12} /> Changes pending</span>
    {:else if app.game?.modsRemoved}
      <span class="text-warn">Mods removed from game folder. Play starts without them. Changing mods restores them.</span>
      <button class="text-ember hover:underline" onclick={() => app.deploy()}>Deploy now</button>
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
        class="flex items-center gap-1.5 rounded px-1.5 py-0.5 hover:bg-hover {errors ? 'text-bad' : warnings || !app.healthReady ? 'text-warn' : 'text-ok'}"
        onclick={() => (app.healthOpen = true)}
        aria-haspopup="dialog"
        title="Setup health"
      >
        <ShieldCheck size={12} />
        {app.healthFailed ? "Check failed" : app.checkingHealth ? "Checking…" : !app.healthReady ? "Not checked" : errors ? `${errors} problem${errors > 1 ? "s" : ""}` : warnings ? `${warnings} to check` : "Healthy"}
      </button>
      <span class="max-w-[40%] truncate">{app.game.path}</span>
    {/if}
  </footer>
  {/if}
</div>

{#if dropping}
  <div class="pointer-events-none fixed inset-0 z-50 grid place-items-center bg-bg/70 backdrop-blur-[2px]">
    <div class="rounded-[18px] border-2 border-dashed border-ember px-14 py-10 text-center" style="animation: rise 120ms ease-out">
      {#if dropping === "ask"}
        <FileArchive size={34} class="mx-auto text-ember" />
        <div class="mt-3 font-display text-[18px] font-semibold">Drop to let Ask Firefellow look inside</div>
        <div class="mt-1 text-dim">Nothing gets installed</div>
      {:else}
        <PackagePlus size={34} class="mx-auto text-ember" />
        <div class="mt-3 font-display text-[18px] font-semibold">Drop to install</div>
        <div class="mt-1 text-dim">into {app.game?.name}</div>
      {/if}
    </div>
  </div>
{/if}

<Modal open={!!app.duplicate} onclose={() => app.resolveDuplicate("cancel")} labelledby="duplicate-title" width="480px">
  {#if app.duplicate}
    {@const existing = app.duplicate.existing}
    <div class="p-5">
      <h2 id="duplicate-title" class="font-display text-[16px] font-semibold">Mod already installed</h2>
      <p class="mt-2 break-words text-dim">Replace {existing.name} {existing.version ?? ""} with {app.duplicate.name} {app.duplicate.version ?? ""} in all profiles, or keep both by installing a copy named {app.duplicate.copy}.</p>
      <div class="mt-5 flex justify-end gap-2">
        <button class="btn btn-ghost" onclick={() => app.resolveDuplicate("cancel")}>Cancel</button>
        <button class="btn btn-ghost" onclick={() => app.resolveDuplicate("copy")}>Install a copy</button>
        <button class="btn btn-primary" onclick={() => app.resolveDuplicate("replace")}>Replace</button>
      </div>
    </div>
  {/if}
</Modal>

<Modal open={app.oauthPending} onclose={() => app.cancelNexusLogin()} labelledby="nexus-oauth-title" width="420px">
  <div class="p-5">
    <h2 id="nexus-oauth-title" class="font-display text-[16px] font-semibold">Finish signing in</h2>
    <p class="mt-2 text-dim">Finish signing in in the browser, then come back to Firefellow.</p>
    <div class="mt-5 flex justify-end">
      <button class="btn btn-ghost" onclick={() => app.cancelNexusLogin()}>Cancel</button>
    </div>
  </div>
</Modal>

<Modal open={app.reauthPrompt} onclose={() => (app.reauthPrompt = false)} labelledby="nexus-reauth-title" width="420px">
  <div class="p-5">
    <h2 id="nexus-reauth-title" class="font-display text-[16px] font-semibold">Nexus Mods signed you out</h2>
    <p class="mt-2 text-dim">The login could not be refreshed. Log in again to keep downloading.</p>
    <div class="mt-5 flex justify-end gap-2">
      <button class="btn btn-ghost" onclick={() => (app.reauthPrompt = false)}>Not now</button>
      <button class="btn btn-primary" onclick={() => { app.reauthPrompt = false; app.loginWithNexus(); }}>Log in again</button>
    </div>
  </div>
</Modal>

<Modal open={app.collectionUpdate !== null} onclose={() => (app.collectionUpdate = null)} labelledby="collection-mod-update-title" width="460px">
  {#if app.collectionUpdate?.update.collection}
    {@const { name, update } = app.collectionUpdate}
    {@const collection = app.collectionUpdate.update.collection}
    <div class="p-5">
      <h2 id="collection-mod-update-title" class="font-display text-[16px] font-semibold">Update a collection mod?</h2>
      <p class="mt-2 text-dim">
        {collection.name === "a collection" ? "A collection" : collection.name} was tested with {collection.testedVersion ?? "the version selected for the collection"}.
        Updating {name} to {update.version ?? "the newer version"} may break the collection.
      </p>
      <div class="mt-5 flex justify-end gap-2">
        <button class="btn btn-ghost" onclick={() => (app.collectionUpdate = null)}>Cancel</button>
        <button class="btn btn-primary" disabled={app.modUpdateRunning} onclick={() => app.confirmCollectionUpdate()}>Update anyway</button>
      </div>
    </div>
  {/if}
</Modal>

<FomodWizard />
<HealthPanel />
<ModUpdateHistory />
<Modal open={!!app.launchWarning} onclose={() => app.answerLaunch(false)} labelledby="launch-warning" width="460px">
  <div class="p-5">
    <h2 id="launch-warning" class="font-display text-[16px] font-semibold">
      {app.game?.support === "community" ? "Check the game’s mod rules" : app.launchingGame === "mountandblade2bannerlord" ? "Single-player module order" : app.launchingGame === "reddeadredemption2" ? "Use Story Mode only" : "Check your latest save"}
    </h2>
    <p class="mt-2 max-h-[55vh] overflow-auto whitespace-pre-line break-words text-dim">{app.launchWarning}</p>
    <div class="mt-5 flex justify-end gap-2">
      <button class="btn btn-ghost" onclick={() => app.answerLaunch(false)}>Cancel</button>
      {#if app.game?.support === "community" || app.launchingGame === "mountandblade2bannerlord" || app.launchingGame === "reddeadredemption2"}
        <button class="btn btn-primary" onclick={() => app.answerLaunch(true)}>{app.launchingGame === "mountandblade2bannerlord" ? "Play single-player" : "Continue to game"}</button>
      {:else}
      <button class="btn btn-outline" onclick={() => app.answerLaunch(true)}>Play anyway</button>
      <button class="btn btn-primary" onclick={() => { app.answerLaunch(false); app.view = "saves"; }}>Review saves</button>
      {/if}
    </div>
  </div>
</Modal>
<RootPicker />
<ReportDialog />
<IniEditor />
<Toasts />

{#if app.closing}
  <div class="fixed inset-0 z-[60] grid place-items-center bg-black/40" role="alertdialog" aria-modal="true" aria-labelledby="closing-title">
    <div class="flex items-center gap-3 rounded-[12px] border border-line bg-raised px-5 py-4 shadow-[var(--shadow-pop)]">
      <LoaderCircle size={18} class="animate-spin text-mute" />
      <div>
        <div id="closing-title" class="font-medium">Finishing deployment…</div>
        <div class="text-[12.5px] text-dim">Firefellow closes when your game folder is up to date.</div>
      </div>
    </div>
  </div>
{/if}

<Intro />

<script lang="ts">
  import { api, type Readiness, type UnrealOptions } from "../lib/api";
  import { assistant } from "../lib/assistant.svelte";
  import { app } from "../lib/state.svelte";

  let { status, game, profile }: { status: Readiness; game: string; profile: number } = $props();
  let enabled = $derived(app.mods.filter((m) => m.enabled).length);
  let busy = $state(false);
  let confirm = $state(false);
  let blocked = $derived(busy || app.deploying || app.deployDirty || app.checkingHealth);
  let errors = $derived(app.health.filter((i) => i.severity === "error").length);

  async function run(action: () => Promise<void>) {
    if (blocked || app.game?.id !== game || app.game.activeProfile !== profile) return;
    busy = true;
    try {
      await app.guard("Couldn't update this setup", action);
      await app.refreshHealth();
    } finally {
      busy = false;
    }
  }

  function toggle(key: keyof UnrealOptions) {
    return run(() => api.unrealOptions(game, profile, { ...status.options, [key]: !status.options[key] }));
  }
</script>

<section aria-label="Game readiness" class="mb-4 space-y-3 rounded-xl border border-line bg-surface p-4 text-[12.5px]">
  <div>
    <h3 class="font-display text-[15px] font-semibold">Game readiness</h3>
    <p class="mt-1 text-dim">
      {enabled} enabled · {app.game?.modsRemoved ? "Mods removed" : errors ? "Fix errors before playing" : app.health.length ? "Review findings below" : "No known blockers"}
      {#if status.gameVersion} · Game {status.gameVersion}{/if}
    </p>
  </div>
  {#if status.loaders.length}
    <ul class="space-y-1">
      {#each status.loaders as loader (loader.name)}
        <li class="flex justify-between gap-2"><span>{loader.name}</span>
          <span class="text-dim">{loader.version ?? (loader.found ? "File detected" : "File not found")}</span>
        </li>
      {/each}
    </ul>
    <p class="text-mute">Only install loaders your mods require. A file check can’t confirm that a loader runs.</p>
  {/if}
  {#if !app.game?.modsRemoved && (status.canOrder || status.canActivate)}
    <details>
      <summary class="cursor-pointer font-medium">Unreal deployment options</summary>
      <p class="my-2 text-mute">Changing a setting redeploys this profile. Close the game first.</p>
      {#if status.canOrder}
        <label class="flex items-start gap-2">
          <input type="checkbox" checked={status.options.orderPaks} disabled={blocked} onchange={() => toggle("orderPaks")} />
          <span>Prefix ~mods packages by priority. Games may ignore filename order. Leave off for mods that need exact filenames.</span>
        </label>
      {/if}
      {#if status.canActivate}
        <label class="mt-2 flex items-start gap-2">
          <input type="checkbox" checked={status.options.activateScripts} disabled={blocked} onchange={() => toggle("activateScripts")} />
          <span>Activate UE4SS mods with enabled.txt. Only use scripts and DLLs you trust.</span>
        </label>
      {/if}
    </details>
  {/if}
  <div class="flex flex-wrap gap-2">
    <button class="btn btn-outline h-8" disabled={blocked} onclick={() => app.rescanHealth()}>Troubleshoot</button>
    <button class="btn btn-outline h-8" onclick={() => assistant.askAbout("Use list_health to explain why my enabled mods might not load. Check the loader files and game version. Propose available fixes for my approval.")}>Ask Firefellow about this setup</button>
    {#if app.restorable}
      <button class="btn btn-outline h-8" disabled={blocked} onclick={() => run(() => app.restoreDisabledMods())}>Restore {app.restorable} mod{app.restorable === 1 ? "" : "s"}</button>
    {:else if enabled && !app.game?.modsRemoved}
      <button class="btn btn-outline h-8" disabled={blocked} onclick={() => confirm = !confirm}>Safe mode</button>
    {/if}
  </div>
  {#if confirm && !app.restorable}
    <p>Close the game first. Firefellow will turn off the enabled mods in this profile. Manual files stay in place.
      {#if game === "mountandblade2bannerlord"}Bannerlord can still load modules enabled in its launcher, including Workshop mods.{/if}
      Avoid saving over a modded save. Return here to restore your mods.</p>
    <button class="btn btn-primary h-8" disabled={blocked} onclick={() => run(() => app.disableAllMods())}>Turn off managed mods</button>
    <button class="btn btn-ghost h-8" onclick={() => confirm = false}>Keep mods on</button>
  {/if}
  <div class="border-t border-line pt-3">
    <p class="font-medium">Local compatibility report</p>
    <p class="my-1 text-dim" role="status">
      {status.changed ? "This setup has changed since your last report." : status.report === null ? "How did the game run with this mod list?" : status.report ? "You marked this setup as working." : "You reported a problem with this setup."}
    </p>
    <button class="btn btn-outline h-8" disabled={blocked} onclick={() => run(() => api.recordCompatibility(game, profile, true))}>Works</button>
    <button class="btn btn-outline h-8" disabled={blocked} onclick={() => run(() => api.recordCompatibility(game, profile, false))}>Has problems</button>
  </div>
</section>

<script lang="ts">
  import { Folder } from "@lucide/svelte";
  import { api } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import { app } from "../lib/state.svelte";

  let chosen = $state("");
  const r = $derived(app.rootPick);
  const dirs = $derived(r ? r.tree.filter((p) => p.endsWith("/")) : []);
  const openSession = $derived(r?.session);

  // This dialog stays mounted, so forget the last archive's folder.
  $effect(() => {
    if (openSession !== undefined) chosen = "";
  });

  async function confirm() {
    if (!r) return;
    const session = r.session;
    const collection = r.collection;
    if (collection) {
      // The collection records the result on its item and deploys with its phase.
      const ok = await app.guard("Install failed", () =>
        api.collectionInstallWithRoot(collection.session, collection.key, chosen).then(() => true),
      );
      if (ok) await app.closeInstallDialog(session);
      return;
    }
    const mod = await app.guard("Install failed", () => api.installWithRoot(session, chosen));
    if (mod) await app.closeInstallDialog(session, mod);
  }

  async function cancel() {
    if (!r) return;
    const session = r.session;
    // A collection item keeps waiting, so the player can reopen the choice or skip the mod.
    if (!r.collection) await api.cancelInstall(session).catch(() => {});
    await app.closeInstallDialog(session);
  }
</script>

<Modal open={r !== null} onclose={cancel} label="Choose mod folder" width="560px">
  {#if r}
    <div class="border-b border-line p-5">
      <h2 class="font-display text-[16px] font-semibold">Which folder holds the mod?</h2>
      <p class="mt-1 text-dim">
        {#if app.game?.family === "red_engine"}
          Firefellow couldn't tell where every file in <b class="text-fg">{r.name}</b> belongs. Pick the folder whose contents belong in the {app.game.name} game folder. If none does, check the mod's installation instructions.
        {:else if app.game?.family === "oblivion_remastered"}
          Pick the folder with the plugin, Unreal pak, or loader files you want from <b class="text-fg">{r.name}</b>. Keep folders such as OBSE, UE4SS, and MagicLoader inside the selection so Firefellow knows where their files belong.
        {:else if app.game?.family === "bethesda"}
          Firefellow couldn't tell how <b class="text-fg">{r.name}</b> is laid out. Pick the folder whose contents belong in the game's Data folder.
        {:else if app.game?.family === "baldurs_gate3"}
          Pick the folder containing the .pak files you want to install, or the folder containing DWrite.dll for Script Extender.
        {:else if app.game?.id === "stardewvalley"}
          Pick the folder containing the mod’s manifest.json. If this is SMAPI itself, run its Windows installer instead.
        {:else if app.game?.id === "witcher3"}
          Pick the folder containing the mods and dlc folders, or a mod’s content folder.
        {:else if app.game?.family === "sims4"}
          Pick the folder containing the .package or .ts4script files you want in The Sims 4 Mods folder.
        {:else if app.game?.family === "kingdom_come"}
          Pick the folder that contains mod.manifest, or the Data folder that contains the .pak files. A user.cfg at the archive root installs into the game folder.
        {:else if app.game?.id === "monsterhunterworld"}
          Pick a folder containing nativePC or the complete Stracker’s Loader package. Keep alternate versions separate.
        {:else if app.game?.id === "reddeadredemption2"}
          Choose the folder containing lml, an ASI plugin or the loader files. For Lenny’s Mod Loader, pick ModLoader.
        {:else if app.game?.id === "mountandblade2bannerlord"}
          Pick the folder containing Modules or a single mod’s SubModule.xml.
        {:else if app.game?.family === "re_engine"}
          Pick the folder that contains natives, reframework, or the .pak files. dinput8.dll installs into the game folder. Fluffy presets and modinfo.ini are not installed.
        {:else if app.game?.family === "elden_ring"}
          Pick the folder that contains regulation.bin or a parts folder, the Mod Engine 2 launcher, or Seamless Co-op's ersc_launcher.exe. Firefellow keeps Seamless Co-op in the Game folder and does not replace the game's own regulation.bin.
        {:else if app.game?.family === "hogwarts_legacy"}
          Pick the folder that contains .pak, .ucas, or .utoc files, a Mods/Scripts lua tree, LogicMods, or dwmapi.dll. Asset paks go to Phoenix/Content/Paks/~mods. Blueprint logic mods with a UE4SS marker go to LogicMods. Do not replace HogwartsLegacy.exe.
        {:else}
          Firefellow couldn't tell how <b class="text-fg">{r.name}</b> is laid out. Pick the folder whose contents belong in the game's mod folder.
        {/if}
      </p>
    </div>
    <div class="max-h-[50vh] min-h-0 overflow-y-auto p-2" role="radiogroup" aria-label="Folders">
      <label class="flex cursor-pointer items-center gap-2 rounded-md px-3 py-1.5 hover:bg-hover {chosen === '' ? 'bg-hover' : ''}">
        <input type="radio" name="root" class="accent-[var(--color-ember)]" checked={chosen === ""} onchange={() => (chosen = "")} />
        <Folder size={14} class="text-mute" /> <span class="italic">(archive root)</span>
      </label>
      {#each dirs as d (d)}
        {@const depth = d.split("/").length - 2}
        <label class="flex cursor-pointer items-center gap-2 rounded-md px-3 py-1.5 hover:bg-hover {chosen === d ? 'bg-hover' : ''}" style="padding-left: {12 + depth * 18}px">
          <input type="radio" name="root" class="accent-[var(--color-ember)]" checked={chosen === d} onchange={() => (chosen = d)} />
          <Folder size={14} class="text-mute" /> <span class="truncate">{d.split("/").at(-2)}</span>
        </label>
      {/each}
    </div>
    <div class="flex justify-end gap-2 border-t border-line p-4">
      <button class="btn btn-ghost" onclick={cancel}>Cancel</button>
      <button class="btn btn-primary" onclick={confirm}>Install</button>
    </div>
  {/if}
</Modal>

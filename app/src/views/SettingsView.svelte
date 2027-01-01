<script lang="ts">
  import { ArrowDownToLine, Bug, CircleCheck, FolderSearch, KeyRound, Link2, LoaderCircle, LogOut, RefreshCw, RotateCw } from "@lucide/svelte";
  import { onMount } from "svelte";
  import { api, isTauri, type GameView } from "../lib/api";
  import { assistant } from "../lib/assistant.svelte";
  import { providerInfo } from "../lib/assistantProviders";
  import AssistantSetup from "../lib/components/AssistantSetup.svelte";
  import Modal from "../lib/components/Modal.svelte";
  import Toggle from "../lib/components/Toggle.svelte";
  import { updates } from "../lib/updates.svelte";
  import { app, initials } from "../lib/state.svelte";
  import credits from "../lib/credits.generated.json";
  import { DEFAULT_THEME, loadChoice, saveChoice, THEMES, type ThemeChoice } from "../lib/theme";
  import { introEnabled, setIntroEnabled } from "../lib/intro";
  import { desktop, type TitleBarChoice, type TitleBarMode } from "../lib/desktop.svelte";

  const titleBarLabels: Record<TitleBarMode, string> = {
    hearth: "Firefellow's title bar",
    system: "Your desktop's title bar",
    none: "No window buttons",
  };
  const titleBarHints: Record<TitleBarMode, string> = {
    hearth: "Firefellow draws the window buttons and you drag it by the top bar.",
    system: "Uses the title bar your desktop draws, so it matches your other windows.",
    none: "For tiling window managers, which place windows themselves.",
  };
  const titleBarChoices: TitleBarChoice[] = ["auto", "hearth", "system", "none"];
  const autoLabels: Record<TitleBarMode, string> = { hearth: "Firefellow's", system: "your desktop's", none: "no buttons" };

  const sourceUrl = "https://github.com/RobbyBobby77/hearth";
  const licenseUrl = `${sourceUrl}/blob/main/LICENSE.md`;

  function openCreditLink(event: MouseEvent, url: string) {
    if (!isTauri) return;
    event.preventDefault();
    void app.guard("Couldn't open link", () => api.openUrl(url));
  }

  let theme = $state<ThemeChoice>(loadChoice());
  function pickTheme(t: ThemeChoice) {
    theme = t;
    saveChoice(t);
  }

  let intro = $state(introEnabled());
  function setIntro(on: boolean) {
    intro = on;
    setIntroEnabled(on);
  }

  // One Tab stop for the theme radio group; arrow keys move and choose.
  let themeGroup = $state<HTMLElement>();
  function onThemeKey(event: KeyboardEvent) {
    const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[event.key];
    const index = THEMES.findIndex((t) => t.id === theme);
    let next: number;
    if (step !== undefined) next = (Math.max(index, 0) + step + THEMES.length) % THEMES.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = THEMES.length - 1;
    else return;
    event.preventDefault();
    pickTheme(THEMES[next].id);
    themeGroup?.querySelectorAll<HTMLElement>("[role=radio]")[next]?.focus();
  }

  let confirmDisconnect = $state(false);
  async function disconnect() {
    confirmDisconnect = false;
    const s = await app.guard("Couldn't log out", () => api.nexusLogout());
    if (s) app.state = s;
  }

  onMount(() => void assistant.refresh());

  let apiKey = $state("");
  let savingKey = $state(false);
  let detecting = $state(false);
  let purgeOpen = $state(false);

  const storeLabel = { steam: "Steam", gog: "GOG", epic: "Epic Games", xbox: "Xbox", manual: "Manual" };

  async function saveKey() {
    savingKey = true;
    const s = await app.guard("That API key didn't work", () => api.nexusSetApiKey(apiKey.trim()));
    savingKey = false;
    if (s) {
      app.state = s;
      apiKey = "";
      app.toast("ok", `Connected as ${s.nexus?.name}`);
    }
  }

  async function detect() {
    detecting = true;
    const s = await app.guard("Detection failed", () => api.detectGames());
    detecting = false;
    if (s) app.state = s;
  }

  async function browse(g: GameView) {
    if (!isTauri) return app.manageGame(g.id, "C:\\Games\\" + g.name);
    const { open } = await import("@tauri-apps/plugin-dialog");
    const dir = await open({ directory: true, title: `Where is ${g.name} installed?` });
    if (typeof dir === "string") await app.manageGame(g.id, dir);
  }

  async function setAutomaticChecks(on: boolean) {
    const s = await app.guard("Couldn't save that setting", () => api.setAutomaticChecks(on));
    if (s) app.state = s;
  }

  async function registerNxm() {
    const s = await app.guard("Couldn't register link handler", () => api.registerNxm());
    if (s) {
      app.state = s;
      app.toast("ok", "Firefellow now handles Nexus Mods download buttons");
    }
  }
</script>

<section class="flex min-h-0 flex-1 flex-col overflow-y-auto">
  <header class="px-6 pt-5 pb-4">
    <h1 class="font-display text-[22px] leading-tight font-semibold">Settings</h1>
  </header>

  <div class="flex max-w-3xl flex-col gap-5 px-6 pb-8">
    <!-- Appearance -->
    <section class="rounded-[12px] border border-line bg-surface p-5" aria-labelledby="s-look">
      <div class="flex items-center">
        <h2 id="s-look" class="flex-1 font-display text-[15px] font-semibold">Appearance</h2>
        <label class="flex cursor-pointer items-center gap-2 text-[12.5px] text-dim">
          <input type="checkbox" class="h-4 w-4 accent-[var(--color-ember)]" title={app.state?.linux ? "Follows your desktop's light or dark mode and its accent colour" : undefined} checked={theme === "system"} onchange={(e) => pickTheme(e.currentTarget.checked ? "system" : DEFAULT_THEME)} />
          {app.state?.linux ? "Match my desktop" : "Match Windows light/dark"}
        </label>
      </div>
      <!-- svelte-ignore a11y_interactive_supports_focus (Its radios take focus; the group handles their arrow keys.) -->
      <div class="mt-4 grid grid-cols-4 gap-3" role="radiogroup" aria-label="Theme" bind:this={themeGroup} onkeydown={onThemeKey}>
        {#each THEMES as t, i (t.id)}
          {@const on = theme === t.id}
          <button
            role="radio"
            aria-checked={on}
            tabindex={on || (i === 0 && !THEMES.some((x) => x.id === theme)) ? 0 : -1}
            disabled={theme === "system"}
            class="group overflow-hidden rounded-[10px] border text-left transition-colors disabled:opacity-50
              {on ? 'border-ember ring-1 ring-ember' : 'border-line hover:border-mute/50'}"
            onclick={() => pickTheme(t.id)}
          >
            <!-- Miniature of the app in this theme -->
            <div class="flex h-14 gap-1.5 p-2" style="background: {t.swatch[0]}">
              <div class="w-5 rounded" style="background: {t.swatch[1]}"></div>
              <div class="flex flex-1 flex-col gap-1.5 rounded p-1.5" style="background: {t.swatch[1]}">
                <div class="h-1.5 w-3/4 rounded-full opacity-60" style="background: {t.swatch[3]}"></div>
                <div class="h-1.5 w-1/2 rounded-full opacity-35" style="background: {t.swatch[3]}"></div>
                <div class="mt-auto h-2.5 w-8 rounded-sm" style="background: {t.swatch[2]}"></div>
              </div>
            </div>
            <div class="px-3 py-2">
              <div class="flex items-center gap-1.5 text-[13px] font-medium">
                {t.name}
                {#if on}<CircleCheck size={13} class="text-ember" />{/if}
              </div>
              <div class="text-[11.5px] text-mute">{t.description}</div>
            </div>
          </button>
        {/each}
      </div>

      <div class="mt-5 flex items-center gap-3 border-t border-line-soft pt-4">
        <div class="min-w-0 flex-1">
          <div class="font-medium">Play the intro when Firefellow opens</div>
          <div class="text-[12.5px] text-mute">Shows the animated Firefellow logo for about three seconds. Click or press any key to skip it. It doesn't play when {app.state?.linux ? "your desktop has animations turned off" : "animation effects are off in Windows"}.</div>
        </div>
        <Toggle checked={intro} label="Play the intro when Firefellow opens" onchange={setIntro} />
      </div>

      {#if desktop.linux}
        <!-- Window chrome on Linux: tiling managers and KDE want different things. -->
        <div class="mt-5 border-t border-line-soft pt-4">
          <h3 id="s-titlebar" class="text-[13px] font-medium">Title bar</h3>
          <div class="mt-2 flex flex-wrap gap-2" role="radiogroup" aria-labelledby="s-titlebar">
            {#each titleBarChoices as c (c)}
              {@const on = desktop.titleBarChoice === c}
              <button
                role="radio"
                aria-checked={on}
                class="rounded-lg border px-3 py-1.5 text-[12.5px] transition-colors {on ? 'border-ember bg-ember-lo text-fg' : 'border-line text-dim hover:border-mute/50 hover:text-fg'}"
                onclick={() => desktop.setTitleBar(c)}
              >
                {c === "auto" ? `Automatic (${autoLabels[desktop.autoTitleBar]})` : titleBarLabels[c]}
              </button>
            {/each}
          </div>
          <p class="mt-2 text-[12px] text-mute">
            {titleBarHints[desktop.titleBar]}
            {#if desktop.titleBarChoice === "auto" && desktop.appearance.tiling}Firefellow found a tiling window manager.{/if}
          </p>
        </div>
      {/if}
    </section>

    <!-- Nexus account -->
    <section class="rounded-[12px] border border-line bg-surface p-5" aria-labelledby="s-nexus">
      <h2 id="s-nexus" class="font-display text-[15px] font-semibold">Nexus Mods</h2>
      {#if app.state?.nexus}
        <div class="mt-3 flex items-center gap-3">
          <CircleCheck size={18} class="text-ok" />
          <div class="flex-1">
            Connected as <b>{app.state.nexus.name}</b>
            <span class="ml-1 rounded px-1.5 py-px text-[11px] font-semibold {app.state.nexus.isPremium ? 'bg-ember-lo text-ember' : 'bg-raised text-dim'}">
              {app.state.nexus.isPremium ? "Premium" : "Free"}
            </span>
          </div>
          <button class="btn btn-ghost" onclick={() => (confirmDisconnect = true)}>
            <LogOut size={14} /> Disconnect
          </button>
        </div>
      {:else if app.state?.nexusOauth}
        <p class="mt-1 text-dim">Log in with Nexus Mods, or use a personal API key.</p>
        <div class="mt-3 flex flex-wrap gap-2">
          <button class="btn btn-primary" onclick={() => app.loginWithNexus()}>Log in with Nexus Mods</button>
          <button class="btn btn-outline" onclick={() => app.connectNexus()}>Use an API key instead</button>
        </div>
      {:else}
        <p class="mt-1 text-dim">Connect your account to download mods and collections. It takes two clicks: Firefellow opens your key page and walks you through it.</p>
        <button class="btn btn-primary mt-3" onclick={() => app.connectNexus()}>
          <KeyRound size={15} /> Connect Nexus Mods
        </button>
        <details class="mt-3 text-[12.5px]">
          <summary class="cursor-pointer text-mute hover:text-fg">I already have my API key</summary>
          <form class="mt-2 flex gap-2" onsubmit={(e) => { e.preventDefault(); saveKey(); }}>
            <input class="field w-full font-mono text-[12px]" type="password" placeholder="Paste API key" bind:value={apiKey} aria-label="Nexus Mods API key" autocomplete="off" />
            <button class="btn btn-outline" disabled={!apiKey.trim() || savingKey}>Connect</button>
          </form>
        </details>
      {/if}

      <div class="mt-4 flex items-center gap-3 border-t border-line-soft pt-4">
        <Link2 size={16} class="text-mute" />
        <div class="flex-1">
          <div class="font-medium">Mod Manager Download links</div>
          <div class="text-[12.5px] text-mute">{app.state?.nxmRegistered ? "Firefellow opens nxm:// links from your browser." : "Another app (or none) handles nxm:// links right now."}</div>
        </div>
        {#if !app.state?.nxmRegistered}
          <button class="btn btn-outline" onclick={registerNxm}>Use Firefellow</button>
        {:else}
          <span class="text-[12.5px] text-ok">Active</span>
        {/if}
      </div>

      <div class="mt-4 flex items-center gap-3 border-t border-line-soft pt-4">
        <RefreshCw size={16} class="text-mute" />
        <div class="min-w-0 flex-1">
          <div class="font-medium">Check for mod updates automatically</div>
          <div class="text-[12.5px] text-mute">When Firefellow opens, it asks Nexus Mods for new versions of your mods (at most every six hours) and fills in missing categories. When this is off, Firefellow contacts Nexus Mods only for things you do, like installing a mod or clicking Check for updates.</div>
        </div>
        <Toggle checked={app.state?.automaticChecks ?? true} label="Check for mod updates automatically" onchange={setAutomaticChecks} />
      </div>
    </section>

    <!-- Ask Firefellow -->
    <section class="rounded-[12px] border border-line bg-surface p-5" aria-labelledby="s-ask">
      <div class="flex items-center gap-3">
        <h2 id="s-ask" class="font-display text-[15px] font-semibold">Ask Firefellow</h2>
        {#if assistant.status.ready && assistant.status.provider}
          <span class="flex min-w-0 items-center gap-1.5 text-[12.5px] text-dim"><CircleCheck size={14} class="shrink-0 text-ok" /> <span class="truncate">{providerInfo(assistant.status.provider).label} · {assistant.status.model?.name}</span></span>
          <button class="btn btn-ghost ml-auto h-8" onclick={() => assistant.setOpen(true)}>Open chat</button>
        {/if}
      </div>
      <p class="mt-1 mb-4 text-dim">An AI helper that explains crashes and warnings, and can set up games Firefellow doesn't know. It asks before it changes anything.</p>
      <AssistantSetup />
    </section>

    <!-- Games -->
    <section class="rounded-[12px] border border-line bg-surface p-5" aria-labelledby="s-games">
      <div class="flex items-center">
        <h2 id="s-games" class="flex-1 font-display text-[15px] font-semibold">Games</h2>
        <button class="btn btn-ghost" disabled={detecting} onclick={detect}>
          <RefreshCw size={14} class={detecting ? "animate-spin" : ""} /> Scan again
        </button>
      </div>
      <div class="mt-3 flex flex-col divide-y divide-line-soft">
        {#each app.state?.games ?? [] as g (g.id)}
          <div class="flex items-center gap-3 py-3">
            <div class="grid h-9 w-9 shrink-0 place-items-center rounded-lg font-display text-[12px] font-bold {g.managed ? 'bg-ember-lo text-ember' : 'bg-raised text-mute'}">
              {initials(g.name)}
            </div>
            <div class="min-w-0 flex-1">
              <div class="font-medium">{g.name}</div>
              <div class="truncate text-[12px] text-mute" title={g.path ?? g.detected[0]?.path}>
                {#if g.managed}
                  {g.store ? storeLabel[g.store] : ""} · {g.path}
                {:else if g.detected.length}
                  Found on {storeLabel[g.detected[0].store]} · {g.detected[0].path}
                {:else}
                  Not found
                {/if}
              </div>
            </div>
            {#if g.managed}
              <span class="text-[12.5px] text-ok">Managed</span>
            {:else if g.detected.length}
              <button class="btn btn-primary" onclick={() => app.manageGame(g.id, g.detected[0].path)}>Manage</button>
              <button class="btn btn-ghost px-2" aria-label="Choose folder for {g.name}" onclick={() => browse(g)}><FolderSearch size={15} /></button>
            {:else}
              <button class="btn btn-outline" onclick={() => browse(g)}><FolderSearch size={14} /> Locate<span class="sr-only">{` ${g.name}`}</span>…</button>
            {/if}
          </div>
        {/each}
      </div>
    </section>

    <!-- Deployment -->
    {#if app.game}
      <section class="rounded-[12px] border border-line bg-surface p-5" aria-labelledby="s-deploy">
        <h2 id="s-deploy" class="font-display text-[15px] font-semibold">Deployment · {app.game.name}</h2>
        <p class="mt-1 text-dim">
          Mods are kept in <span class="font-mono text-[12px] text-fg">{app.game.stagingDir}</span> and hard-linked into the game, so they take no extra disk space and your game folder stays clean.
        </p>
        <div class="mt-4 flex gap-2">
          <button class="btn btn-outline" disabled={app.deploying} onclick={() => app.deploy()}>Deploy now</button>
          <button class="btn btn-ghost text-bad hover:bg-bad-lo hover:text-bad" onclick={() => (purgeOpen = true)}>Remove all mods from game folder</button>
        </div>
        {#if app.game.managesInis}
          {@const profile = app.game.profiles.find((item) => item.id === app.game?.activeProfile)}
          {#if profile}
            <div class="mt-4 flex items-center gap-3 border-t border-line-soft pt-4">
              <div class="min-w-0 flex-1">
                <div class="font-medium">Use separate game settings for this profile</div>
                <div class="text-[12.5px] text-mute">Swaps this profile's INI files in when you switch to it or press Play, and puts the shared files back when you turn this off.</div>
              </div>
              <Toggle checked={profile.separateSettings} label="Use separate game settings for this profile" onchange={(value) => app.setSeparateSettings(value)} />
            </div>
            {#if app.game.managesLocalSaves}
              <div class="mt-4 flex items-center gap-3">
                <div class="min-w-0 flex-1">
                  <div class="font-medium">Keep this profile's saves in their own folder</div>
                  <div class="text-[12.5px] text-mute">Writes SLocalSavePath so this playthrough doesn't share the game's Saves folder.</div>
                </div>
                <Toggle checked={profile.localSaves} label="Keep this profile's saves in their own folder" onchange={(value) => app.setLocalSaves(value)} />
              </div>
            {/if}
            <button class="btn btn-outline mt-4" onclick={() => app.openIniEditor(app.game?.id ?? "")}>Edit INI files…</button>
          {/if}
        {/if}
      </section>
    {/if}

    <!-- Updates -->
    <section class="rounded-[12px] border border-line bg-surface p-5" aria-labelledby="s-updates">
      <div class="flex items-center gap-3">
        <h2 id="s-updates" class="flex-1 font-display text-[15px] font-semibold">Updates</h2>
        <span class="text-[12px] text-mute tabular">Firefellow {app.state?.version}</span>
      </div>
      <div class="mt-3 flex items-center gap-3">
        <div class="min-w-0 flex-1 text-dim">
          {#if updates.stage === "checking"}
            Checking for a new version…
          {:else if updates.stage === "downloading"}
            Downloading Firefellow {updates.version}{updates.total ? ` · ${Math.round((updates.received / updates.total) * 100)}%` : "…"}
          {:else if updates.stage === "ready" || updates.stage === "installing"}
            <span class="text-fg">Firefellow {updates.version} is ready.</span> It installs in a few seconds and Firefellow reopens by itself.
          {:else if updates.stage === "error"}
            Couldn't reach the update server{updates.lastChecked ? "" : " yet"}. Firefellow will try again later.
          {:else if updates.lastChecked}
            You're up to date. Last checked {updates.lastChecked.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}.
          {:else}
            Firefellow checks for new versions by itself and gets them ready in the background.
          {/if}
        </div>
        {#if updates.stage === "ready" || updates.stage === "installing"}
          <button class="btn btn-primary shrink-0" disabled={updates.stage === "installing"} onclick={() => updates.install()}>
            {#if updates.stage === "installing"}<LoaderCircle size={15} class="animate-spin" /> Restarting…{:else}<RotateCw size={15} /> Restart to update{/if}
          </button>
        {:else}
          <button class="btn btn-outline shrink-0" disabled={updates.stage === "checking" || updates.stage === "downloading"} onclick={() => updates.check(true)}>
            {#if updates.stage === "checking" || updates.stage === "downloading"}<LoaderCircle size={15} class="animate-spin" />{:else}<ArrowDownToLine size={15} />{/if}
            Check for updates
          </button>
        {/if}
      </div>
      <div class="mt-4 flex items-center gap-3 border-t border-line-soft pt-4">
        <div class="min-w-0 flex-1">
          <div class="font-medium">Get updates automatically</div>
          <div class="text-[12.5px] text-mute">Downloads new versions in the background. Nothing installs until you click Restart.</div>
        </div>
        <Toggle checked={updates.auto} label="Get updates automatically" onchange={(v) => updates.setAuto(v)} />
      </div>
    </section>

    <!-- Help -->
    <section class="rounded-[12px] border border-line bg-surface p-5" aria-labelledby="s-help">
      <h2 id="s-help" class="font-display text-[15px] font-semibold">Help</h2>
      <p class="mt-1 text-dim">
        If something goes wrong, save a report and send it to the developer. It takes two clicks.
      </p>
      <button class="btn btn-outline mt-3" disabled={app.reportBusy} onclick={() => app.openReport()}>
        {#if app.reportBusy}<LoaderCircle size={15} class="animate-spin" />{:else}<Bug size={15} />{/if}
        Report a problem
      </button>
    </section>

    <section class="rounded-[12px] border border-line bg-surface p-5" aria-labelledby="s-about">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <h2 id="s-about" class="font-display text-[15px] font-semibold">About &amp; credits</h2>
        {#if app.state?.version}
          <span class="text-[12px] text-mute tabular">Firefellow {app.state.version}</span>
        {/if}
      </div>
      <p class="mt-2 text-dim">
        Firefellow is free software under the GNU General Public License v3.0 or later (GPL-3.0-or-later).
        <a href={sourceUrl} target="_blank" rel="noopener noreferrer" class="text-ember underline"
          onclick={(event) => openCreditLink(event, sourceUrl)}>Get the source code on GitHub</a>.
      </p>
      <p class="mt-2 text-dim">
        Firefellow works with Nexus Mods and Vortex collections. Firefellow is not affiliated with or endorsed by Nexus Mods or the Vortex team.
      </p>
      <h3 class="mt-4 font-medium">Use at your own risk</h3>
      <p class="mt-1 text-dim">
        Mods can get you banned from online games. Check a game's rules before you play online with mods installed. Firefellow warns you about some games, but it can't check every game's rules. Firefellow's developers aren't responsible for any ban, whether it comes from a game, a platform such as Steam, or Nexus Mods.
      </p>
      <p class="mt-2 text-dim">
        Firefellow comes with no warranty. As far as the law allows, its developers aren't responsible for any damage, such as lost saves or a broken game. The full terms are in sections 15 and 16 of the
        <a href={licenseUrl} target="_blank" rel="noopener noreferrer" class="text-ember underline"
          onclick={(event) => openCreditLink(event, licenseUrl)}>GNU GPL v3</a>.
      </p>
      <details class="mt-4 border-t border-line-soft pt-3">
        <summary class="cursor-pointer font-medium">Third-party credits</summary>
        {#each credits as group (group.title)}
          <h3 class="mt-3 font-medium">{group.title}</h3>
          <ul class="mt-1 list-disc space-y-1 pl-5 text-dim">
            {#each group.entries as credit (credit.url)}
              <li>
                <a href={credit.url} target="_blank" rel="noopener noreferrer" class="text-ember underline"
                  onclick={(event) => openCreditLink(event, credit.url)}>{credit.name}</a> · {credit.license}
              </li>
            {/each}
          </ul>
        {/each}
      </details>
    </section>
  </div>
</section>

<Modal open={confirmDisconnect} onclose={() => (confirmDisconnect = false)} labelledby="disconnect-title" width="440px">
  {#if confirmDisconnect}
    <div class="p-5">
      <h2 id="disconnect-title" class="font-display text-[16px] font-semibold">Disconnect from Nexus Mods?</h2>
      <p class="mt-2 text-dim">
        Firefellow forgets your sign-in. Your mods and downloads stay, but new downloads, collection installs and update checks need you to connect again.
      </p>
      <div class="mt-5 flex justify-end gap-2">
        <!-- svelte-ignore a11y_autofocus (Start on the safe action in the confirmation dialog.) -->
        <button class="btn btn-ghost" autofocus onclick={() => (confirmDisconnect = false)}>Cancel</button>
        <button class="btn btn-primary" onclick={disconnect}><LogOut size={14} /> Disconnect</button>
      </div>
    </div>
  {/if}
</Modal>

<Modal open={purgeOpen} onclose={() => (purgeOpen = false)} label="Purge deployment" width="460px">
  <div class="p-5">
    <h2 class="font-display text-[16px] font-semibold">Remove all mods from the game folder?</h2>
    <p class="mt-2 text-dim">Firefellow removes every file it deployed and restores any original game files it replaced. Your installed mods stay in Firefellow; deploy again to put them back.</p>
    <div class="mt-5 flex justify-end gap-2">
      <button class="btn btn-ghost" onclick={() => (purgeOpen = false)}>Cancel</button>
      <button class="btn bg-bad text-white hover:brightness-110" onclick={async () => { purgeOpen = false; if (await app.purge()) app.toast("ok", "Game folder restored"); }}>Remove</button>
    </div>
  </div>
</Modal>

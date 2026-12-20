// In-browser stand-in for the Rust backend, used only when the UI runs outside
// Tauri (design work, previews). Never bundled into the app's hot path: api.ts
// imports it lazily.

import type {
  AppState,
  AssistantMessage,
  SetupInput,
  AuthoredCollectionView,
  SaveCollectionInput,
  CategoryView,
  CollectionProgress,
  DownloadView,
  FomodView,
  GameOverview,
  GameView,
  IniFileView,
  InstallOutcome,
  InstalledCollection,
  SaveGapView,
  ModUpdate,
  ModUpdateItem,
  ModUpdateRun,
  ReportPreview,
  ModConflictGroup,
  ModView,
  PluginView,
  SaveView,
  Selections,
} from "./api";

const listeners = new Map<string, Set<(p: unknown) => void>>();

const pausedCollection: CollectionProgress = {
  session: "mock-paused",
  name: "Nordic Essentials",
  phase: 1,
  phases: 3,
  stage: "paused",
  error: null,
  limitedUntil: null,
  items: Array.from({ length: 426 }, (_, i) => ({
    key: `paused-${i}`,
    name: ["Unofficial Skyrim Special Edition Patch", "SkyUI", "SSE Engine Fixes", "Address Library", "Nordic UI", "Cathedral Weathers"][i]
      ?? `Collection mod ${i + 1}`,
    state: i < 212 ? "installed" : "pending",
    received: 0,
    total: null,
    error: null,
    url: null,
    needsRoot: false,
    needsClick: false,
  })),
};

function emit(event: string, payload: unknown) {
  listeners.get(event)?.forEach((cb) => cb(payload));
}

export function mockListen(event: string, cb: (p: unknown) => void) {
  if (!listeners.has(event)) listeners.set(event, new Set());
  listeners.get(event)!.add(cb);
  return () => listeners.get(event)!.delete(cb);
}

const state: AppState = {
  version: "0.1.0-dev",
  activeGame: "skyrimse",
  nxmRegistered: true,
  nexusOauth: false,
  linux: false,
  automaticChecks: true,
  nexus: { name: "Dovahkiin", userId: 1, isPremium: false, avatar: null, profileUrl: null },
  games: [
    {
      id: "skyrimse",
      name: "Skyrim Special Edition",
      nexusDomain: "skyrimspecialedition",
      family: "bethesda", support: "full",
      managed: true,
      path: "D:\\SteamLibrary\\steamapps\\common\\Skyrim Special Edition",
      store: "steam",
      detected: [{ path: "D:\\SteamLibrary\\steamapps\\common\\Skyrim Special Edition", store: "steam" }],
      profiles: [
        { id: 1, name: "Default", enabledMods: 0, separateSettings: false, localSaves: false },
        { id: 2, name: "Survival playthrough", enabledMods: 0, separateSettings: false, localSaves: false },
      ],
      activeProfile: 1,
      hasScriptExtender: true,
      scriptExtenderName: "SKSE",
      stagingDir: "D:\\Hearth\\mods\\skyrimse",
      steamAppId: 489830,
      managesInis: true,
      managesLocalSaves: true,
    },
    {
      id: "fallout4",
      name: "Fallout 4",
      nexusDomain: "fallout4",
      family: "bethesda", support: "full",
      managed: false,
      path: null,
      store: null,
      detected: [{ path: "C:\\GOG Games\\Fallout 4 GOTY", store: "gog" }],
      profiles: [],
      activeProfile: null,
      hasScriptExtender: false,
      scriptExtenderName: "F4SE",
      stagingDir: null,
      steamAppId: 377160,
      managesInis: true,
      managesLocalSaves: true,
    },
    {
      id: "cyberpunk2077",
      name: "Cyberpunk 2077",
      nexusDomain: "cyberpunk2077",
      family: "red_engine", support: "full",
      managed: false,
      path: null,
      store: null,
      detected: [{ path: "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Cyberpunk 2077", store: "steam" }],
      profiles: [],
      activeProfile: null,
      hasScriptExtender: false,
      scriptExtenderName: null,
      stagingDir: null,
      steamAppId: 1091500,
      managesInis: false,
      managesLocalSaves: false,
    },
    {
      id: "kingdomcomedeliverance2",
      name: "Kingdom Come: Deliverance II",
      nexusDomain: "kingdomcomedeliverance2",
      family: "kingdom_come", support: "full",
      managed: false,
      path: null,
      store: null,
      detected: [{ path: "C:\\Program Files (x86)\\Steam\\steamapps\\common\\KingdomComeDeliverance2", store: "steam" }],
      profiles: [],
      activeProfile: null,
      hasScriptExtender: false,
      scriptExtenderName: null,
      stagingDir: null,
      steamAppId: 1771300,
      managesInis: false,
      managesLocalSaves: false,
    },
    {
      id: "monsterhunterwilds",
      name: "Monster Hunter Wilds",
      nexusDomain: "monsterhunterwilds",
      family: "re_engine", support: "full",
      managed: false,
      path: null,
      store: null,
      detected: [{ path: "C:\\Program Files (x86)\\Steam\\steamapps\\common\\MonsterHunterWilds", store: "steam" }],
      profiles: [],
      activeProfile: null,
      hasScriptExtender: false,
      scriptExtenderName: null,
      stagingDir: null,
      steamAppId: 2246340,
      managesInis: false,
      managesLocalSaves: false,
    },
    {
      id: "eldenring",
      name: "Elden Ring",
      nexusDomain: "eldenring",
      family: "elden_ring", support: "full",
      managed: false,
      path: null,
      store: null,
      detected: [{ path: "C:\\Program Files (x86)\\Steam\\steamapps\\common\\ELDEN RING", store: "steam" }],
      profiles: [],
      activeProfile: null,
      hasScriptExtender: false,
      scriptExtenderName: null,
      stagingDir: null,
      steamAppId: 1245620,
      managesInis: false,
      managesLocalSaves: false,
    },
    {
      id: "hogwartslegacy",
      name: "Hogwarts Legacy",
      nexusDomain: "hogwartslegacy",
      family: "hogwarts_legacy", support: "full",
      managed: false,
      path: null,
      store: null,
      detected: [{ path: "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Hogwarts Legacy", store: "steam" }],
      profiles: [],
      activeProfile: null,
      hasScriptExtender: false,
      scriptExtenderName: null,
      stagingDir: null,
      steamAppId: 990080,
      managesInis: false,
      managesLocalSaves: false,
    },
    {
      id: "oblivionremastered",
      name: "The Elder Scrolls IV: Oblivion Remastered",
      nexusDomain: "oblivionremastered",
      family: "oblivion_remastered", support: "full",
      managed: false,
      path: null,
      store: null,
      detected: [],
      profiles: [],
      activeProfile: null,
      hasScriptExtender: false,
      scriptExtenderName: "OBSE64",
      stagingDir: null,
      steamAppId: 2623190,
      managesInis: true,
      managesLocalSaves: false,
    },
    {
      id: "falloutnv",
      name: "Fallout: New Vegas",
      nexusDomain: "newvegas",
      family: "bethesda", support: "full",
      managed: false,
      path: null,
      store: null,
      detected: [],
      profiles: [],
      activeProfile: null,
      hasScriptExtender: false,
      scriptExtenderName: "NVSE",
      stagingDir: null,
      steamAppId: 22380,
      managesInis: true,
      managesLocalSaves: true,
    },
  ],
};

const lastDeploy = new Map([["skyrimse", Math.floor(Date.now() / 1000) - 7200]]);

const previewGame = (globalThis as { __HEARTH_GAME?: string }).__HEARTH_GAME;
if (previewGame) {
  const chosen = state.games.find((game) => game.id === previewGame);
  if (chosen) {
    const found = chosen.detected[0];
    Object.assign(chosen, {
      managed: true,
      path: found?.path ?? "D:\\Games\\Example",
      store: found?.store ?? "steam",
      profiles: [{ id: 1, name: "Default", enabledMods: 0, separateSettings: false, localSaves: false }],
      activeProfile: 1,
      stagingDir: `D:\\Hearth\\mods\\${chosen.id}`,
    });
    state.activeGame = chosen.id;
  }
}

if ((globalThis as { __HEARTH_VIEW?: string }).__HEARTH_VIEW === "games") {
  const fallout = state.games.find((game) => game.id === "fallout4")!;
  Object.assign(fallout, {
    managed: true, ...fallout.detected[0], profiles: [{ id: 3, name: "Default", enabledMods: 0, separateSettings: false, localSaves: false }],
    activeProfile: 3, stagingDir: "D:\\Hearth\\mods\\fallout4",
  });
  state.games.push({
    id: "stardewvalley", name: "Stardew Valley", nexusDomain: "stardewvalley",
    family: "generic", support: "full", managed: false, path: null, store: null,
    detected: [{ path: "D:\\XboxGames\\Stardew Valley\\Content", store: "xbox" }],
    profiles: [], activeProfile: null, hasScriptExtender: false, scriptExtenderName: "SMAPI",
    stagingDir: null, steamAppId: 413150, managesInis: false, managesLocalSaves: false,
  });
}

// Design previews of the first-run screen: nothing managed yet.
if ((globalThis as { __HEARTH_FIRST_RUN?: boolean }).__HEARTH_FIRST_RUN) {
  // Optionally pretend only some games were found on this PC.
  const only = (globalThis as { __HEARTH_ONLY?: string[] }).__HEARTH_ONLY;
  for (const g of state.games) {
    g.managed = false;
    if (only && !only.includes(g.id)) g.detected = [];
  }
  state.activeGame = null;
  state.nexus = null;
}

const names: [string, string, string, number, number][] = [
  ["SKSE64", "Ian Patterson", "2.2.6", 0, 0],
  ["Address Library for SKSE Plugins", "meh321", "11", 0, 0],
  ["SkyUI", "SkyUI Team", "5.2SE", 0, 2],
  ["Unofficial Skyrim Special Edition Patch", "Arthmoor", "4.3.2", 0, 41],
  ["Skyrim 2020 Parallax by Pfuscher", "Pfuscher", "1.0", 312, 0],
  ["Majestic Mountains", "Mathy79", "2.32", 0, 18],
  ["Static Mesh Improvement Mod - SMIM", "Brumbek", "2.08", 140, 0],
  ["Immersive Armors", "hothtrooper44", "8.1", 0, 0],
  ["Cutting Room Floor", "Arthmoor", "3.1.9", 6, 0],
  ["Alternate Start - Live Another Life", "Arthmoor", "4.2.3", 0, 0],
  ["Enhanced Lights and FX", "anamorfus", "1.3", 12, 3],
  ["Engine Fixes", "aers", "6.2.0", 0, 0],
  ["powerofthree's Papyrus Extender", "powerofthree", "5.6.1", 0, 0],
  ["RaceMenu", "expired6978", "0-4-19-16", 0, 0],
  ["Lux", "Pinkfluf", "1.6", 88, 0],
];

let authored: AuthoredCollectionView[] = [];

const categories: CategoryView[] = [
  { id: 1, name: "Utilities", kind: "nexus", nexusId: 39, renamed: false },
  { id: 2, name: "User Interface", kind: "nexus", nexusId: 42, renamed: false },
  { id: 3, name: "Armour", kind: "nexus", nexusId: 29, renamed: false },
  { id: 4, name: "Visuals", kind: "nexus", nexusId: 78, renamed: false },
  { id: 5, name: "Bug Fixes", kind: "nexus", nexusId: 54, renamed: false },
  { id: 6, name: "Gameplay", kind: "nexus", nexusId: 60, renamed: false },
  { id: 7, name: "Uncategorized", kind: "uncategorized", nexusId: null, renamed: false },
];

const mods: ModView[] = names.map(([name, author, version, overwrites, overwrittenBy], i) => ({
  id: i + 1,
  game: "skyrimse",
  name,
  author,
  version,
  enabled: i !== 7,
  priority: i,
  target: i === 0 ? "game_root" : "mod_dir",
  installedAt: 1_763_000_000 - i * 86_400,
  nexus: { domain: "skyrimspecialedition", modId: 30000 + i, fileId: 40000 + i },
  fileCount: 12 + ((i * 97) % 900),
  sizeBytes: (2 + ((i * 131) % 700)) * 1_048_576,
  overwrites,
  overwrittenBy,
  categoryId: categories[i % 6].id,
  categoryName: categories[i % 6].name,
  categoryPending: false,
}));

// Installed collections: mods each one installed, and mods it reused.
const mockCollections = [
  { key: "skyrim-essentials", name: "Skyrim Essentials", revision: 4, latestRevision: 5, owned: [2, 3, 4, 6, 7, 8], reused: [1], missing: 1 },
  { key: "lux-lighting", name: "Lux Lighting", revision: 2, latestRevision: 2, owned: [15, 16], reused: [4], missing: 0 },
];

function installedCollections(): InstalledCollection[] {
  if (state.activeGame !== "skyrimse") return [];
  const byId = new Map(mods.map((m) => [m.id, m]));
  const users = (id: number, key: string) => mockCollections.find((c) => c.key !== key && (c.owned.includes(id) || c.reused.includes(id)));
  return mockCollections.flatMap((c) => {
    const modIds = [...c.owned, ...c.reused].filter((id) => byId.has(id)).sort((a, b) => a - b);
    if (!modIds.length) return [];
    const keep = modIds.flatMap((id) => {
      const other = users(id, c.key);
      if (other) return [{ modId: id, name: byId.get(id)!.name, reason: `Also in ${other.name}` }];
      return c.owned.includes(id) ? [] : [{ modId: id, name: byId.get(id)!.name, reason: "Installed separately" }];
    });
    return [{
      key: c.key,
      slug: c.key,
      name: c.name,
      revision: c.revision,
      latestRevision: c.latestRevision,
      updateAvailable: c.latestRevision > c.revision,
      installing: false,
      onNexus: true,
      modIds,
      enabled: modIds.filter((id) => byId.get(id)!.enabled).length,
      missing: c.missing,
      remove: modIds.filter((id) => !keep.some((k) => k.modId === id)),
      keep,
    }];
  });
}

let modUpdates: ModUpdate[] = [
  { modId: 2, game: "skyrimse", fileId: 41001, version: "12", collection: null },
  { modId: 5, game: "skyrimse", fileId: 41004, version: "1.1", collection: null },
  { modId: 8, game: "skyrimse", fileId: 41007, version: "8.2", collection: { name: "Skyrim Essentials", testedVersion: "8.1" } },
];
const updateHistory: ModUpdateRun[] = [];

const pluginNames = [
  ["Skyrim.esm", true, false, true],
  ["Update.esm", true, false, true],
  ["Dawnguard.esm", true, false, true],
  ["HearthFires.esm", true, false, true],
  ["Dragonborn.esm", true, false, true],
  ["unofficial skyrim special edition patch.esp", true, false, false],
  ["SkyUI_SE.esp", false, false, false],
  ["Immersive Armors.esp", false, false, false],
  ["Cutting Room Floor.esp", false, false, false],
  ["Alternate Start - Live Another Life.esp", false, false, false],
  ["ELFX - Exteriors.esp", false, true, false],
  ["Lux - Orbis.esp", false, true, false],
  ["RaceMenu.esp", false, false, false],
] as const;

let cyberpunkArchives: PluginView[] = [
  {
    key: "AlphaClothes.archive",
    name: "AlphaClothes.archive",
    group: "Alpha Clothes",
    active: true,
    isMaster: false,
    isLight: false,
    isMedium: false,
    masters: [],
    missingMasters: [],
    locked: false,
    loadIndex: "1",
    overrides: [{ name: "Zebra Clothes", count: 12 }],
  },
  {
    key: "BetterLights.archive",
    name: "BetterLights.archive",
    group: "Better Lights",
    active: true,
    isMaster: false,
    isLight: false,
    isMedium: false,
    masters: [],
    missingMasters: [],
    locked: false,
    loadIndex: "2",
    unreadable: true,
  },
  {
    key: "ZebraClothes.archive",
    name: "ZebraClothes.archive",
    group: "Zebra Clothes",
    active: true,
    isMaster: false,
    isLight: false,
    isMedium: false,
    masters: [],
    missingMasters: [],
    locked: false,
    loadIndex: "3",
  },
];

let kingdomMods: PluginView[] = [
  {
    key: "tourist_mod",
    name: "tourist_mod",
    group: "Tourist",
    active: true,
    isMaster: false,
    isLight: false,
    isMedium: false,
    masters: [],
    missingMasters: [],
    locked: false,
    loadIndex: "1",
  },
  {
    key: "loose",
    name: "loose",
    group: "Loose pak",
    active: true,
    isMaster: false,
    isLight: false,
    isMedium: false,
    masters: [],
    missingMasters: [],
    locked: false,
    loadIndex: "2",
    overrides: [{ name: "Tourist", count: 1 }],
  },
];

const plugins: PluginView[] = pluginNames.map(([name, isMaster, isLight, locked], i) => ({
  name,
  active: i !== 7,
  isMaster,
  isLight,
  isMedium: false,
  locked,
  masters: i > 4 ? ["Skyrim.esm", "Update.esm"] : [],
  missingMasters: name === "Lux - Orbis.esp" ? ["Lux.esp"] : [],
  loadIndex: null,
}));

const remasterPlugins: PluginView[] = ["Oblivion.esm", "Knights.esp", "Cyrodiil Trails.esp"].map((name, i) => ({
  name,
  active: true,
  isMaster: i === 0,
  isLight: false,
  isMedium: false,
  locked: i === 0,
  masters: i === 0 ? [] : ["Oblivion.esm"],
  missingMasters: [],
  loadIndex: null,
}));

const activeBethesdaPlugins = () => state.activeGame === "oblivionremastered" ? remasterPlugins : plugins;

function reindex(entries = plugins) {
  let full = 0;
  let light = 0;
  for (const p of entries) {
    if (!p.active) p.loadIndex = null;
    else if (p.isLight) p.loadIndex = `FE:${(light++).toString(16).toUpperCase().padStart(3, "0")}`;
    else p.loadIndex = (full++).toString(16).toUpperCase().padStart(2, "0");
  }
}
reindex();
reindex(remasterPlugins);

/** Mods that were on before "Disable all" in the preview. */
let mockSnapshot: number[] = [];
const previewProfiles = new Map<number, { enabled: Set<number>; snapshot: number[] }>([
  [2, { enabled: new Set(mods.filter((m) => m.enabled).map((m) => m.id)), snapshot: [] }],
]);

function switchPreviewProfile(game: GameView, id: number) {
  if (game.id === "skyrimse" && game.activeProfile !== null && game.activeProfile !== id) {
    previewProfiles.set(game.activeProfile, {
      enabled: new Set(mods.filter((m) => m.enabled).map((m) => m.id)),
      snapshot: mockSnapshot,
    });
    const next = previewProfiles.get(id);
    for (const m of mods) m.enabled = next?.enabled.has(m.id) ?? false;
    mockSnapshot = next?.snapshot.filter((modId) => mods.some((m) => m.id === modId)) ?? [];
  }
  game.activeProfile = id;
}

const downloads: DownloadView[] = [
  {
    id: 1,
    name: "Skyland AIO 4K-3011-1-2.7z",
    modName: "Skyland AIO 4K",
    state: "downloading",
    received: 612_000_000,
    total: 1_480_000_000,
    speed: 8_400_000,
    error: null,
    path: null,
    nexus: { domain: "skyrimspecialedition", modId: 3011, fileId: 1 },
    installed: false,
    modUpdate: false,
    game: "Skyrim Special Edition",
    interrupted: false,
  },
  {
    id: 2,
    name: "Simple Activity Overlay-1250.zip",
    modName: "Simple Activity Overlay",
    state: "completed",
    received: 4_200_000,
    total: 4_200_000,
    speed: 0,
    error: null,
    path: "D:\\Hearth\\downloads\\Simple Activity Overlay-1250.zip",
    nexus: { domain: "skyrimspecialedition", modId: 1250, fileId: 2 },
    installed: false,
    modUpdate: false,
    game: "Skyrim Special Edition",
    interrupted: false,
  },
  {
    id: 3,
    name: "Obsidian Weathers and Seasons-12125.7z",
    modName: "Obsidian Weathers and Seasons",
    state: "failed",
    received: 2_000_000,
    total: 61_000_000,
    speed: 0,
    error: "Link expired. Click \"Mod Manager Download\" on the Nexus page again.",
    path: null,
    nexus: { domain: "skyrimspecialedition", modId: 12125, fileId: 3 },
    installed: false,
    modUpdate: false,
    game: "Skyrim Special Edition",
    interrupted: false,
  },
  {
    id: 4,
    name: "Northern Roads-77162-2-1.7z",
    modName: "Northern Roads",
    state: "paused",
    received: 180_000_000,
    total: 410_000_000,
    speed: 0,
    error: null,
    path: null,
    nexus: { domain: "skyrimspecialedition", modId: 77162, fileId: 4 },
    installed: false,
    modUpdate: false,
    game: "Skyrim Special Edition",
    interrupted: false,
  },
];

setInterval(() => {
  const d = downloads[0];
  if (d.state !== "downloading" || !d.total) return;
  d.received = Math.min(d.total, d.received + d.speed / 4);
  if (d.received >= d.total) d.state = "completed";
  emit("download", { ...d });
}, 250);

const fomod: FomodView = {
  session: "mock-fomod",
  modName: "Enhanced Lights and FX",
  image: null,
  visibleSteps: [0, 1],
  selections: [[[0], [0, 1]], [[1]]],
  steps: [
    {
      name: "Core",
      groups: [
        {
          name: "Main file",
          kind: "exactly_one",
          options: [
            { name: "ELFX Standard", description: "Interior and exterior lighting overhaul.", image: null, state: "recommended" },
            { name: "ELFX Lite", description: "Interiors only. Lighter on performance.", image: null, state: "optional" },
          ],
        },
        {
          name: "Extras",
          kind: "any",
          options: [
            { name: "Exteriors", description: "Adds light sources to exterior cells.", image: null, state: "optional" },
            { name: "Hardcore", description: "Darker interiors with fewer magic lights.", image: null, state: "optional" },
            { name: "Fixes for Dawnguard", description: "Required if Dawnguard is active.", image: null, state: "optional" },
          ],
        },
      ],
    },
    {
      name: "Compatibility patches",
      groups: [
        {
          name: "Weather mod",
          kind: "at_most_one",
          options: [
            { name: "Climates of Tamriel", description: "Patch for Climates of Tamriel.", image: null, state: "optional" },
            { name: "Obsidian Weathers", description: "Patch for Obsidian Weathers and Seasons.", image: null, state: "recommended" },
            { name: "Vivid Weathers", description: "Not installed.", image: null, state: "not_usable" },
          ],
        },
      ],
    },
  ],
};

const instant = "__HEARTH_VIEW" in globalThis;
let assistantEnabled = false;
const wait = (ms: number) =>
  instant ? Promise.resolve() : new Promise((r) => setTimeout(r, ms));

export async function mockInvoke(cmd: string, args: Record<string, unknown> = {}): Promise<unknown> {
  await wait(60);
  switch (cmd) {
    case "assistant_enabled":
      return assistantEnabled;
    case "assistant_set_enabled":
      assistantEnabled = args.enabled === true;
      return;
    case "assistant_chat": {
      if (!assistantEnabled) throw new Error("Turn on Ask Hearth first.");
      const messages = args.messages as AssistantMessage[];
      if (messages.length > 12 || messages.reduce((total, m) => total + m.content.length, 0) > 12000) {
        throw new Error("Chat is too long.");
      }
      return "Preview reply. Check whether the mod needs a loader and whether it matches your game version.";
    }
    case "assistant_setup": {
      if (!assistantEnabled) throw new Error("Turn on Ask Hearth first.");
      const input = args.input as SetupInput;
      return input.game.includes("Mods/") && input.archive.startsWith("Mods/")
        ? { decision: "suggest", folder: "Mods", reason: "The archive matches the game's Mods folder." }
        : { decision: "review", folder: null, reason: "Check the installation instructions for the right folder." };
    }
    case "app_state":
    case "detect_games":
    case "register_nxm":
      return structuredClone(state);
    case "desktop_appearance":
      return { tiling: false, nativeTitleBar: false, colorScheme: null, accent: null };
    case "games_overview":
      return state.games.filter((game) => game.managed).map((game): GameOverview => {
        const installed = game.id === "skyrimse" ? mods : [];
        return {
          id: game.id, store: game.store ?? "manual", modCount: installed.length,
          enabledCount: installed.filter((mod) => mod.enabled).length,
          activeProfileName: game.profiles.find((profile) => profile.id === game.activeProfile)?.name ?? null,
          lastDeployedAt: lastDeploy.get(game.id) ?? null,
        };
      });
    case "set_active_game":
      state.activeGame = args.game as string;
      return structuredClone(state);
    case "manage_game": {
      const g = state.games.find((g) => g.id === args.game)!;
      const store = g.detected.find((install) => install.path === args.path)?.store ?? "manual";
      Object.assign(g, {
        managed: true, path: args.path, store, profiles: [{ id: 9, name: "Default", enabledMods: 0, separateSettings: false, localSaves: false }],
        activeProfile: 9, stagingDir: `D:\\Hearth\\mods\\${g.id}`,
      });
      state.activeGame = g.id;
      return structuredClone(state);
    }
    case "nexus_set_api_key":
      state.nexus = { name: "Dovahkiin", userId: 1, isPremium: false, avatar: null, profileUrl: null };
      return structuredClone(state);
    case "nexus_logout":
      state.nexus = null;
      return structuredClone(state);
    case "nexus_oauth_login":
      state.nexus = { name: "Tester", userId: 7, isPremium: false, avatar: null, profileUrl: null };
      return structuredClone(state);
    case "nexus_oauth_cancel":
      return null;
    case "switch_profile": {
      const g = state.games.find((g) => g.id === state.activeGame)!;
      switchPreviewProfile(g, args.profile as number);
      return structuredClone(state);
    }
    case "create_profile": {
      const g = state.games.find((g) => g.id === state.activeGame)!;
      const id = Math.max(0, ...g.profiles.map((p) => p.id)) + 1;
      g.profiles.push({ id, name: args.name as string, enabledMods: 0, separateSettings: false, localSaves: false });
      switchPreviewProfile(g, id);
      return structuredClone(state);
    }
    case "rename_profile": {
      const g = state.games.find((g) => g.id === state.activeGame)!;
      const name = String(args.name).trim();
      if (!name) throw "Profile name can't be empty.";
      if (g.profiles.some((p) => p.id !== args.profile && p.name.toLowerCase() === name.toLowerCase())) throw "A profile with that name already exists.";
      g.profiles.find((p) => p.id === args.profile)!.name = name;
      return structuredClone(state);
    }
    case "duplicate_profile": {
      const g = state.games.find((g) => g.id === state.activeGame)!;
      const name = String(args.name).trim();
      if (g.profiles.some((p) => p.name.toLowerCase() === name.toLowerCase())) throw "A profile with that name already exists.";
      const source = g.profiles.find((p) => p.id === args.profile)!;
      const id = Math.max(0, ...g.profiles.map((p) => p.id)) + 1;
      g.profiles.push({ ...source, id, name });
      if (g.id === "skyrimse") {
        const enabled = source.id === g.activeProfile
          ? new Set(mods.filter((m) => m.enabled).map((m) => m.id))
          : new Set(previewProfiles.get(source.id)?.enabled ?? []);
        previewProfiles.set(id, { enabled, snapshot: [] });
      }
      return structuredClone(state);
    }
    case "delete_profile": {
      const g = state.games.find((g) => g.id === state.activeGame)!;
      if (g.profiles.length < 2) throw "A game needs at least one profile. Create another one first.";
      const index = g.profiles.findIndex((p) => p.id === args.profile);
      if (g.activeProfile === args.profile) switchPreviewProfile(g, g.profiles[index > 0 ? index - 1 : index + 1].id);
      g.profiles.splice(index, 1);
      previewProfiles.delete(args.profile as number);
      return structuredClone(state);
    }
    case "list_mods":
      return state.activeGame === "skyrimse" ? structuredClone(mods) : [];
    case "collection_draft":
      return {
        pluginsKnown: true,
        plugins: [
          { name: "Skyrim.esm", enabled: true },
          { name: "Update.esm", enabled: true },
          { name: "SkyUI_SE.esp", enabled: true },
          { name: "Immersive Armors.esp", enabled: false },
        ],
        mods: mods.map((mod, index) => ({
          id: mod.id,
          name: mod.name,
          version: mod.version ?? "",
          author: mod.author,
          enabled: mod.enabled,
          priority: mod.priority,
          categoryName: mod.categoryName,
          source: index === 0 ? "bundle" : mod.nexus?.fileId ? "nexus" : "missing",
          nexusModId: index === 0 ? null : mod.nexus?.modId ?? null,
          nexusFileId: index === 0 ? null : mod.nexus?.fileId ?? null,
          archiveName: index === 0 ? "SKSE64.7z" : null,
          hasFomod: mod.name === "Enhanced Lights and FX",
        })),
      };
    case "list_authored_collections":
      return structuredClone(authored);
    case "save_authored_collection": {
      const input = args.input as SaveCollectionInput;
      const now = Math.floor(Date.now() / 1000);
      let row = input.collectionId ? authored.find((item) => item.id === input.collectionId) : undefined;
      if (!row) {
        row = {
          id: authored.reduce((max, item) => Math.max(max, item.id), 0) + 1,
          name: input.name,
          author: input.author,
          summary: input.summary,
          version: input.version,
          revision: 0,
          imagePath: input.imagePath,
          exports: [],
          mods: [],
        };
        authored.push(row);
      }
      row.name = input.name;
      row.author = input.author;
      row.summary = input.summary;
      row.version = input.version;
      row.revision += 1;
      row.imagePath = input.imagePath ?? row.imagePath;
      row.mods = input.mods;
      row.exports.push({ revision: row.revision, path: `collections/authored/${row.id}/r${row.revision}.zip`, createdAt: now });
      return structuredClone(row);
    }
    case "collection_open_file":
      return {
        slug: "local-preview",
        revision: 1,
        name: "Riverhold",
        author: "Curator",
        summary: "A collection opened from a saved file.",
        image: null,
        gameId: "skyrimse",
        gameName: "Skyrim Special Edition",
        adult: false,
        totalBytes: 0,
        canAutoDownload: false,
        mods: [
          { key: "lighting", name: "Enhanced Lights and FX", version: "1.3", author: "anamorfus", optional: false, source: "bundle", sizeBytes: null, phase: 0, instructions: "Dark preset.", alreadyInstalled: false },
          { key: "snow", name: "Optional Snow", version: "1.1", author: null, optional: true, source: "nexus", sizeBytes: 80, phase: 666, instructions: null, alreadyInstalled: false },
        ],
      };
    case "list_categories":
      return state.activeGame ? structuredClone(categories) : [];
    case "create_category": {
      const name = String(args.name ?? "").trim();
      if (!name) throw new Error("Category name can't be empty.");
      if (categories.some((category) => category.name.toLowerCase() === name.toLowerCase())) {
        throw new Error(`There's already a category named ${name}.`);
      }
      const created: CategoryView = { id: Math.max(...categories.map((category) => category.id)) + 1, name, kind: "user", nexusId: null, renamed: false };
      categories.push(created);
      return created;
    }
    case "rename_category": {
      const category = categories.find((item) => item.id === args.id);
      if (!category) throw new Error("That category is gone.");
      const name = String(args.name ?? "").trim();
      if (!name) throw new Error("Category name can't be empty.");
      if (categories.some((item) => item.id !== category.id && item.name.toLowerCase() === name.toLowerCase())) {
        throw new Error(`There's already a category named ${name}.`);
      }
      category.name = name;
      if (category.kind !== "user") category.renamed = true;
      for (const mod of mods) if (mod.categoryId === category.id) mod.categoryName = name;
      return structuredClone(category);
    }
    case "delete_category": {
      const index = categories.findIndex((item) => item.id === args.id);
      if (index === -1) throw new Error("That category is gone.");
      if (categories[index].kind !== "user") throw new Error("Only categories you added can be deleted. Rename this one instead.");
      const [gone] = categories.splice(index, 1);
      const none = categories.find((item) => item.kind === "uncategorized")!;
      const moved = mods.filter((mod) => mod.categoryId === gone.id);
      for (const mod of moved) Object.assign(mod, { categoryId: none.id, categoryName: none.name });
      return moved.length;
    }
    case "set_mods_category": {
      const category = categories.find((item) => item.id === args.categoryId);
      if (!category) throw new Error("That category is gone.");
      for (const id of args.modIds as number[]) {
        const mod = mods.find((item) => item.id === id);
        if (mod) {
          mod.categoryId = category.id;
          mod.categoryName = category.name;
          mod.categoryPending = false;
        }
      }
      return;
    }
    case "list_mod_updates":
      return structuredClone(modUpdates);
    case "mod_update_activity":
      return { progress: null, history: structuredClone(updateHistory) };
    case "check_mod_updates":
      await wait(500);
      return;
    case "stop_mod_updates":
      return;
    case "set_automatic_checks":
      state.automaticChecks = args.on as boolean;
      return structuredClone(state);
    case "start_mod_updates": {
      const selected = modUpdates.filter((update) => update.game === state.activeGame
        && (args.modId === null
          ? !update.collection
          : update.modId === args.modId && (!update.collection || update.fileId === args.confirmedFileId)));
      const items: ModUpdateItem[] = [];
      for (const [index, update] of selected.entries()) {
        const mod = mods.find((m) => m.id === update.modId);
        if (!mod?.nexus?.fileId) continue;
        emit("mod-update-progress", {
          game: mod.game, modId: mod.id, name: mod.name, index: index + 1, count: selected.length, stage: "installing", downloadId: null, resumesAt: null,
        });
        await wait(350);
        items.push({
          modId: mod.id, name: mod.name, previousVersion: mod.version, previousFileId: mod.nexus.fileId,
          fileId: update.fileId, status: "updated", version: update.version, enabled: mod.enabled,
        });
        mod.version = update.version;
        mod.nexus.fileId = update.fileId;
      }
      if (!items.length) throw new Error("There are no updates to install.");
      modUpdates = modUpdates.filter((update) => !selected.includes(update));
      emit("mods-changed", null);
      emit("mod-updates-changed", null);
      const run = { game: selected[0].game, finishedAt: Math.floor(Date.now() / 1000), items };
      updateHistory.unshift(run);
      emit("mod-update-finished", { run, errors: {}, saved: true });
      return;
    }
    case "set_mod_enabled":
      mods.find((m) => m.id === args.modId)!.enabled = args.enabled as boolean;
      return;
    case "set_mods_enabled": {
      if (state.activeGame !== "skyrimse") return 0;
      const ids = new Set(args.modIds as number[]);
      const enabled = args.enabled as boolean;
      const changed = mods.filter((m) => ids.has(m.id) && m.enabled !== enabled);
      for (const m of changed) m.enabled = enabled;
      return changed.length;
    }
    case "disable_all_mods": {
      const on = mods.filter((m) => m.enabled);
      if (!mockSnapshot.length) mockSnapshot = on.map((m) => m.id);
      for (const m of on) m.enabled = false;
      return on.length;
    }
    case "restore_disabled_mods": {
      const ids = new Set(mockSnapshot);
      let n = 0;
      for (const m of mods) if (ids.has(m.id) && !m.enabled) { m.enabled = true; n++; }
      mockSnapshot = [];
      return n;
    }
    case "disabled_snapshot":
      return mockSnapshot.length ? mockSnapshot.length : null;
    case "reorder_mods":
      (args.order as number[]).forEach((id, i) => (mods.find((m) => m.id === id)!.priority = i));
      mods.sort((a, b) => a.priority - b.priority);
      return;
    case "rename_mod":
      mods.find((m) => m.id === args.modId)!.name = args.name as string;
      return;
    case "mod_conflicts": {
      // The preview's counts pair each mod with the nearest mod that has the
      // opposite count; the real list comes from the deployment plan.
      const ordered = mods.filter((m) => m.enabled);
      const index = ordered.findIndex((m) => m.id === args.modId);
      const self = ordered[index];
      if (!self) return [];
      const folder = self.name.toLowerCase().replace(/[^a-z0-9]+/g, "_");
      const paths = (count: number, kind: string) => Array.from({ length: Math.min(count, 20) }, (_, i) =>
        `Data/textures/${folder}/${kind}_${String(i + 1).padStart(2, "0")}.dds`);
      const above = ordered.slice(0, index).reverse().find((m) => m.overwrittenBy);
      const below = ordered.slice(index + 1).find((m) => m.overwrites);
      const groups: ModConflictGroup[] = [];
      if (self.overwrites && above) {
        groups.push({ otherId: above.id, otherName: above.name, wins: true, total: self.overwrites, files: paths(self.overwrites, "wins") });
      }
      if (self.overwrittenBy && below) {
        groups.push({ otherId: below.id, otherName: below.name, wins: false, total: self.overwrittenBy, files: paths(self.overwrittenBy, "loses") });
      }
      return groups;
    }
    case "remove_mod":
    case "remove_mods": {
      const ids = new Set(cmd === "remove_mod" ? [args.modId as number] : args.modIds as number[]);
      const removed: number[] = [];
      const failures = [];
      for (const modId of ids) {
        const index = mods.findIndex((m) => m.id === modId);
        if (index < 0 || state.activeGame !== "skyrimse") {
          failures.push({ modId, reason: index < 0 ? "Mod not found." : "That mod belongs to another game." });
        } else {
          removed.push(modId);
          mods.splice(index, 1);
        }
      }
      modUpdates = modUpdates.filter((update) => !removed.includes(update.modId));
      mockSnapshot = mockSnapshot.filter((id) => !removed.includes(id));
      const deployment = removed.length ? await mockInvoke("deploy") : null;
      if (cmd === "remove_mod") {
        if (failures.length) throw new Error(failures[0].reason);
        return;
      }
      return { removed, failures, deployment };
    }
    case "deploy": {
      for (let i = 0; i <= 10; i++) {
        emit("progress", { op: "deploy", stage: "Linking files", done: i * 120, total: 1200, detail: null });
        await wait(40);
      }
      if (state.activeGame) lastDeploy.set(state.activeGame, Math.floor(Date.now() / 1000));
      return { files: 4182, added: 37, removed: 2, copied: 0, conflicts: 6, durationMs: 412, preserved: [], pluginFailures: [] };
    }
    case "list_plugins":
      if (state.activeGame === "cyberpunk2077") return structuredClone(cyberpunkArchives);
      if (state.activeGame === "kingdomcomedeliverance2") return structuredClone(kingdomMods);
      return ["skyrimse", "oblivionremastered"].includes(state.activeGame ?? "") ? structuredClone(activeBethesdaPlugins()) : [];
    case "set_plugin_active": {
      if (state.activeGame === "kingdomcomedeliverance2") {
        throw new Error("Enable or disable the mod. Kingdom Come mods don't switch on one by one.");
      }
      const entries = activeBethesdaPlugins();
      const plugin = entries.find((p) => p.name === args.name);
      if (plugin && !plugin.locked) plugin.active = args.active as boolean;
      reindex(entries);
      return structuredClone(entries);
    }
    case "set_plugin_order": {
      const order = args.names as string[];
      if (state.activeGame === "cyberpunk2077") {
        cyberpunkArchives = order.map((n) => cyberpunkArchives.find((p) => (p.key ?? p.name) === n)!);
        cyberpunkArchives.forEach((p, i) => (p.loadIndex = String(i + 1)));
        return structuredClone(cyberpunkArchives);
      }
      if (state.activeGame === "kingdomcomedeliverance2") {
        kingdomMods = order.map((n) => kingdomMods.find((p) => (p.key ?? p.name) === n)!);
        kingdomMods.forEach((p, i) => (p.loadIndex = String(i + 1)));
        return structuredClone(kingdomMods);
      }
      const entries = activeBethesdaPlugins();
      const reordered = order.map((n) => entries.find((p) => p.name === n)!);
      entries.splice(0, entries.length, ...reordered);
      reindex(entries);
      return structuredClone(entries);
    }
    case "sort_plugins":
      await wait(500);
      return structuredClone(activeBethesdaPlugins());
    case "list_downloads":
      return structuredClone(downloads);
    case "clear_installed_downloads": {
      const keep = downloads.filter((d) => !(d.installed || d.state === "failed" || d.state === "cancelled"));
      const count = downloads.length - keep.length;
      downloads.splice(0, downloads.length, ...keep);
      return { count, bytes: count * 1_000_000 };
    }
    case "install_archive":
    case "install_download":
      return { kind: "fomod", fomod: structuredClone(fomod) } satisfies InstallOutcome;
    case "fomod_update":
      return { ...structuredClone(fomod), selections: args.selections as Selections };
    case "fomod_finish": {
      const m: ModView = { ...mods[10], id: 99, name: fomod.modName, priority: mods.length };
      return m;
    }
    case "collection_sessions":
      return [pausedCollection];
    case "list_installed_collections":
      return installedCollections();
    case "collection_remove": {
      const found = installedCollections().find((c) => c.key === args.key);
      if (!found) throw new Error("That collection isn't installed any more. Check the Collections page.");
      const result = await mockInvoke("remove_mods", { modIds: found.remove });
      const index = mockCollections.findIndex((c) => c.key === args.key);
      if (index >= 0) mockCollections.splice(index, 1);
      return result;
    }
    case "collection_resume":
    case "collection_cancel":
      if (args.session === pausedCollection.session) {
        pausedCollection.stage = cmd === "collection_resume" ? "downloading" : "cancelled";
        emit("collection", { ...pausedCollection });
      }
      return;
    case "health_status":
      return { profile: state.games.find((g) => g.id === state.activeGame)?.activeProfile, checking: false, failed: false, checkedAt: Date.now() / 1000, verified: true };
    case "rescan_health":
    case "save_warning":
      return null;
    case "health_issues":
      if (state.activeGame !== "skyrimse") return [];
      return [
        {
          id: "missing-master|0|Lux - Orbis.esp",
          severity: "error",
          title: "Lux - Orbis.esp is missing a master",
          detail: "It needs Lux.esp, which isn't installed or active. The game will crash at the main menu until it's fixed.",
          modId: 15,
          plugin: "Lux - Orbis.esp",
          fixLabel: null,
        },
        {
          id: "address-library|12|",
          severity: "info",
          title: "Engine Fixes may need Address Library",
          detail: "Most SKSE plugins for Skyrim SE need Address Library for SKSE Plugins to load.",
          modId: 12,
          plugin: null,
          fixLabel: "Get Address Library for SKSE Plugins",
        },
      ];
    case "health_fix":
      return;
    case "report_preview": {
      const preview: ReportPreview = {
        defaultDirectory: "D:\\Reports",
        items: [
          { name: "system.txt", summary: "Hearth 0.1.0-dev on Windows 11. Active game: skyrimse (steam)." },
          { name: "mods.txt", summary: "12 mods, 11 enabled. Names, versions and Nexus ids." },
          { name: "health.txt", summary: "2 current health issues." },
          { name: "deploy.json", summary: "Last deploy: 4182 files, 37 added, 2 removed, 6 conflicts." },
          { name: "settings.json", summary: "4 settings. 1 secret entry left out." },
          { name: "logs/hearth.log", summary: "18 lines from the newest logs." },
        ],
        text: [
          "===== system.txt =====",
          "Hearth 0.1.0-dev",
          "Windows 11 Pro",
          "Active game: skyrimse",
          "Store: steam",
          "",
          "===== mods.txt =====",
          "Mods: 12",
          "Enabled: 11",
          "",
          "- SkyUI 5.2 (nexus 12604 file 35407) enabled",
          "",
          "===== health.txt =====",
          "[error] Lux - Orbis.esp is missing a master",
          "It needs Lux.esp, which isn't installed or active.",
          "",
          "===== deploy.json =====",
          "{",
          '  "files": 4182,',
          '  "preserved": ["<user>\\\\Documents\\\\Skyrim\\\\plugins.txt"]',
          "}",
          "",
          "===== settings.json =====",
          "{",
          '  "active_game": "skyrimse"',
          "}",
          "",
          "===== logs/hearth.log =====",
          "opened <user>\\AppData\\Roaming\\Hearth\\logs\\hearth.log on <pc>",
          "nxm://skyrimspecialedition/mods/12604/files/35407?key=<redacted>&expires=<redacted>",
          "Bearer <redacted>",
        ].join("\n"),
      };
      return preview;
    }
    case "report_save":
      return { path: "D:\\Reports\\hearth-report-2026-11-24.zip", directory: "D:\\Reports" };
    case "collection_preview":
      return {
        slug: "qdurkx",
        revision: 42,
        name: "Lorerim Lite",
        author: "Ironman",
        summary: "A lightweight lore-friendly overhaul: lighting, weathers, UI and fixes. Runs on mid-range PCs.",
        image: null,
        gameId: "skyrimse",
        gameName: "Skyrim Special Edition",
        adult: false,
        totalBytes: 18_400_000_000,
        canAutoDownload: false,
        mods: [
          ...names.map(([name, author, version], i) => ({
            key: `k${i}`,
            name,
            author,
            version,
            optional: false,
            source: "nexus" as const,
            sizeBytes: (i + 1) * 40_000_000,
            phase: i < 2 ? 0 : 1,
            instructions: null,
            alreadyInstalled: i < 3,
          })),
          { key: "o1", name: "Skyrim Flora Overhaul", author: "vurt", version: "2.74", optional: true, source: "nexus", sizeBytes: 900_000_000, phase: 1, instructions: null, alreadyInstalled: false },
          { key: "o2", name: "Better Dynamic Snow", author: "Mangaclub", version: "3.5", optional: true, source: "nexus", sizeBytes: 60_000_000, phase: 1, instructions: null, alreadyInstalled: false },
          { key: "e1", name: "ENB Series binaries", author: "Boris", version: "0.503", optional: false, source: "browse", sizeBytes: null, phase: 1, instructions: "Download v0.503 from enbdev.com", alreadyInstalled: false },
        ],
      };
    case "collection_install": {
      const session = {
        session: "mock-col",
        name: "Lorerim Lite",
        phase: 0,
        phases: 2,
        stage: "downloading",
        error: null,
        limitedUntil: null,
        items: names.map(([name], i) => ({
          key: `k${i}`,
          name,
          state: i < 3 ? "installed" : i === 3 ? "downloading" : i < 6 ? "waitingUser" : "pending",
          received: 30_000_000,
          total: 80_000_000,
          error: null,
          url: i >= 4 && i < 6 ? "https://www.nexusmods.com/skyrimspecialedition/mods/1?tab=files" : null,
          needsRoot: false,
          needsClick: i >= 4 && i < 6,
        })),
      };
      return session;
    }
    case "list_saves":
      return saveList();
    case "enable_save_plugins": {
      const names = (args.names as string[]).map((name) => name.toLowerCase());
      if (!names.includes("immersive armors.esp")) throw new Error("Those mods aren't installed.");
      const armors = mods.find((mod) => mod.id === 8);
      if (armors) armors.enabled = true;
      return saveList();
    }
    case "delete_save": {
      if (args.confirm !== true) throw new Error("deletion was not confirmed");
      const removed = saveRows.find((save) => save.path === args.path);
      if (!removed) throw new Error("that save is outside the saves folder");
      saveRows = saveRows.filter((save) => save.path !== args.path);
      return null;
    }
    case "backup_save": {
      const save = saveRows.find((row) => row.path === args.path);
      if (!save) throw new Error("that save is outside the saves folder");
      return [`D:\\Hearth\\backups\\skyrimse\\saves\\20201124-120000-${save.fileName}`];
    }
    case "list_game_inis":
      return iniListing(String(args.game ?? ""));
    case "read_game_ini": {
      const key = iniKey(String(args.game ?? ""), String(args.storage ?? ""));
      if (!iniListing(String(args.game ?? "")).some((file) => file.storage === args.storage)) {
        throw new Error(`this game has no settings file named ${args.storage}`);
      }
      const text = iniBodies.get(key) ?? "[General]\n";
      return { text, revision: iniRevision(key, text) };
    }
    case "write_game_ini": {
      const game = String(args.game ?? "");
      const storage = String(args.storage ?? "");
      const text = String(args.text ?? "");
      if (!iniListing(game).some((file) => file.storage === storage)) {
        throw new Error(`this game has no settings file named ${storage}`);
      }
      validateIni(text);
      const key = iniKey(game, storage);
      if (args.revision !== iniRevision(key, iniBodies.get(key) ?? "[General]\n")) {
        throw new Error(`${storage} changed outside Hearth after you opened it, so Hearth didn't save. Select it again to load the new version, then redo your edit.`);
      }
      iniBodies.set(key, text);
      return iniRevision(key, text);
    }
    case "set_profile_separate_inis":
    case "set_profile_local_saves": {
      const game = state.games.find((item) => item.id === state.activeGame);
      const profile = game?.profiles.find((item) => item.id === game.activeProfile);
      if (!game || !profile) throw new Error("Choose a game first.");
      if (cmd === "set_profile_local_saves") {
        if (args.enabled === true && !game.managesLocalSaves) throw new Error("This game keeps its saves in one folder.");
        profile.localSaves = args.enabled === true;
      } else {
        if (!game.managesInis) throw new Error("This game doesn't have game settings Hearth can edit.");
        profile.separateSettings = args.enabled === true;
      }
      return structuredClone(state);
    }
    default:
      return;
  }
}

const SAVE_THUMB = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

let saveRows: SaveView[] = [
  {
    path: "D:\\Documents\\My Games\\Skyrim Special Edition\\Saves\\Quicksave.ess",
    fileName: "Quicksave.ess",
    character: "Hearth",
    level: 12,
    location: "Whiterun",
    playTime: "1h 05m 00s",
    savedAt: 1_577_836_800,
    thumbnail: SAVE_THUMB,
    readable: true,
    note: null,
    gaps: [],
    summary: null,
  },
  {
    path: "D:\\Documents\\My Games\\Skyrim Special Edition\\Saves\\Broken.ess",
    fileName: "Broken.ess",
    character: null,
    level: null,
    location: null,
    playTime: null,
    savedAt: 1_577_000_000,
    thumbnail: null,
    readable: false,
    note: "not a recognized save header",
    gaps: [],
    summary: null,
  },
];

function saveList(): SaveView[] {
  if (state.activeGame !== "skyrimse") return [];
  const armorsOn = mods.find((mod) => mod.id === 8)?.enabled ?? false;
  const gaps: SaveGapView[] = [{ name: "Ghost.esp", kind: "missing", modId: null }];
  if (!armorsOn) gaps.unshift({ name: "Immersive Armors.esp", kind: "disabled", modId: 8 });
  const summary = gaps.length === 1
    ? "This save needs 1 mod you don't have enabled"
    : `This save needs ${gaps.length} mods you don't have enabled`;
  return structuredClone(saveRows).map((save) => save.readable ? { ...save, gaps, summary } : save);
}

const iniFilesByGame: Record<string, IniFileView[]> = {
  skyrimse: [
    { storage: "Skyrim.ini", name: "Skyrim.ini" },
    { storage: "SkyrimPrefs.ini", name: "SkyrimPrefs.ini" },
    { storage: "SkyrimCustom.ini", name: "SkyrimCustom.ini" },
  ],
  fallout4: [
    { storage: "Fallout4.ini", name: "Fallout4.ini" },
    { storage: "Fallout4Prefs.ini", name: "Fallout4Prefs.ini" },
    { storage: "Fallout4Custom.ini", name: "Fallout4Custom.ini" },
  ],
  falloutnv: [
    { storage: "Fallout.ini", name: "Fallout.ini" },
    { storage: "FalloutPrefs.ini", name: "FalloutPrefs.ini" },
    { storage: "FalloutCustom.ini", name: "FalloutCustom.ini" },
  ],
  oblivionremastered: [
    { storage: "Saved/Config/Windows/Game.ini", name: "Game.ini" },
    { storage: "Saved/Config/Windows/Engine.ini", name: "Engine.ini" },
    { storage: "Saved/Config/Windows/GameUserSettings.ini", name: "GameUserSettings.ini" },
    { storage: "Saved/Config/Windows/Input.ini", name: "Input.ini" },
  ],
};

const iniBodies = new Map<string, string>([
  ["skyrimse\0Skyrim.ini", "[General]\nsTest=shared\n"],
  ["skyrimse\0SkyrimPrefs.ini", "[Display]\niSize W=1920\niSize H=1080\n"],
  ["skyrimse\0SkyrimCustom.ini", "[General]\n"],
  ["fallout4\0Fallout4.ini", "[General]\nsTest=shared\n"],
  ["fallout4\0Fallout4Prefs.ini", "[Display]\niSize W=1920\n"],
  ["fallout4\0Fallout4Custom.ini", "[General]\n"],
]);

function iniKey(game: string, storage: string) {
  return `${game}\0${storage}`;
}

// Opaque like the real one: it changes whenever the text does.
function iniRevision(key: string, text: string) {
  let hash = 0;
  for (const char of `${key}\0${text}`) hash = (hash * 31 + char.charCodeAt(0)) | 0;
  return (hash >>> 0).toString(16);
}

function iniListing(game: string): IniFileView[] {
  return iniFilesByGame[game] ?? [];
}

function validateIni(text: string) {
  const lines = text.split(/\r?\n/);
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index].trim();
    if (!line || line.startsWith(";") || line.startsWith("#") || line.startsWith("//")) continue;
    if (line.startsWith("[") && line.endsWith("]") && line.slice(1, -1).trim()) continue;
    const eq = line.indexOf("=");
    if (eq > 0) continue;
    throw new Error(`line ${index + 1}: expected key=value`);
  }
}

// Ask Hearth in the browser preview. Everything here is scripted: no key is
// checked and no model is called.

import type {
  AppState, AssistantCard, AssistantChat, AssistantConnection, AssistantDelta, AssistantItem, AssistantModel,
  AssistantProvider, AssistantStatus, GameView,
} from "./api";

const model = (id: string, name: string, hint = "", recommended = false): AssistantModel => ({ id, name, hint, recommended });

const models: Record<AssistantProvider, AssistantModel[]> = {
  anthropic: [
    model("claude-opus-5-6", "Claude Opus 5.6", "Best at working things out", true),
    model("claude-sonnet-5-6", "Claude Sonnet 5.6", "Faster, half the price of Opus"),
    model("claude-haiku-5-5", "Claude Haiku 5.5", "Fastest and cheapest"),
    model("claude-fable-5-2", "Claude Fable 5.2", "Most capable, twice the price of Opus"),
  ],
  openai: [
    model("gpt-6.2-sol", "GPT-6.2 Sol", "Good at most things for the price", true),
    model("gpt-6.3-astra", "GPT-6.3 Astra", "Most capable, costs more"),
    model("gpt-6.1-terra", "GPT-6.1 Terra", "Fast"),
    model("gpt-6-luna", "GPT-6 Luna", "Cheapest"),
  ],
  opencode: [
    model("claude-opus-5-6", "Claude Opus 5.6", "Medium cost", true),
    model("gpt-6.2-sol", "GPT-6.2 Sol", "Medium cost"),
    model("glm-5.3", "GLM-5.3", "Low cost"),
  ],
  ollama: [
    model("qwen3.5:9b", "qwen3.5:9b", "Runs on this PC"),
    model("gpt-oss:120b-cloud", "gpt-oss:120b-cloud", "Runs in Ollama's cloud"),
  ],
  "ollama-cloud": [model("gemma4:31b", "gemma4:31b")],
  gemini: [model("gemini-helium", "Gemini Helium", "", true)],
  openrouter: Array.from({ length: 48 }, (_, i) => model(`example/model-${i + 1}`, `Example Model ${i + 1}`, i % 3 ? "Low cost" : "Medium cost")),
  lmstudio: [model("example-9b", "example-9b")],
  custom: [model("example-model", "example-model")],
};

const status: AssistantStatus = { provider: null, model: null, customBase: "", saved: [], ready: false };
const chosen: Partial<Record<AssistantProvider, AssistantModel>> = {};
let items: AssistantItem[] = [];
let stopped = false;

const GAME: GameView = {
  id: "custom-example-quest", name: "Example Quest", nexusDomain: "examplequest", family: "generic", support: "basic",
  managed: false, path: null, store: null, detected: [{ path: "D:\\SteamLibrary\\steamapps\\common\\Example Quest", store: "steam" }],
  profiles: [], activeProfile: null, hasScriptExtender: false, scriptExtenderName: null, stagingDir: null,
  steamAppId: null, managesInis: false, managesLocalSaves: false, custom: true,
};

const askForMod: AssistantCard = {
  id: "ask-mod", title: "Choose a mod to look at", details: [], warning: null,
  why: "Pick a normal mod for Example Quest that you've already downloaded, not a mod loader.",
  button: "Choose a file…", pick: "archive", state: "pending",
};
const propose: AssistantCard = {
  id: "propose", title: "Set up Example Quest?",
  details: [
    { label: "Game folder", value: "D:\\SteamLibrary\\steamapps\\common\\Example Quest" },
    { label: "Program", value: "ExampleQuest.exe" },
    { label: "Mods go in", value: "BepInEx/plugins" },
    { label: "Mod loader", value: "BepInEx, already installed" },
    { label: "Tried with", value: "Better Lanterns 1.2.zip: 3 files, such as BepInEx/plugins/BetterLanterns.dll" },
    { label: "Nexus Mods", value: "nexusmods.com/games/examplequest" },
  ],
  warning: null,
  why: "The game runs on Unity and already has BepInEx. The mod's notes say its DLL belongs in BepInEx/plugins.",
  button: "Save this setup", pick: null, state: "pending",
};
const sort: AssistantCard = {
  id: "sort", title: "Sort your load order with LOOT?", details: [], warning: null, why: null,
  button: "Sort", pick: null, state: "pending",
};

type Script = (AssistantDelta | AssistantItem)[];

const setUp: Script = [
  { kind: "thinking", text: "The player wants to add a game Firefellow doesn't know. I should read the setup guide before anything else." },
  { kind: "tool", text: "Read the game setup guide", skill: true },
  { kind: "tool", text: "Looked for the game" },
  { kind: "tool", text: "Looked in the game folder" },
  { kind: "assistant", text: "I found **Example Quest** in your Steam library. It runs on Unity and already has BepInEx, the mod loader most of its mods use.\n\nTo be sure where its mods go, I'd like to look inside one." },
  { kind: "card", card: askForMod },
];
const lookedAtMod: Script = [
  { kind: "tool", text: "Looked inside the mod" },
  { kind: "tool", text: "Read the mod's instructions" },
  { kind: "assistant", text: "That settles it. Its instructions match what I saw in the game folder." },
  { kind: "card", card: propose },
];
const saved: Script = [
  { kind: "game", id: GAME.id, name: GAME.name, path: GAME.detected[0].path },
  { kind: "assistant", text: "Example Quest is set up. From now on Firefellow installs its mods by itself.\n\n1. Open the game with the button above.\n2. Install one mod, turn it on, and start the game.\n3. Add more once that works.\n\nThis setup is experimental, so tell me if a mod doesn't show up." },
];
const crash: Script = [
  { kind: "thinking", text: "A crash before the main menu is usually a missing master or an outdated script extender. I'll check both." },
  { kind: "tool", text: "Read the troubleshooting guide", skill: true },
  { kind: "tool", text: "Checked health" },
  { kind: "tool", text: "Checked the load order" },
  { kind: "assistant", text: "The likely cause is a missing master: **Immersive Armors** needs a plugin that isn't turned on, and the game stops as soon as it notices.\n\n1. Look at [[mod:8|Immersive Armors]]. It's off right now, so turn it on or remove what needs it.\n2. Read [[issue:missing-master|the warning about it]].\n3. Try the game again before you change anything else.\n\nIf it still crashes, your copy of SKSE may not match the game version: [[search:Address Library for SKSE|Find Address Library]]." },
];
const loadOrder: Script = [
  { kind: "tool", text: "Checked the load order" },
  { kind: "assistant", text: "Two plugins load before something they need. LOOT can put them in order. It doesn't remove anything." },
  { kind: "card", card: sort },
];

type Emit = (event: string, payload: unknown) => void;
type Wait = (ms: number) => Promise<unknown>;

/** Answers one assistant command, or returns `undefined` for anything else. */
export async function mockAssistant(cmd: string, args: Record<string, unknown>, state: AppState, emit: Emit, wait: Wait): Promise<unknown> {
  const chat = (): AssistantChat => structuredClone({ items, pending: items.some((item) => item.kind === "card" && item.card.state === "pending") });
  const settle = () => {
    status.model = (status.provider && chosen[status.provider]) ?? null;
    status.ready = !!status.model;
    return structuredClone(status);
  };
  const play = async (script: Script) => {
    stopped = false;
    for (const part of structuredClone(script)) {
      if (stopped) {
        items.push({ kind: "notice", text: "Stopped." });
        break;
      }
      if (part.kind === "assistant" || part.kind === "thinking") {
        for (const text of part.text.match(/\S+\s*/g) ?? []) {
          emit("assistant-delta", { kind: part.kind === "assistant" ? "text" : "thinking", text });
          await wait(18);
        }
      } else if (part.kind === "tool") {
        emit("assistant-delta", part);
        await wait(450);
      }
      items.push(part as AssistantItem);
    }
    return chat();
  };
  const answer = (id: unknown, answer: AssistantCard["state"]) => {
    for (const item of items) if (item.kind === "card" && item.card.id === id && item.card.state === "pending") item.card.state = answer;
  };

  switch (cmd) {
    case "assistant_status":
      return settle();
    case "assistant_connect": {
      const provider = args.provider as AssistantProvider;
      const key = String(args.key).trim();
      const local = provider === "ollama" || provider === "lmstudio";
      await wait(500);
      if (key && !local && provider !== "custom" && key.length < 8) throw "That doesn't look like a key. Copy the whole key and paste it again.";
      if (provider === "custom") status.customBase = String(args.base).trim();
      if ((key || args.clipboard) && !status.saved.includes(provider)) status.saved.push(provider);
      status.provider = provider;
      chosen[provider] ??= models[provider].find((model) => model.recommended) ?? (models[provider].length === 1 ? models[provider][0] : undefined);
      return { status: settle(), models: models[provider], note: null } satisfies AssistantConnection;
    }
    case "assistant_disconnect": {
      const provider = args.provider as AssistantProvider;
      status.saved = status.saved.filter((id) => id !== provider);
      delete chosen[provider];
      if (status.provider === provider) status.provider = null;
      return settle();
    }
    case "assistant_models":
      await wait(300);
      return models[args.provider as AssistantProvider];
    case "assistant_set_model": {
      const provider = args.provider as AssistantProvider;
      const id = String(args.model);
      chosen[provider] = models[provider].find((model) => model.id === id) ?? model(id, id);
      return settle();
    }
    case "assistant_load":
      return chat();
    case "assistant_new_chat":
      items = [];
      return chat();
    case "assistant_send": {
      const text = String(args.text);
      for (const item of items) if (item.kind === "card" && item.card.state === "pending") item.card.state = "declined";
      items.push({ kind: "user", text });
      await wait(700);
      return play(/set ?up|support|missing game/i.test(text) ? setUp : /order|sort|plugin/i.test(text) ? loadOrder : crash);
    }
    case "assistant_decide": {
      answer(args.id, args.approve ? "approved" : "declined");
      await wait(500);
      if (!args.approve) return play([{ kind: "assistant", text: "No problem, I won't change anything. Is there something else you'd like to try?" }]);
      if (args.id === askForMod.id) return play(lookedAtMod);
      if (args.id === propose.id) {
        if (!state.games.some((game) => game.id === GAME.id)) state.games.push(structuredClone(GAME));
        emit("state-changed", structuredClone(state));
        return play(saved);
      }
      return play([{ kind: "assistant", text: "Done. Your load order is sorted. Start the game and tell me how it goes." }]);
    }
    case "assistant_stop":
      stopped = true;
      return null;
    case "remove_custom_game":
      state.games = state.games.filter((game) => game.id !== args.game);
      if (state.activeGame === args.game) state.activeGame = state.games.find((game) => game.managed)?.id ?? null;
      return structuredClone(state);
    default:
      return undefined;
  }
}

// What the setup screen says about each AI service. The addresses requests go
// to live in crates/hearth-assistant/src/preset.rs.

import { Asterisk, Cloud, Gem, HardDrive, Hexagon, Monitor, Server, SquareTerminal, Waypoints } from "@lucide/svelte";
import type { AssistantProvider } from "./api";

export interface ProviderInfo {
  id: AssistantProvider;
  label: string;
  /** One line on its card. */
  blurb: string;
  icon: typeof Cloud;
  /** Who gets the chat: "Goes to …". */
  to: string;
  /** Where the player makes a key, and what to press there. */
  keys?: { url: string; steps: string };
  /** Runs on this PC: where to get it, and what it needs. */
  app?: { url: string; steps: string };
  /** What it costs, in plain words. */
  cost?: string;
  tip?: string;
}

export const providers: ProviderInfo[] = [
  {
    id: "anthropic",
    label: "Claude",
    blurb: "Anthropic's models",
    icon: Asterisk,
    to: "Anthropic",
    keys: { url: "https://platform.claude.com/keys/api-keys", steps: "Sign in, select Create key, choose one workspace, and copy the key." },
    cost: "Anthropic bills API use by the amount you ask. A Claude Pro or Max plan doesn't cover it.",
  },
  {
    id: "openai",
    label: "OpenAI",
    blurb: "GPT models, as in Codex",
    icon: Hexagon,
    to: "OpenAI",
    keys: { url: "https://platform.openai.com/api-keys", steps: "Sign in, select Create new secret key, and copy it." },
    cost: "OpenAI bills API use by the amount you ask. A ChatGPT or Codex plan doesn't cover it.",
  },
  {
    id: "opencode",
    label: "OpenCode",
    blurb: "Many models, one key",
    icon: SquareTerminal,
    to: "OpenCode",
    keys: { url: "https://opencode.ai/console", steps: "Sign in, open API keys in the account menu, create a key, and copy it." },
    cost: "Paid from your OpenCode balance, by the amount you ask.",
  },
  {
    id: "ollama",
    label: "Ollama",
    blurb: "Free, runs on this PC",
    icon: HardDrive,
    to: "Ollama on this PC",
    app: { url: "https://ollama.com/download", steps: "Install Ollama, download a model that can use tools, and leave Ollama open." },
    cost: "Free. Good answers need a strong graphics card.",
    tip: "In Ollama's settings, set the context length to 64k if your PC can handle it, and at least 32k. With less, it forgets what it just read.",
  },
  {
    id: "gemini",
    label: "Google Gemini",
    blurb: "Google's models",
    icon: Gem,
    to: "Google",
    keys: { url: "https://aistudio.google.com/apikey", steps: "Sign in, select Create API key, and copy it." },
    cost: "Google sets the price and the free limits for your account.",
  },
  {
    id: "openrouter",
    label: "OpenRouter",
    blurb: "Hundreds of models, one key",
    icon: Waypoints,
    to: "OpenRouter and the model's host",
    keys: { url: "https://openrouter.ai/settings/keys", steps: "Sign in, create a key, and copy it." },
    cost: "Paid from your OpenRouter credit, by the amount you ask.",
  },
  {
    id: "ollama-cloud",
    label: "Ollama Cloud",
    blurb: "Ollama's hosted models",
    icon: Cloud,
    to: "Ollama",
    keys: { url: "https://ollama.com/settings/keys", steps: "Sign in, add an API key, and copy it." },
    cost: "Uses your Ollama account's cloud plan.",
  },
  {
    id: "lmstudio",
    label: "LM Studio",
    blurb: "Free, runs on this PC",
    icon: Monitor,
    to: "LM Studio on this PC",
    app: { url: "https://lmstudio.ai/download", steps: "Install LM Studio, load a model that can use tools, and start its server on the Developer page." },
    cost: "Free. Good answers need a strong graphics card.",
    tip: "Load the model with a context length of at least 32k. With less, it forgets what it just read.",
  },
  {
    id: "custom",
    label: "Another server",
    blurb: "Any OpenAI-compatible address",
    icon: Server,
    to: "your server",
  },
];

/** The ones most players have. The rest sit under "More services". */
export const FIRST_CHOICES = 4;

export function providerInfo(id: AssistantProvider): ProviderInfo {
  return providers.find((provider) => provider.id === id)!;
}

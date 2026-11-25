// Ask Hearth panel state. The Rust side owns the key, the transcript, and the
// tool loop. This module only mirrors what the commands return.

import { api, errorText, listen, type AssistantChat, type AssistantItem, type AssistantModel, type AssistantProvider, type AssistantStatus } from "./api";
import { app } from "./state.svelte";

export type Segment =
  | { kind: "text"; text: string }
  | { kind: "mod"; id: number; label: string }
  | { kind: "issue"; id: string; label: string };

/** Splits assistant text into words and mod / health chips. The label is after the last `|`. */
export function segments(text: string): Segment[] {
  const out: Segment[] = [];
  let rest = text;
  while (rest.length) {
    const start = rest.indexOf("[[");
    if (start < 0) {
      out.push({ kind: "text", text: rest });
      break;
    }
    const end = rest.indexOf("]]", start + 2);
    if (end < 0) {
      out.push({ kind: "text", text: rest });
      break;
    }
    if (start > 0) out.push({ kind: "text", text: rest.slice(0, start) });
    const chip = parseChip(rest.slice(start + 2, end));
    out.push(chip ?? { kind: "text", text: rest.slice(start, end + 2) });
    rest = rest.slice(end + 2);
  }
  return out;
}

function parseChip(body: string): Segment | null {
  const colon = body.indexOf(":");
  if (colon < 1) return null;
  const kind = body.slice(0, colon);
  const rest = body.slice(colon + 1);
  const bar = rest.lastIndexOf("|");
  if (bar <= 0) return null;
  const id = rest.slice(0, bar);
  const label = rest.slice(bar + 1).trim();
  if (!label) return null;
  if (kind === "mod") {
    const num = Number(id);
    if (!Number.isInteger(num) || num < 1) return null;
    return { kind: "mod", id: num, label };
  }
  if (kind === "issue") return { kind: "issue", id, label };
  return null;
}

export const assistantProviders: Record<AssistantProvider, { label: string; destination: string; keys?: string }> = {
  anthropic: {
    label: "Claude",
    destination: "Sent to Anthropic and billed to your Anthropic account.",
    keys: "https://console.anthropic.com/settings/keys",
  },
  openai: {
    label: "OpenAI",
    destination: "Sent to OpenAI under your account. OpenAI bills for API use.",
    keys: "https://platform.openai.com/api-keys",
  },
  openrouter: {
    label: "OpenRouter",
    destination: "Sent to OpenRouter and the model host it selects under your OpenRouter account.",
    keys: "https://openrouter.ai/settings/keys",
  },
  gemini: {
    label: "Google Gemini",
    destination: "Sent to Google under your Gemini API account.",
    keys: "https://aistudio.google.com/apikey",
  },
  ollama: {
    label: "Ollama",
    destination: "Sent to Ollama on this PC. Use a local model to keep messages on this PC.",
  },
  lmstudio: {
    label: "LM Studio",
    destination: "Sent to LM Studio on this PC. Use a local model to keep messages on this PC.",
  },
  custom: {
    label: "Custom",
    destination: "Sent to the server at the base URL you enter.",
  },
};

class Assistant {
  open = $state(false);
  hasKey = $state(false);
  provider = $state<AssistantProvider>("anthropic");
  customBase = $state("");
  model = $state("claude-opus-5-5");
  models = $state<AssistantModel[]>([]);
  configuring = $state(false);
  local = $derived(this.provider === "ollama" || this.provider === "lmstudio");
  canChooseModel = $derived(this.hasKey || this.local || (this.provider === "custom" && !!this.customBase));
  ready = $derived(this.canChooseModel && !!this.model);
  transcript = $state<AssistantItem[]>([]);
  pending = $state(false);
  busy = $state(false);
  error = $state<string | null>(null);
  draftText = $state("");
  draftThinking = $state("");
  draftTool = $state<string | null>(null);
  /** A question offered from elsewhere in the app (an error, a health issue).
   *  The panel puts it in the message box for the user to edit and send. */
  suggestion = $state("");
  /** Mod row to ring after a chip click. */
  highlightMod = $state<number | null>(null);
  /** Bumped so a slow reload can't overwrite a send that started later. */
  #epoch = 0;
  #refreshAfterTurn = false;

  setOpen(open: boolean) {
    this.open = open;
    app.assistantOpen = open;
  }

  toggle() {
    this.setOpen(!this.open);
  }

  /** Open the panel with a ready-made question about a problem. Never sends
   *  by itself: the user reviews it first (and it may cost them API usage). */
  askAbout(question: string) {
    app.healthOpen = false;
    this.suggestion = question;
    this.setOpen(true);
  }

  applyStatus(status: AssistantStatus) {
    const changed = this.provider !== status.provider || this.customBase !== status.customBase;
    this.provider = status.provider;
    this.customBase = status.customBase;
    this.hasKey = status.hasKey;
    this.model = status.model;
    if (changed || !this.models.length) this.models = status.models;
  }

  applyChat(chat: AssistantChat) {
    this.transcript = chat.transcript;
    this.pending = chat.pending;
  }

  async refresh() {
    if (this.busy || this.configuring) {
      this.#refreshAfterTurn = true;
      return;
    }
    const epoch = ++this.#epoch;
    try {
      const status = await api.assistantStatus();
      const chat = await api.assistantLoad();
      if (epoch !== this.#epoch) return;
      this.applyStatus(status);
      this.applyChat(chat);
    } catch (e) {
      if (epoch === this.#epoch) this.error = errorText(e);
    }
  }

  async configure(action: () => Promise<void>) {
    if (this.configuring || this.busy) return false;
    ++this.#epoch;
    this.configuring = true;
    this.error = null;
    try {
      await action();
      return true;
    } catch (e) {
      this.error = errorText(e);
      return false;
    } finally {
      this.configuring = false;
      if (this.#refreshAfterTurn) {
        this.#refreshAfterTurn = false;
        void this.refresh();
      }
    }
  }

  saveKey(typed: string) {
    return this.configure(async () => {
      this.applyStatus(await api.assistantSaveKey(this.provider, typed));
    });
  }

  removeKey() {
    return this.configure(async () => {
      this.applyStatus(await api.assistantRemoveKey(this.provider));
      this.models = [];
    });
  }

  setModel(id: string) {
    return this.configure(async () => {
      this.applyStatus(await api.assistantSetModel(this.provider, id));
    });
  }

  setProvider(provider: AssistantProvider, customBase?: string) {
    return this.configure(async () => {
      this.applyStatus(await api.assistantSetProvider(provider, customBase));
      this.applyChat(await api.assistantLoad());
    });
  }

  fetchModels() {
    return this.configure(async () => {
      const models = await api.assistantModels(this.provider);
      if (!models.length) throw new Error("The provider returned no models. Enter a model ID below.");
      this.models = models;
    });
  }

  async newChat() {
    if (this.busy || this.configuring) return;
    const epoch = ++this.#epoch;
    this.error = null;
    try {
      const chat = await api.assistantNewChat();
      if (epoch !== this.#epoch) return;
      this.applyChat(chat);
      this.draftText = "";
      this.draftThinking = "";
      this.draftTool = null;
    } catch (e) {
      this.error = errorText(e);
    }
  }

  async send(text: string) {
    const trimmed = text.trim();
    if (!trimmed || this.busy || this.pending || !this.ready || this.configuring) return;
    const epoch = ++this.#epoch;
    this.busy = true;
    this.error = null;
    this.draftText = "";
    this.draftThinking = "";
    this.draftTool = null;
    let unlisten: (() => void) | undefined;
    try {
      unlisten = await listen<{ kind: string; text: string }>("assistant-delta", (delta) => {
        if (delta.kind === "text") this.draftText += delta.text;
        else if (delta.kind === "thinking") this.draftThinking += delta.text;
        else if (delta.kind === "tool") this.draftTool = delta.text;
      });
      const chat = await api.assistantSend(trimmed);
      if (epoch === this.#epoch) this.applyChat(chat);
    } catch (e) {
      if (epoch !== this.#epoch) return;
      this.error = errorText(e);
      try {
        const chat = await api.assistantLoad();
        if (epoch === this.#epoch) this.applyChat(chat);
      } catch {
        /* the optimistic line stays if the reload also fails */
      }
    } finally {
      unlisten?.();
      this.draftText = "";
      this.draftThinking = "";
      this.draftTool = null;
      this.busy = false;
      if (this.#refreshAfterTurn) {
        this.#refreshAfterTurn = false;
        void this.refresh();
      }
    }
  }

  async decide(toolUseId: string, approve: boolean) {
    if (this.busy || this.configuring || !toolUseId) return;
    const epoch = ++this.#epoch;
    this.busy = true;
    this.error = null;
    this.draftText = "";
    this.draftThinking = "";
    this.draftTool = null;
    let unlisten: (() => void) | undefined;
    try {
      unlisten = await listen<{ kind: string; text: string }>("assistant-delta", (delta) => {
        if (delta.kind === "text") this.draftText += delta.text;
        else if (delta.kind === "thinking") this.draftThinking += delta.text;
        else if (delta.kind === "tool") this.draftTool = delta.text;
      });
      const chat = await api.assistantDecide(toolUseId, approve);
      if (epoch === this.#epoch) this.applyChat(chat);
    } catch (e) {
      if (epoch === this.#epoch) this.error = errorText(e);
    } finally {
      unlisten?.();
      this.draftText = "";
      this.draftThinking = "";
      this.draftTool = null;
      this.busy = false;
      if (this.#refreshAfterTurn) {
        this.#refreshAfterTurn = false;
        void this.refresh();
      }
    }
  }

  async stop() {
    try {
      await api.assistantStop();
    } catch (e) {
      this.error = errorText(e);
    }
  }

  showMod(id: number) {
    this.highlightMod = id;
    app.view = "mods";
    app.healthOpen = false;
    queueMicrotask(() => document.getElementById(`mod-${id}`)?.scrollIntoView({ block: "center" }));
  }

  showIssue(id: string) {
    app.healthOpen = true;
    queueMicrotask(() => document.getElementById(`issue-${id}`)?.scrollIntoView({ block: "center" }));
  }
}

export const assistant = new Assistant();

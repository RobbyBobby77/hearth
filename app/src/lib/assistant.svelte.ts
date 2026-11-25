// Ask Hearth panel state. The Rust side owns the key, the transcript, and the
// tool loop. This module only mirrors what the commands return.

import { api, errorText, listen, type AssistantChat, type AssistantItem, type AssistantStatus } from "./api";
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

class Assistant {
  open = $state(false);
  hasKey = $state(false);
  model = $state("claude-opus-5-5");
  models = $state<{ id: string; blurb: string }[]>([
    { id: "claude-opus-5-5", blurb: "most capable" },
    { id: "claude-sonnet-5-5", blurb: "faster, cheaper" },
    { id: "claude-haiku-5-5", blurb: "fastest, cheapest" },
  ]);
  transcript = $state<AssistantItem[]>([]);
  pending = $state(false);
  busy = $state(false);
  error = $state<string | null>(null);
  draftText = $state("");
  draftThinking = $state("");
  draftTool = $state<string | null>(null);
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

  applyStatus(status: AssistantStatus) {
    this.hasKey = status.hasKey;
    this.model = status.model;
    this.models = status.models.length ? status.models : this.models;
  }

  applyChat(chat: AssistantChat) {
    this.transcript = chat.transcript;
    this.pending = chat.pending;
  }

  async refresh() {
    if (this.busy) {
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

  async saveKey(typed: string) {
    this.error = null;
    try {
      this.applyStatus(await api.assistantSaveKey(typed));
      return true;
    } catch (e) {
      this.error = errorText(e);
      return false;
    }
  }

  async removeKey() {
    this.error = null;
    try {
      this.applyStatus(await api.assistantRemoveKey());
    } catch (e) {
      this.error = errorText(e);
    }
  }

  async setModel(id: string) {
    this.error = null;
    try {
      this.applyStatus(await api.assistantSetModel(id));
    } catch (e) {
      this.error = errorText(e);
    }
  }

  async newChat() {
    if (this.busy) return;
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
    if (!trimmed || this.busy || this.pending || !this.hasKey) return;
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
    if (this.busy || !toolUseId) return;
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

// Ask Hearth's state. Rust owns the key, the saved chat and the tool loop.
// This mirrors what its commands return and what streams in meanwhile.

import {
  api, errorText, isTauri, listen,
  type AssistantCard, type AssistantChat, type AssistantConnection, type AssistantDelta, type AssistantItem,
  type AssistantModel, type AssistantProvider, type AssistantStatus,
} from "./api";
import { nexusSearch } from "./assistantText";
import { app } from "./state.svelte";

class Assistant {
  status = $state<AssistantStatus>({ provider: null, model: null, customBase: "", saved: [], ready: false });
  /** Model lists that have loaded, by service. */
  models = $state<Partial<Record<AssistantProvider, AssistantModel[]>>>({});
  /** The setup screen is open over a chat, to change the service or the model. */
  choosing = $state(false);
  items = $state<AssistantItem[]>([]);
  /** What came in since the player's last message, until the answer is complete. */
  draft = $state<AssistantItem[]>([]);
  /** A card waits for the player. */
  pending = $state(false);
  busy = $state(false);
  error = $state<string | null>(null);
  /** The text in the message box. */
  question = $state("");
  /** Bumped to put the cursor in the message box. */
  focusRequest = $state(0);
  /** The mod row to ring after its button was pressed in a chat. */
  highlightMod = $state<number | null>(null);
  card = $derived.by(() => {
    const item = this.items.find((item) => item.kind === "card" && item.card.state === "pending");
    return item?.kind === "card" ? item.card : null;
  });
  /** Bumped so a slow reload can't replace something newer. */
  #epoch = 0;
  #refreshLater = false;
  #highlight: ReturnType<typeof setTimeout> | undefined;

  get open() {
    return app.assistantOpen;
  }

  setOpen(open: boolean) {
    app.assistantOpen = open;
    if (!open) this.choosing = false;
  }

  toggle() {
    this.setOpen(!this.open);
  }

  /** Opens the panel with a question ready to send. The player sends it
   *  themselves: it may cost them API use, and they may want to add to it. */
  askAbout(question: string) {
    app.healthOpen = false;
    this.choosing = false;
    this.question = question;
    this.setOpen(true);
    this.focusRequest++;
  }

  #applyChat(chat: AssistantChat) {
    this.items = chat.items;
    this.pending = chat.pending;
  }

  async refresh() {
    if (this.busy) {
      this.#refreshLater = true;
      return;
    }
    const epoch = ++this.#epoch;
    try {
      const [status, chat] = await Promise.all([api.assistantStatus(), api.assistantLoad()]);
      if (epoch !== this.#epoch) return;
      this.status = status;
      this.#applyChat(chat);
      this.error = null;
    } catch (e) {
      if (epoch === this.#epoch) this.error = errorText(e);
    }
  }

  // ---- service and model -------------------------------------------------
  // These throw. The setup screen shows the reason next to what was pressed.

  async connect(provider: AssistantProvider, key: string, clipboard: boolean, base: string): Promise<AssistantConnection> {
    const connection = await api.assistantConnect(provider, key, clipboard, base);
    this.status = connection.status;
    this.models[provider] = connection.models;
    return connection;
  }

  async disconnect(provider: AssistantProvider) {
    this.status = await api.assistantDisconnect(provider);
    delete this.models[provider];
  }

  async loadModels(provider: AssistantProvider) {
    this.models[provider] = await api.assistantModels(provider);
  }

  async setModel(provider: AssistantProvider, model: string) {
    this.status = await api.assistantSetModel(provider, model);
  }

  // ---- chat ---------------------------------------------------------------

  async newChat() {
    if (this.busy) return;
    const epoch = ++this.#epoch;
    this.error = null;
    try {
      const chat = await api.assistantNewChat();
      if (epoch === this.#epoch) this.#applyChat(chat);
      this.focusRequest++;
    } catch (e) {
      this.error = errorText(e);
    }
  }

  /** Sending while a card waits says no to it, with the text as the reason. */
  async send(text = this.question) {
    const asked = text.trim();
    if (!asked || this.busy || !this.status.ready) return;
    this.question = "";
    const answered = await this.#turn(() => api.assistantSend(asked), asked);
    // A question that got no answer goes back in the box, unless the player
    // has started another one.
    const kept = this.items.some((item) => item.kind === "user" && item.text === asked);
    if (!answered && !kept && !this.question) this.question = asked;
  }

  /** Says yes to a card, after asking for the file or folder it needs. */
  async approve(card: AssistantCard, path: string | null = null) {
    if (this.busy || card.state !== "pending") return;
    if (card.pick && !path) {
      path = await this.#pick(card.pick);
      if (!path || this.busy) return;
    }
    await this.#turn(() => api.assistantDecide(card.id, true, path));
  }

  async decline(card: AssistantCard) {
    if (this.busy || card.state !== "pending") return;
    await this.#turn(() => api.assistantDecide(card.id, false, null));
  }

  async stop() {
    this.focusRequest++;
    try {
      await api.assistantStop();
    } catch (e) {
      this.error = errorText(e);
    }
  }

  async #turn(run: () => Promise<AssistantChat>, asked?: string) {
    const epoch = ++this.#epoch;
    this.busy = true;
    this.error = null;
    // The button that was pressed goes away, and the keyboard shouldn't go with it.
    this.focusRequest++;
    this.draft = asked ? [{ kind: "user", text: asked }] : [];
    let unlisten: (() => void) | undefined;
    try {
      unlisten = await listen<AssistantDelta>("assistant-delta", (delta) => this.#stream(delta));
      const chat = await run();
      if (epoch === this.#epoch) this.#applyChat(chat);
      return true;
    } catch (e) {
      this.error = errorText(e);
      const chat = await api.assistantLoad().catch(() => null);
      if (chat && epoch === this.#epoch) this.#applyChat(chat);
      return false;
    } finally {
      unlisten?.();
      this.draft = [];
      this.busy = false;
      if (this.#refreshLater) {
        this.#refreshLater = false;
        void this.refresh();
      }
    }
  }

  #stream(delta: AssistantDelta) {
    if (delta.kind === "tool") {
      this.draft.push({ kind: "tool", text: delta.text, skill: delta.skill });
      return;
    }
    const kind = delta.kind === "text" ? "assistant" : "thinking";
    const last = this.draft.at(-1);
    if (last?.kind === kind) last.text += delta.text;
    else this.draft.push({ kind, text: delta.text });
  }

  async #pick(what: "folder" | "archive"): Promise<string | null> {
    if (!isTauri) return what === "folder" ? "D:\\Games\\Example Quest" : "D:\\Downloads\\Better Lanterns 1.2.zip";
    const picked = await app.guard("Couldn't open the file picker", async () => {
      const { open } = await import("@tauri-apps/plugin-dialog");
      return what === "folder"
        ? open({ directory: true, title: "Where is the game installed?" })
        : open({ title: "Choose a mod to look at", filters: [{ name: "Mods", extensions: ["zip", "7z", "rar"] }] });
    });
    return typeof picked === "string" ? picked : null;
  }

  // ---- buttons inside answers --------------------------------------------

  showMod(id: number) {
    this.highlightMod = id;
    app.view = "mods";
    app.healthOpen = false;
    setTimeout(() => document.getElementById(`mod-${id}`)?.scrollIntoView({ block: "center" }));
    clearTimeout(this.#highlight);
    this.#highlight = setTimeout(() => (this.highlightMod = null), 6000);
  }

  showIssue(id: string) {
    app.healthOpen = true;
    setTimeout(() => document.getElementById(`issue-${id}`)?.scrollIntoView({ block: "center" }));
  }

  searchNexus(words: string) {
    app.browserTarget = nexusSearch(words);
    app.view = "browse";
  }

  async openGame(id: string, path: string) {
    const game = app.state?.games.find((game) => game.id === id);
    const opened = game?.managed ? await app.setGame(id) : await app.manageGame(id, path);
    if (!opened) return;
    app.view = "mods";
    this.focusRequest++;
  }
}

export const assistant = new Assistant();

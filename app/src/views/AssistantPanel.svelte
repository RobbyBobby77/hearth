<script lang="ts">
  import { FolderSearch, LoaderCircle, MessageCircle, Send, Sparkles, X } from "@lucide/svelte";
  import { tick } from "svelte";
  import { api, errorText, type AssistantMessage, type SetupAdvice } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import { app } from "../lib/state.svelte";

  // Only the opt-in is saved. The transcript and file lists live in this window.
  let enabled = $state<boolean | null>(null);
  let saving = $state(false);
  let mode = $state<"chat" | "setup">("chat");
  let busy = $state(false);
  let error = $state("");
  let messages = $state<AssistantMessage[]>([]);
  let draft = $state("");
  let question = $state<HTMLTextAreaElement>();
  let transcript = $state<HTMLDivElement>();
  let game = $state("");
  let archive = $state("");
  let instructions = $state("");
  let advice = $state<SetupAdvice | null>(null);
  let result = $state<HTMLDivElement>();
  const limit = 12000;
  const setupLength = $derived(game.length + archive.length + instructions.length);
  const chat = $derived(mode === "chat");
  let request = 0;

  $effect(() => {
    if (!app.assistantOpen || enabled !== null) return;
    error = "";
    api.assistantEnabled().then((on) => (enabled = on)).catch((e) => (error = errorText(e)));
  });

  function close() {
    app.assistantOpen = false;
  }

  function clear() {
    messages = [];
    draft = "";
    game = archive = instructions = "";
    advice = null;
    error = "";
  }

  async function setEnabled(on: boolean) {
    if (saving) return;
    saving = true;
    error = "";
    try {
      await api.assistantSetEnabled(on);
      // Ignore any reply already in flight when the user turned it off.
      ++request;
      busy = false;
      clear();
      mode = "chat";
      enabled = on;
      await tick();
      question?.focus();
    } catch (e) {
      error = errorText(e);
    } finally {
      saving = false;
    }
  }

  // Keep the most recent complete exchanges. Never cut a path, instruction
  // or question in half to make room for another message.
  function context() {
    const recent = messages.slice(-11);
    while (recent.reduce((sum, m) => sum + m.content.length, 0) > limit) recent.splice(0, 2);
    return recent;
  }

  async function send() {
    const content = draft.trim();
    if (!enabled || busy || saving || !content || content.length > limit) return;
    const ticket = ++request;
    busy = true;
    error = "";
    draft = "";
    messages.push({ role: "user", content });
    try {
      const reply = await api.assistantChat(context());
      if (ticket === request) messages.push({ role: "assistant", content: reply });
    } catch (e) {
      if (ticket !== request) return;
      messages.pop();
      draft = content;
      error = errorText(e);
    } finally {
      if (ticket === request) busy = false;
    }
  }

  $effect(() => {
    messages.length;
    if (transcript) transcript.scrollTop = transcript.scrollHeight;
  });

  function example() {
    game = "Meadow.exe\nMods/";
    archive = "Mods/BlueSky/sky.png";
    instructions = "Place the BlueSky folder inside the game's Mods folder.";
  }

  async function check() {
    if (!enabled || busy || saving || !game.trim() || !archive.trim() || setupLength > limit) return;
    const ticket = ++request;
    busy = true;
    error = "";
    advice = null;
    try {
      const reply = await api.assistantSetup({
        game: game.trim(), archive: archive.trim(), instructions: instructions.trim(),
      });
      if (ticket === request) advice = reply;
    } catch (e) {
      if (ticket === request) error = errorText(e);
    } finally {
      if (ticket === request) {
        busy = false;
        await tick();
        result?.scrollIntoView({ block: "nearest" });
      }
    }
  }
</script>

<Modal open={app.assistantOpen} onclose={close} labelledby="assistant-title" width="580px">
  <header class="flex shrink-0 items-center gap-3 border-b border-line px-5 py-4">
    <div class="grid h-9 w-9 place-items-center rounded-lg bg-ember-lo text-ember">
      <Sparkles size={18} />
    </div>
    <div class="flex-1">
      <h2 id="assistant-title" class="font-display text-[16px] font-semibold">Ask Hearth</h2>
      <p class="text-[12px] text-dim">Qwen3.5 2B · Local AI · Experimental</p>
    </div>
    <button class="btn btn-ghost h-8 w-8 justify-center p-0" aria-label="Close Ask Hearth" onclick={close}>
      <X size={16} />
    </button>
  </header>

  {#if !enabled}
    <div class="min-h-0 overflow-y-auto p-5 leading-relaxed">
      <h3 class="font-medium">Get help with mods, even for games Hearth doesn’t support yet.</h3>
      <p class="mt-1 text-dim">
        Ask a question or compare a mod’s files with your game’s folders. Only text you enter here goes to
        Ollama on this PC. Ask Hearth can’t scan or change your files.
      </p>
      <div class="my-4 rounded-[10px] border border-line bg-surface p-4">
        <h3 class="font-semibold">Set up once</h3>
        <p class="mt-1 text-dim">Install and start Ollama. Run this in a terminal to download the model.</p>
        <code class="mt-2 block rounded-md bg-bg px-3 py-2 text-[13px] select-text">ollama pull qwen3.5:2b</code>
      </div>
      <p class="text-[12.5px] text-dim">
        No cloud account needed. Hearth remembers your choice and clears the conversation when you quit or turn this off.
        Leave out personal details, passwords, keys and content from Nexus Mods.
      </p>
      {#if error}<p role="alert" class="mt-3 text-bad">{error}</p>{/if}
      <div class="mt-5 flex justify-end gap-2">
        <button class="btn btn-ghost" onclick={close}>Cancel</button>
        <button class="btn btn-primary" disabled={saving || enabled === null} onclick={() => setEnabled(true)}>
          Turn on Ask Hearth
        </button>
      </div>
    </div>
  {:else}
    <div class="flex shrink-0 items-center gap-1 px-5 pt-4">
      <button class="btn {chat ? 'bg-ember-lo text-ember' : 'btn-ghost'}" aria-pressed={chat}
        disabled={busy || saving} onclick={() => { mode = "chat"; error = ""; }}>
        <MessageCircle size={15} /> Chat
      </button>
      <button class="btn {chat ? 'btn-ghost' : 'bg-ember-lo text-ember'}" aria-pressed={!chat}
        disabled={busy || saving} onclick={() => { mode = "setup"; error = ""; }}>
        <FolderSearch size={15} /> Check a setup
      </button>
      <button class="btn btn-ghost ml-auto text-[12.5px]" disabled={busy || saving} onclick={clear}>Clear all</button>
    </div>

    {#if chat}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users can scroll through the chat.) -->
      <div class="focus-inset my-2 flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-5 py-2 select-text"
        role="log" aria-label="Conversation" tabindex="0" bind:this={transcript}>
        {#if messages.length === 0}
          <div class="flex min-h-32 flex-col justify-center gap-1 px-3 text-center">
            <h3 class="font-display text-[16px] font-semibold">What are you trying to mod?</h3>
            <p class="mx-auto max-w-sm text-[13px] text-dim">Describe a warning or ask about a missing mod loader. Ask Hearth only sees what you type here.</p>
          </div>
        {/if}
        {#each messages as message, i (i)}
          {@const user = message.role === "user"}
          <p class="shrink-0 rounded-[10px] px-3 py-2 text-[13px] leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere] {user ? 'ml-10 self-end bg-raised' : 'mr-10 self-start bg-surface'}"><span class="sr-only">{user ? "You" : "Hearth"}: </span>{message.content}</p>
        {/each}
      </div>
      <div class="shrink-0 px-5 pb-3">
        <textarea class="field h-20 w-full resize-none py-2" aria-label="Your question" placeholder="Ask about modding…"
          bind:value={draft} bind:this={question} readonly={busy || saving} spellcheck="false"
          onkeydown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
              e.preventDefault();
              void send();
            }
          }}></textarea>
        <div class="mt-1 flex items-center justify-between gap-2">
          {#if draft.length > limit}
            <p role="alert" class="text-[12px] text-bad">Shorten your question to 12,000 characters.</p>
          {:else}
            <p class="text-[12px] text-dim">Enter sends · Shift+Enter adds a line</p>
          {/if}
          <button class="btn btn-primary" disabled={busy || saving || !draft.trim() || draft.length > limit}
            onclick={() => { question?.focus(); void send(); }}><Send size={14} /> Send</button>
        </div>
      </div>
    {:else}
      <div class="min-h-0 overflow-y-auto px-5 py-4">
        <p class="mb-3 text-[13px] text-dim">
          List game folders and archive files, one relative path per line. End folder names with <code>/</code>.
          Use your own examples and leave out personal paths and content from Nexus Mods.
        </p>
        <div class="grid grid-cols-2 gap-3">
          <label class="min-w-0 font-medium">Game folder
            <textarea class="field mt-1 h-28 w-full resize-none py-2 font-mono text-[12.5px] font-normal"
              placeholder={"Meadow.exe\nMods/"} bind:value={game} spellcheck="false" readonly={busy || saving} oninput={() => (advice = null)}></textarea>
          </label>
          <label class="min-w-0 font-medium">Mod archive
            <textarea class="field mt-1 h-28 w-full resize-none py-2 font-mono text-[12.5px] font-normal"
              placeholder="Mods/BlueSky/sky.png" bind:value={archive} spellcheck="false" readonly={busy || saving} oninput={() => (advice = null)}></textarea>
          </label>
        </div>
        <label class="mt-2 block font-medium">Install instructions <span class="font-normal text-dim">(optional)</span>
          <textarea class="field mt-1 h-16 w-full resize-none py-2 font-normal" placeholder="Describe the installation in your own words."
            bind:value={instructions} spellcheck="false" readonly={busy || saving} oninput={() => (advice = null)}></textarea>
        </label>
        {#if setupLength > limit}
          <p role="alert" class="text-[12px] text-bad">Shorten these fields to 12,000 characters in total.</p>
        {/if}
        <div class="mt-2 flex items-center justify-end gap-2">
          {#if !game && !archive && !instructions}
            <button class="btn btn-ghost mr-auto" onclick={example}>Use an example</button>
          {/if}
          <button class="btn btn-primary" disabled={busy || saving || !game.trim() || !archive.trim() || setupLength > limit}
            onclick={check}>Check folders</button>
        </div>
        <div role="status" bind:this={result}>
          {#if advice}
            <div class="mt-3 rounded-[10px] border border-line bg-surface p-3 text-[13px] [overflow-wrap:anywhere] select-text">
              {#if advice.decision === "suggest" && advice.folder}
                <h3 class="font-semibold">Suggested folder</h3>
                <code class="mt-1 block text-ember">{advice.folder}</code>
              {:else}
                <h3 class="font-semibold text-warn">Check manually</h3>
              {/if}
              <p class="mt-1 whitespace-pre-wrap text-dim">{advice.reason}</p>
            </div>
          {/if}
        </div>
      </div>
    {/if}
    {#if busy}
      <p role="status" class="flex items-center gap-2 px-5 pb-3 text-dim"><LoaderCircle size={14} class="animate-spin" /> Waiting for Ollama…</p>
    {:else if error}
      <p role="alert" class="px-5 pb-3 text-bad">{error}</p>
    {/if}
    <footer class="flex shrink-0 items-center justify-between gap-3 border-t border-line px-5 py-2 text-[12px] text-dim">
      <span>Suggestions can be wrong. Ask Hearth can’t change your files.</span>
      <button class="btn btn-ghost" disabled={saving} onclick={() => setEnabled(false)}>Turn off Ask Hearth</button>
    </footer>
  {/if}
</Modal>

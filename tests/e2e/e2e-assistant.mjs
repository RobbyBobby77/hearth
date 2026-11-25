// Ask Hearth e2e against the fake Anthropic server and the fake Nexus server.
// Usage: node e2e-assistant.mjs <fixture dir> <screenshot dir> <hearth-app.exe> [app pid]
import { connectDesktop } from "./desktop.mjs";
import { mockAnthropicUrl as ANTHROPIC, mockNexusUrl as MOCK } from "./ports.mjs";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots] = process.argv.slice(2);
const reportCrash = (error) => {
  const text = error?.stack || String(error);
  try {
    fs.writeFileSync(path.join(shots || ".", "assistant-e2e-error.txt"), text);
  } catch {
    // The suite log is the backup.
  }
  console.log(text);
  process.exit(1);
};
process.on("uncaughtException", reportCrash);
process.on("unhandledRejection", reportCrash);
const game = path.join(fixture, "game", "Skyrim Special Edition");
const archives = path.join(fixture, "archives");
const chatFile = path.join(fixture, "hearth-data", "assistant", "skyrimse.json");
const KEY = "sk-ant-e2e-assistant-key-0123456789";
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};

const { browser, page } = await connectDesktop();
const shot = (name) => page.screenshot({ path: path.join(shots, `${name}.png`) });
const hearth = (fn, arg) => page.evaluate(fn, arg);
const ask = (fn, arg) => page.evaluate(fn, arg);
const invoke = (cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
const settle = (ms = 400) => page.waitForTimeout(ms);
const panel = () => page.getByRole("dialog", { name: "Ask Hearth" });

async function waitIdle(timeout = 90000) {
  const t0 = Date.now();
  for (;;) {
    const busy = await ask(() => window.__assistant.busy);
    if (!busy) return;
    if (Date.now() - t0 > timeout) {
      const transcript = await ask(() => window.__assistant.transcript);
      console.log("  transcript:", JSON.stringify(transcript));
      throw new Error("Ask Hearth stayed busy");
    }
    await settle(250);
  }
}

const ps = (cmd) => execFileSync("powershell", ["-NoProfile", "-Command", cmd], { encoding: "utf8" });
const clipFile = path.join(fixture, "clipboard-backup.txt");

await page.waitForFunction(() => window.__hearth?.ready === true && window.__assistant, null, { timeout: 30000 });
// Credential Manager outlives the sandbox. Drop a key left by an earlier run.
await invoke("assistant_remove_key", {});
check((await page.getByRole("button", { name: "Ask Hearth" }).count()) === 0, "Ask Hearth stays hidden until a game is set up");
await hearth((p) => window.__hearth.manageGame("skyrimse", p), game);
await page.getByRole("button", { name: "Ask Hearth" }).waitFor();
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Better Armor-1234-1-0-1700000000.zip"));
for (let i = 0; i < 100; i++) {
  const busy = await hearth(() => window.__hearth.deploying || window.__hearth.deployDirty);
  if (!busy) break;
  await settle(200);
}
const armor = await hearth(() => window.__hearth.mods.find((m) => m.name === "Better Armor"));
check(!!armor?.id, "Better Armor is installed so the chip has a real id");

await fetch(`${MOCK}/__set?premium=1`);
ps(`Get-Clipboard -Raw | Set-Content -NoNewline -Encoding utf8 -LiteralPath '${clipFile}'`);
try {
  await hearth(() => window.__hearth.connectNexus());
  await settle(300);
  ps("Set-Clipboard -Value 'e2eTestKey0123456789abcdefABCDEF==--e2eIv==--e2eTag=='");
  await hearth(() => window.__hearth.pasteNexusKey());
  await settle(400);
} finally {
  ps(`$t = Get-Content -Raw -Encoding utf8 -LiteralPath '${clipFile}'; if ($t) { Set-Clipboard -Value $t } else { Set-Clipboard -Value ' ' }`);
}
const nexus = await hearth(() => window.__hearth.state.nexus);
check(nexus?.isPremium === true, "Nexus is connected as premium");

await page.getByRole("button", { name: "Ask Hearth" }).click();
await panel().getByText("billed to your Anthropic account").waitFor();
check(await ask(() => window.__hearth.assistantOpen === true && window.__hearth.modalOpen === true), "opening the panel hides the native browser");
await shot("a00-setup");

ps(`Get-Clipboard -Raw | Set-Content -NoNewline -Encoding utf8 -LiteralPath '${clipFile}'`);
try {
  ps("Set-Clipboard -Value 'just some copied text'");
  await panel().getByRole("button", { name: "Paste & save" }).click();
  await settle(300);
  check((await panel().innerText()).includes("That doesn't look like an Anthropic API key."), "a random clipboard is rejected");
  ps(`Set-Clipboard -Value '${KEY}'`);
  await panel().getByRole("button", { name: "Paste & save" }).click();
  await panel().getByText("Ask why the game crashes").waitFor();
} finally {
  ps(`$t = Get-Content -Raw -Encoding utf8 -LiteralPath '${clipFile}'; if ($t) { Set-Clipboard -Value $t } else { Set-Clipboard -Value ' ' }`);
}
check(await ask(() => window.__assistant.hasKey === true), "a plausible key is saved");
check(!(await panel().innerText()).includes(KEY), "the saved key is not shown again");

await panel().getByLabel("Message Ask Hearth").fill("Why does the game crash at the main menu?");
await panel().getByRole("button", { name: "Send" }).click();
// The fake model claims version 1.2; Nexus says file 11 is 1.0. The card must
// describe what will really be downloaded, never the model's wording.
await panel().getByText("Install Better Armor 1.0 from Nexus Mods?").waitFor({ timeout: 90000 });
await waitIdle();
await shot("a01-confirm");
check(!(await panel().innerText()).includes("Better Armor 1.2"), "the confirmation card ignores the model's claimed version");

const shape = await fetch(`${ANTHROPIC}/__last`).then((r) => r.json());
check(shape.headers?.anthropicVersion === "2026-10-21", "request uses anthropic-version 2026-10-21");
check(shape.headers?.anthropicBeta === "server-side-fallback-2026-07-01", "server-side fallbacks are on");
check(shape.headers?.keyLooksPlausible === true, "the saved key is sent only to the fake server");
check(shape.body?.model === "claude-opus-5-5", "default model is claude-opus-5-5");
check(shape.body?.max_tokens === 64000 && shape.body?.stream === true, "the call streams with the fixed token cap");
check(shape.body?.thinking?.type === "adaptive" && shape.body?.thinking?.display === "summarized", "thinking is adaptive and summarized");
check(shape.body?.output_config?.effort === "medium", "effort is medium");
check(shape.body?.cache_control?.type === "ephemeral", "prompt caching is ephemeral");
check(shape.body?.fallbacks === "default", "fallbacks is default");
check(shape.body?.temperature === false && shape.body?.top_p === false && shape.body?.top_k === false && shape.body?.tool_choice === false, "temperature, top_p, top_k, and tool_choice are omitted");
check(shape.body?.systemHasHardlink === true && shape.body?.systemHasGame === true, "the system prompt names the game and hardlink deploy");
check(shape.body?.signatureEchoed === true, "the thinking signature is sent back unchanged");
const tools = shape.body?.tools ?? [];
check(tools.includes("list_mods") && tools.includes("install_nexus_file"), "the tool list includes read and confirm tools");
check(tools.join() === [...tools].sort().join(), "tools are in a stable order");

check(await panel().getByText("Looked at your mods").isVisible(), "the read-only tool shows as a chip");
check(await panel().getByRole("button", { name: "Better Armor" }).isVisible(), "the mod is a chip");
await panel().getByText("Thinking…").first().click();
check((await panel().innerText()).includes("Looking at the installed mods"), "summarized thinking can be opened");
await panel().getByRole("button", { name: "Better Armor" }).click();
await settle(200);
check(
  await ask((id) => window.__hearth.view === "mods" && window.__assistant.highlightMod === id, armor.id),
  "the mod chip jumps to that mod",
);

await panel().getByRole("button", { name: "Cancel" }).click();
await panel().getByText("Okay, leaving that mod alone.").waitFor({ timeout: 90000 });
await waitIdle();
const saved = fs.readFileSync(chatFile, "utf8");
check(saved.includes("sig-e2e-list-01"), "the chat file keeps the thinking signature");
check(saved.includes("The user declined."), "a decline is stored as the tool result");
check((await panel().innerText()).includes("Cancelled"), "the card shows it was cancelled");

// An approval belongs to the profile it was asked in: after switching profile,
// clicking Install on the old card must not run anything.
await panel().getByLabel("Message Ask Hearth").fill("Please install Better Armor");
await panel().getByRole("button", { name: "Send" }).click();
await panel().getByRole("button", { name: "Install" }).waitFor({ timeout: 90000 });
await waitIdle();
const homeProfile = await hearth(() => window.__hearth.game.activeProfile);
await hearth(() => window.__hearth.createProfile("Scope test"));
const otherProfile = await hearth(() => window.__hearth.game.profiles.find((p) => p.name === "Scope test")?.id);
await hearth((id) => window.__hearth.switchProfile(id), otherProfile);
await settle(800);
check((await hearth(() => window.__hearth.game.activeProfile)) === otherProfile, "switched to another profile");
const downloadsBefore = (await invoke("list_downloads", {})).length;
await panel().getByRole("button", { name: "Install" }).click();
await panel().getByText("The earlier confirmation expired").waitFor({ timeout: 30000 });
await waitIdle();
check((await invoke("list_downloads", {})).length === downloadsBefore, "an approval from another profile does not run");
await hearth((id) => window.__hearth.switchProfile(id), homeProfile);
await settle(800);

await panel().getByLabel("Message Ask Hearth").fill("Please install Better Armor");
await panel().getByRole("button", { name: "Send" }).click();
await panel().getByRole("button", { name: "Install" }).waitFor({ timeout: 90000 });
await panel().getByRole("button", { name: "Install" }).click();
await panel().getByText("Download started.").waitFor({ timeout: 90000 });
await waitIdle();
const downloads = await invoke("list_downloads", {});
check(downloads.some((d) => d.nexus?.modId === 1234 && d.nexus?.fileId === 11), "approve starts the Nexus download");

await panel().getByRole("button", { name: "New chat" }).click();
await settle(400);
check((await ask(() => window.__assistant.transcript.length)) === 0, "New chat clears the transcript");
check(!fs.existsSync(chatFile), "New chat deletes the saved conversation");

// Exercise the other wire format through the same desktop, tool host, and verified cards.
await panel().getByRole("button", { name: "Close Ask Hearth" }).click();
await invoke("assistant_set_provider", { provider: "openai" });
await page.getByRole("button", { name: "Ask Hearth" }).click();
await panel().getByLabel("OpenAI API key").fill("sk-e2e-openai-fixture-0123456789");
await panel().getByRole("button", { name: "Paste & save" }).click();
await panel().getByRole("button", { name: "Fetch models" }).click();
await panel().getByLabel("Model", { exact: true }).selectOption("hearth-fixture-model");
await panel().getByLabel("Message Ask Hearth").fill("Review my installed mods");
await panel().getByRole("button", { name: "Send" }).click();
await panel().getByRole("button", { name: "Disable", exact: true }).waitFor({ timeout: 90000 });
await waitIdle();
check(await panel().getByText("Looked at your mods").isVisible(), "OpenAI read-only tool ran");
check((await hearth((id) => window.__hearth.mods.find((m) => m.id === id)?.enabled, armor.id)) === true,
  "OpenAI mutation waits for an approval");
await panel().getByRole("button", { name: "Cancel", exact: true }).click();
await panel().getByText("The mod is still enabled.").waitFor({ timeout: 90000 });
await waitIdle();
check((await hearth((id) => window.__hearth.mods.find((m) => m.id === id)?.enabled, armor.id)) === true,
  "OpenAI decline leaves the mod enabled");

await panel().getByLabel("Message Ask Hearth").fill("Disable Better Armor");
await panel().getByRole("button", { name: "Send" }).click();
await panel().getByRole("button", { name: "Disable", exact: true }).click({ timeout: 90000 });
await panel().getByText("The mod is now disabled.").waitFor({ timeout: 90000 });
await waitIdle();
await page.waitForFunction((id) => window.__hearth.mods.find((m) => m.id === id)?.enabled === false, armor.id);
check(true, "OpenAI approval disables the mod");
const openAiShape = await fetch(ANTHROPIC + "/__last_chat").then((res) => res.json());
check(openAiShape.hasFixtureAuth && openAiShape.stream && openAiShape.tools.includes("set_mod_enabled"),
  "fixture request has bearer auth, streaming, and Hearth tools");
const savedOpenAi = JSON.parse(fs.readFileSync(chatFile, "utf8"));
check(savedOpenAi.transcript.some((item) => item.provider === "openai" && item.model === "hearth-fixture-model"),
  "saved answers record the provider and model");
await invoke("assistant_remove_key", { provider: "openai" });
await invoke("assistant_set_provider", { provider: "anthropic" });
check((await invoke("assistant_load", {})).transcript.length === 0, "switching providers starts a new chat");

await invoke("assistant_remove_key", {});
await invoke("nexus_logout", {});
console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
await browser.close();
process.exit(failures ? 1 : 0);

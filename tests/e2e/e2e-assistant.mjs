// Ask Hearth, from an empty Hearth: connect a service, set up a game Hearth
// doesn't know, then change mods, stop, fail and switch services. The services
// are fake (mock-ai.mjs) and answer from a script.
// Usage: node e2e-assistant.mjs <fixture dir> <screenshot dir> <hearth-app.exe> [app pid]
import { execFile } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { promisify } from "node:util";
import { connectDesktop, sandboxDesktopEnv } from "./desktop.mjs";
import { keys } from "./mock-ai.mjs";
import { mockNexusUrl as MOCK } from "./ports.mjs";

const [fixture, shots, appExe] = process.argv.slice(2);
const quest = path.join(fixture, "Steam", "steamapps", "common", "Example Quest");
const skyrim = path.join(fixture, "game", "Skyrim Special Edition");
const data = path.join(fixture, "hearth-data");
const lanterns = path.join(fixture, "nexusfiles", "Better Lanterns 1.2.zip");
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};

const { browser, page } = await connectDesktop();
page.setDefaultTimeout(30_000);
const panel = page.locator("[data-assistant]");
const hearth = (fn, arg) => page.evaluate(fn, arg);
const shot = (name) => page.screenshot({ path: path.join(shots, `ask-${name}.png`) });
const sent = async () => (await fetch(`${MOCK}/__ai`)).json();
const chats = async () => (await sent()).filter((request) => request.body);
const button = (name) => panel.getByRole("button", { name, exact: true });
const says = (text) => panel.getByText(text).last().waitFor();
const idle = () => page.waitForFunction(() => !window.__assistant.busy);
const deployed = () => page.waitForFunction(() => !window.__hearth.deploying && !window.__hearth.deployDirty);
const card = () => hearth(() => window.__assistant.card);
const items = () => hearth(() => window.__assistant.items);
const files = (folder) => fs.existsSync(folder)
  ? fs.readdirSync(folder, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile())
    .map((entry) => path.relative(folder, path.join(entry.parentPath, entry.name)).replaceAll("\\", "/")).sort()
  : [];
const chatFile = (game) => path.join(data, "assistant", `${game}.json`);

async function ask(question) {
  await panel.getByLabel("Message Ask Firefellow").fill(question);
  await button("Send").click();
}

async function openService(name) {
  await panel.getByRole("button", { name: /^Change the model/ }).click();
  await button("All services").click();
  await panel.getByRole("button", { name }).click();
}

try {
  // ---- connecting ----------------------------------------------------------
  await page.getByRole("button", { name: "Set up", exact: true }).click();
  await panel.getByRole("heading", { name: "Choose an AI service" }).waitFor();
  await shot("01-services");
  await panel.getByRole("button", { name: /^Claude/ }).click();
  const keyBox = panel.getByLabel("Claude API key");
  await keyBox.fill("sk-or-v1-0123456789abcdef");
  await button("Connect").click();
  await says("That looks like a key for OpenRouter.");
  check((await sent()).length === 0, "a key for another company is caught before anything is sent");
  await keyBox.fill("sk-ant-e2e-wrong-0123456789");
  await button("Connect").click();
  await says("Claude didn't accept your API key.");
  check(!fs.existsSync(path.join(fixture, "anthropic-api-key.test-secret")), "a key the service refuses isn't saved");
  await shot("02-wrong-key");

  await keyBox.fill("");
  fs.writeFileSync(path.join(fixture, "clipboard.txt"), `${keys.anthropic}\n`);
  await button("Paste & connect").click();
  await says("What can I help with?");
  check(await panel.getByRole("button", { name: /Claude Opus 5\.6/ }).isVisible(), "the suggested model is chosen");
  check((await panel.innerText()).includes("Goes to Anthropic"), "the panel says who gets the chat");
  await shot("03-ready");

  // ---- a game Hearth doesn't know --------------------------------------------
  const untouched = files(quest);
  await ask("Set up Example Quest for me");
  await says("Choose a mod to look at");
  await idle();
  await shot("04-choose-a-mod");
  for (const step of ["Read the game setup guide", "Looked for the game", "Looked in the game folder"]) {
    check(await panel.getByText(step, { exact: true }).isVisible(), `the chat shows: ${step}`);
  }
  const guide = JSON.stringify((await chats()).at(-1).body.messages);
  check(guide.includes("Set up a game Firefellow doesn't support") && guide.includes("Pick the layout"), "the model read the game setup skill");

  // The system's file picker can't be driven from here, so this is what it returns.
  await hearth((file) => window.__assistant.approve(window.__assistant.card, file), lanterns);
  await says("Set up Example Quest?");
  await idle();
  await shot("05-setup");
  const setup = await card();
  const rows = Object.fromEntries(setup.details.map((row) => [row.label, row.value]));
  check(rows["Game folder"] === quest && rows.Program === "ExampleQuest.exe", "the card names the game's folder and program");
  check(rows["Mods go in"] === "BepInEx/plugins", "mods go in BepInEx/plugins");
  check(rows["Mod loader"] === "BepInEx, you still need to install it", "the card says the mod loader is missing");
  check(rows["Tried with"] === "Better Lanterns 1.2.zip: 1 file, such as BepInEx/plugins/BetterLanterns.dll", "Hearth tried the setup on the mod");
  const heard = JSON.stringify((await chats()).at(-1).body.messages);
  check(heard.includes("is made for BepInEx, but this setup doesn't use BepInEx"), "Hearth sent a wrong suggestion back to the model");
  check((await items()).filter((item) => item.kind === "card").length === 2, "the player never saw the wrong suggestion");
  check(files(quest).join() === untouched.join() && !(await hearth(() => window.__hearth.state.games.some((game) => game.custom))),
    "nothing changed before the player agreed");

  await button("Save this setup").click();
  await says("Set up and ready to open");
  await idle();
  await shot("06-saved");
  check(files(quest).join() === untouched.join(), "saving the setup doesn't touch the game folder");
  await button("Open game").click();
  await page.waitForFunction(() => window.__hearth.game?.name === "Example Quest" && window.__hearth.view === "mods");
  await says("Open in Firefellow now");
  const example = await hearth(() => ({ id: window.__hearth.game.id, custom: window.__hearth.game.custom }));
  check(example.custom && example.id.startsWith("custom-"), "the game opens as an experimental one");
  check(fs.existsSync(chatFile(example.id)), "the chat moves along to the new game");
  await shot("07-opened");

  // Later mods install without the model, also from a Nexus Mods link.
  const answered = (await sent()).length;
  await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("nexus_set_api_key", { key: "e2e-key" }));
  const follow = (link) => promisify(execFile)(appExe, [link], { env: sandboxDesktopEnv(fixture), timeout: 20_000, windowsHide: true });
  await follow("nxm://examplequest/mods/6666/files/66?user_id=1");
  await page.waitForFunction(() => window.__hearth.mods.some((mod) => mod.nexus?.fileId === 66));
  await deployed();
  const added = files(quest).filter((file) => !untouched.includes(file));
  check(added.join() === "BepInEx/plugins/BetterLanterns.dll", `its mods land in the right folder (${added.join() || "nothing"})`);
  check((await sent()).length === answered, "installing a mod doesn't ask the model");

  await follow("nxm://someothergame/mods/1/files/1?user_id=1");
  const toast = page.getByLabel("Notifications");
  await toast.getByText('Firefellow doesn\'t support the game "someothergame" yet.').waitFor();
  await toast.getByRole("button", { name: "Ask Firefellow" }).first().click();
  check((await panel.getByLabel("Message Ask Firefellow").inputValue()).includes("someothergame"), "an error can be handed to Ask Firefellow");
  await panel.getByLabel("Message Ask Firefellow").fill("");
  await page.getByRole("button", { name: "Games", exact: true }).click();
  await page.getByRole("article", { name: "Example Quest" }).getByText("Experimental", { exact: true }).waitFor();
  await shot("08-games");

  // ---- changing mods ----------------------------------------------------------
  await hearth((folder) => window.__hearth.manageGame("skyrimse", folder), skyrim);
  await page.waitForFunction(() => window.__hearth.game?.id === "skyrimse");
  await says("What can I help with?");
  await hearth((file) => window.__hearth.installFiles([file]), path.join(fixture, "archives", "Better Armor-1234-1-0-1700000000.zip"));
  await page.waitForFunction(() => window.__hearth.mods.some((mod) => mod.name === "Better Armor"));
  await deployed();
  const armor = await hearth(() => window.__hearth.mods.find((mod) => mod.name === "Better Armor").id);
  const isOn = () => hearth((id) => window.__hearth.mods.find((mod) => mod.id === id).enabled, armor);
  const plugin = path.join(skyrim, "Data", "BetterArmor.esp");

  await ask("Should I turn off Better Armor?");
  await says("Turn off Better Armor?");
  await idle();
  await panel.getByText("How it got there").click();
  await says("I should look at the installed mods first.");
  await shot("09-change");
  await button("Better Armor").click();
  check(await hearth((id) => window.__hearth.view === "mods" && window.__assistant.highlightMod === id, armor), "a mod in an answer leads to its row");
  await button("Not now").click();
  await says("Okay, I left Better Armor alone.");
  await idle();
  check((await isOn()) && (await panel.getByText("You said no").isVisible()), "a no leaves the mod alone");

  const { headers, body } = (await chats()).at(-1);
  check(headers["anthropic-version"] === "2026-10-21" && headers["anthropic-beta"] === "server-side-fallback-2026-07-01", "Claude gets the current headers");
  check(body.model === "claude-opus-5-6" && body.stream && body.thinking.type === "adaptive" && body.fallbacks === "default", "Claude gets the current settings");
  check(["temperature", "top_p", "top_k", "tool_choice"].every((name) => !(name in body)), "nothing the newest models refuse is sent");
  const offered = body.tools.map((tool) => tool.name);
  check(offered.join() === [...offered].sort().join() && !offered.some((name) => /nexus|delete|run|save/.test(name)), "the tools are in a fixed order and can't delete or run things");

  await ask("Then turn off Better Armor after all");
  await button("Turn off").click();
  await says("Better Armor is off now. Try the game.");
  await idle();
  check(!(await isOn()) && !fs.existsSync(plugin), "a yes turns the mod off and takes it out of the game");

  await ask("Turn Better Armor on again");
  await says("Turn on Better Armor?");
  await idle();
  const profile = await hearth(() => window.__hearth.game.activeProfile);
  await hearth(() => window.__hearth.createProfile("Second"));
  const second = await hearth(() => window.__hearth.game.profiles.find((other) => other.name === "Second").id);
  await hearth((id) => window.__hearth.switchProfile(id), second);
  await says("the suggestion above no longer counts");
  await hearth((id) => window.__hearth.switchProfile(id), profile);
  await page.waitForFunction((id) => window.__hearth.game.activeProfile === id, profile);
  await deployed();
  check(!(await card()) && !(await isOn()), "a question from another profile can't be answered any more");

  // ---- stopping and failing ------------------------------------------------------
  await ask("Take your time and check everything");
  await says("First I look at every single mod");
  await button("Stop").click();
  await says("Stopped.");
  await idle();
  check(await panel.getByText("First I look at every single mod").isVisible(), "stopping keeps what was already written");
  check((await chats()).at(-1).closed, "stopping hangs up on the service");
  await ask("Are you still there?");
  await says("You asked: Are you still there?");
  await idle();

  await fetch(`${MOCK}/__ai?fail=529&times=3`);
  const before = (await items()).length;
  await ask("What changed?");
  await panel.getByRole("alert").getByText("Claude is having trouble right now.").waitFor();
  await shot("10-trouble");
  check((await panel.getByLabel("Message Ask Firefellow").inputValue()) === "What changed?", "a question without an answer goes back in the box");
  check((await items()).length === before, "and isn't kept in the chat");

  // ---- other services ----------------------------------------------------------------
  await openService(/^OpenAI/);
  await panel.getByLabel("OpenAI API key").fill(keys.openai);
  await button("Connect").click();
  await panel.getByRole("button", { name: /GPT-6\.2 Sol/ }).waitFor();
  await ask("Turn Better Armor on again");
  await button("Turn on").click();
  await says("Better Armor is on again.");
  await idle();
  check((await isOn()) && fs.existsSync(plugin), "OpenAI can pick up the chat and change a mod");
  check((await panel.getByText("Claude Opus 5.6", { exact: true }).count()) > 0, "each answer says which model wrote it");
  const openai = (await chats()).at(-1);
  check(openai.path === "/v1/responses" && openai.body.store === false && !JSON.stringify(openai.body).includes("signature-"), "OpenAI isn't asked to keep the chat");
  await shot("11-two-models");

  check(fs.existsSync(chatFile("skyrimse")), "the chat is saved");
  await button("New chat").click();
  await says("What can I help with?");
  check(!fs.existsSync(chatFile("skyrimse")), "a new chat deletes the old one");

  await openService(/^Ollama Free/);
  await button("Connect to Ollama").click();
  await panel.getByRole("button", { name: /qwen3\.5:9b/ }).waitFor();
  check((await panel.innerText()).includes("Stays on this PC"), "the panel says when a chat stays here");
  await ask("Lanterns are my secret hobby");
  await says("They light the way.");
  await idle();
  const ollama = (await chats()).at(-1);
  check(ollama.service === "ollama" && !ollama.headers.authorization, "a model on this PC gets no key");

  await openService(/^Claude/);
  await button("Use Claude").click();
  await panel.getByRole("button", { name: /Claude Opus 5\.6/ }).waitFor();
  await ask("What do you know about me?");
  await says("You asked: What do you know about me?");
  await idle();
  check(!JSON.stringify((await chats()).at(-1).body.messages).includes("secret hobby"), "what a local model heard isn't sent elsewhere");
  check(await panel.getByText("stays on this PC", { exact: false }).last().isVisible(), "and the chat says so");
  await shot("12-back-to-claude");

  // ---- cleaning up ---------------------------------------------------------------------
  const saved = files(data).filter((file) => !file.startsWith("mods/")).map((file) => path.join(data, file));
  const holding = saved.filter((file) => Object.values(keys).some((key) => fs.readFileSync(file).includes(key)));
  check(!holding.length, `no file holds a key${holding.length ? `: ${holding.join()}` : ""}`);
  await panel.getByRole("button", { name: /^Change the model/ }).click();
  await button("Remove key").click();
  await panel.getByLabel("Claude API key").waitFor();
  check(!fs.existsSync(path.join(fixture, "anthropic-api-key.test-secret")), "removing a key deletes it");

  await hearth((id) => window.__hearth.setGame(id), example.id);
  await page.waitForFunction((id) => window.__hearth.game?.id === id, example.id);
  const forget = () => hearth((id) => window.__hearth.removeCustomGame(window.__hearth.state.games.find((game) => game.id === id)), example.id);
  await forget();
  await toast.getByText("still has mods in Firefellow").waitFor();
  await hearth(() => window.__hearth.removeMods([...window.__hearth.mods]));
  await page.waitForFunction(() => window.__hearth.mods.length === 0);
  await deployed();
  check(files(quest).join() === untouched.join(), "the game folder is back to how it was");
  await forget();
  await page.waitForFunction((id) => !window.__hearth.state.games.some((game) => game.id === id), example.id);
  check(!fs.existsSync(chatFile(example.id)), "removing the game removes its chat");

  const everything = (await chats()).map((request) => JSON.stringify(request.body).replaceAll("\\\\", "\\")).join("\n");
  check(!everything.includes(fixture) && !/[\\/]Users[\\/]/i.test(everything), "no folder on this PC was sent to any service");
  const refused = (await sent()).filter((request) => request.refused);
  check(!refused.length, `every chat made sense to its service${refused.length ? `: ${refused.map((request) => request.refused).join("; ")}` : ""}`);
} catch (error) {
  failures++;
  console.log(error.stack ?? String(error));
  console.log("  chat:", JSON.stringify(await items().catch(() => null)));
  console.log("  error:", await hearth(() => window.__assistant.error).catch(() => null));
  await shot("99-failed").catch(() => {});
} finally {
  await browser.close();
}
console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
process.exit(failures ? 1 : 0);

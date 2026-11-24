// End-to-end test of the running Hearth dev app against the fake game fixture.
// Drives the real UI state (window.__hearth, dev builds only) over CDP and
// checks results on disk. Usage: node e2e.mjs <fixture dir> <screenshot dir>
import { chromium } from "playwright-core";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots] = process.argv.slice(2);
const game = path.join(fixture, "game", "Skyrim Special Edition");
const data = path.join(game, "Data");
const archives = path.join(fixture, "archives");
const pluginsTxt = path.join(fixture, "localappdata", "Skyrim Special Edition", "plugins.txt");
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};
const read = (p) => (fs.existsSync(p) ? fs.readFileSync(p, "utf8") : null);

const browser = await chromium.connectOverCDP("http://127.0.0.1:9333");
const page = browser.contexts()[0].pages().find((p) => p.url().includes("localhost:5199"));
page.on("console", (m) => m.type() === "error" && console.log("  [ui error]", m.text()));
const shot = async (name) => page.screenshot({
  path: path.join(shots, `${name}.png`),
  mask: [page.getByText(/[a-z]:[\\/]/i)],
  maskColor: "#30343a",
});
const hearth = (fn, arg) => page.evaluate(fn, arg);
const settle = (ms = 600) => page.waitForTimeout(ms);
const waitIdle = async () => {
  for (let i = 0; i < 100; i++) {
    const busy = await hearth(() => window.__hearth.deploying || window.__hearth.deployDirty);
    if (!busy) return;
    await settle(200);
  }
  throw new Error("deploy never settled");
};

await page.waitForFunction(() => window.__hearth?.ready === true, null, { timeout: 30000 });
await settle(400);
await shot("01-welcome");

// 0. First run: a welcome, not a list of every supported game.
const text = (sel) => page.locator(sel).allInnerTexts().then((t) => t.join("\n"));
check(await page.getByRole("heading", { name: "Welcome to Hearth" }).isVisible(), "first run shows the welcome screen");
check((await page.locator('nav[aria-label="Main"]').count()) === 0, "no navigation before a game is set up");
// A supported game that isn't installed on this PC (which one depends on the machine).
const hidden = await hearth(() => window.__hearth.state.games.find((g) => !g.detected.length)?.name);
check(!(await text("main")).includes(hidden), `supported games stay hidden until asked for (${hidden})`);
await page.getByRole("button", { name: /isn't here|Find my game/ }).first().click();
await settle(300);
check((await text("main")).includes(hidden), "\"My game isn't here\" lists the supported games");
await shot("01b-welcome-other-games");

// 1. Manage the fake game.
await hearth((p) => window.__hearth.manageGame("skyrimse", p), game);
await settle();
const managed = await hearth(() => window.__hearth.game?.id);
check(managed === "skyrimse", "game is managed and active");
const tabs = await text('nav[aria-label="Main"] button');
const nav = page.getByRole("navigation", { name: "Main" });
check(["Games", "Mods", "Collections", "Load order", "Downloads"].every((t) => tabs.includes(t)) || (await nav.getByRole("button").count()) === 6,
  "top bar shows the navigation once a game is set up");
await page.locator('nav[aria-label="Main"] button[title="Downloads"]').click();
check(await hearth(() => window.__hearth.view === "downloads"), "top bar tabs switch pages");
check(await nav.getByRole("button").first().getAttribute("title") === "Games", "Games is the first tab");
await nav.getByRole("button", { name: "Games" }).click();
const tile = page.getByRole("article", { name: "Skyrim Special Edition" });
check(await tile.getByText("Active", { exact: true }).isVisible(), "Games shows the managed game as active");
await tile.getByText("0 of 0 mods enabled").waitFor();
check(await tile.getByText("Never deployed").isVisible(), "Games shows the new game's mod and deployment details");
await tile.getByRole("button", { name: "Mods", exact: true }).click();
await page.waitForFunction(() => window.__hearth.view === "mods");
check(await nav.getByRole("button", { name: "Mods", exact: true }).getAttribute("aria-current") === "page",
  "the game's Mods button opens the Mods tab");
await shot("02-empty-mods");

// 2. Simple install (archive name carries Nexus id + version).
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Better Armor-1234-1-0-1700000000.zip"));
await waitIdle();
let mods = await hearth(() => window.__hearth.mods.map((m) => ({ name: m.name, version: m.version, enabled: m.enabled })));
check(mods.some((m) => m.name === "Better Armor" && m.version === "1.0" && m.enabled), "Better Armor installed with name/version from file name");
check(read(path.join(data, "BetterArmor.esp")) !== null, "plugin deployed into Data");
check(read(path.join(data, "textures", "sky", "cloud.dds")) === "BETTER CLOUD", "mod file replaced original game file");
check(/\*BetterArmor\.esp/i.test(read(pluginsTxt) ?? ""), "new plugin auto-activated in plugins.txt");
await nav.getByRole("button", { name: "Games" }).click();
await tile.getByText("1 of 1 mods enabled").waitFor();
check(await tile.getByText("Deployed just now").isVisible(), "Games shows the installed mod and latest deployment");
await tile.getByRole("button", { name: "Mods", exact: true }).click();

// 3. Wrapped archive with an inner Data/ folder.
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Wrapped Mod.zip"));
await waitIdle();
check(read(path.join(data, "Wrapped.esp")) !== null, "wrapped mod's Data/ contents land in Data");
check(read(path.join(data, "meshes", "wrapped", "rock.nif")) === "rock mesh", "wrapped mesh deployed");

// 4. FOMOD: opens the wizard; pick "Dark" + extra, then finish.
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Lighting FOMOD.zip"));
await page.waitForFunction(() => window.__hearth.fomod !== null, null, { timeout: 15000 });
await settle(400);
await shot("03-fomod-wizard");
const fomod = await hearth(() => {
  const f = window.__hearth.fomod;
  return { name: f.modName, steps: f.steps.length, options: f.steps[0].groups[0].options.map((o) => `${o.name}:${o.state}`), image: f.steps[0].groups[0].options[0].image };
});
check(fomod.name === "Lighting Overhaul", "FOMOD module name shown");
check(fomod.options.join(",") === "Standard:recommended,Dark:optional", `FOMOD options and states (${fomod.options})`);
check(!!fomod.image, "FOMOD option image resolved");
await page.getByText("Dark", { exact: true }).click();
await page.getByText("Candle smoke").click();
await settle(300);
await page.getByRole("button", { name: "Install", exact: true }).click();
await page.waitForFunction(() => window.__hearth.fomod === null, null, { timeout: 15000 });
await waitIdle();
check(read(path.join(data, "textures", "light", "glow.dds")) === "dark glow", "FOMOD choice 'Dark' installed");
check(read(path.join(data, "meshes", "fx", "smoke.nif")) === "smoke", "FOMOD optional extra installed");
check(read(path.join(data, "LightingCore.esm")) !== null, "FOMOD required files installed");
const lighting = await hearth(() => window.__hearth.mods.find((m) => m.name === "Lighting Overhaul"));
check(lighting?.version === "2.0" && lighting?.author === "Tester", "FOMOD mod named from its installer info (name, version, author)");

// 5. Conflict: later mod wins; counts shown.
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Iron Retexture-5678-2-1-1700000001.zip"));
await waitIdle();
check(read(path.join(data, "textures", "armor", "iron.dds"))?.startsWith("retextured iron"), "higher-priority mod wins the conflict");
mods = await hearth(() => window.__hearth.mods.map((m) => ({ name: m.name, over: m.overwrites, by: m.overwrittenBy })));
const armor = mods.find((m) => m.name === "Better Armor");
const retex = mods.find((m) => m.name === "Iron Retexture");
check(retex?.over >= 1 && armor?.by >= 1, `conflict counts (retex overwrites ${retex?.over}, armor overwritten by ${armor?.by})`);
await shot("04-mods-list");

// 6. Reorder: move Iron Retexture above Better Armor -> armor's texture wins.
const order = await hearth(() => window.__hearth.mods.map((m) => m.id));
const retexId = (await hearth(() => window.__hearth.mods.find((m) => m.name === "Iron Retexture").id));
const reordered = [retexId, ...order.filter((id) => id !== retexId)];
await hearth((o) => window.__hearth.reorder(o), reordered);
await settle(900);
await waitIdle();
check(read(path.join(data, "textures", "armor", "iron.dds")) === "better iron", "reordering flips the conflict winner");

// 7. Disable a mod: its files leave the game folder.
await hearth(() => { const m = window.__hearth.mods.find((m) => m.name === "Wrapped Mod v2" || m.name === "Wrapped Mod"); return window.__hearth.setEnabled(m, false); });
await settle(900);
await waitIdle();
check(read(path.join(data, "Wrapped.esp")) === null, "disabled mod's plugin removed from Data");

// 8. Load order view.
await hearth(() => (window.__hearth.view = "plugins"));
await settle(800);
const plugins = await hearth(() => window.__hearth.plugins.map((p) => `${p.name}${p.active ? "*" : ""}${p.loadIndex ? "@" + p.loadIndex : ""}`));
console.log("  plugins:", plugins.join(", "));
check(plugins[0]?.startsWith("Skyrim.esm"), "Skyrim.esm loads first");
await shot("05-load-order");

// 9. Missing master detection.
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Addon Needs Master.zip"));
await waitIdle();
await hearth(() => window.__hearth.refreshPlugins());
const addon = await hearth(() => window.__hearth.plugins.find((p) => p.name.toLowerCase() === "addon.esp"));
check(addon?.missingMasters?.includes("MissingMaster.esp"), "missing master reported for Addon.esp");
await shot("06-missing-master");

// 9b. Health checks flag it in plain language (per-mod at install, setup after deploy).
await settle(800);
await hearth(() => window.__hearth.refreshHealth());
const health = await hearth(() => window.__hearth.health.map((i) => `${i.severity}: ${i.title}`));
console.log("  health:", health.join(" | "));
check(health.some((h) => /^error: Addon\.esp needs MissingMaster\.esp$/i.test(h)), "health check names Addon.esp's missing master in the title");
check(health.filter((h) => /Addon\.esp/i.test(h)).length === 1, "the missing master is reported once, not twice");
await hearth(() => (window.__hearth.healthOpen = true));
await settle(400);
await shot("06b-health-panel");
// What the user actually sees: the panel lists it and the status bar isn't "Healthy".
check(await page.getByText("Addon.esp needs MissingMaster.esp").first().isVisible(), "health panel shows the problem");
check(!(await page.locator("footer").innerText()).includes("Healthy"), "status bar doesn't claim the setup is healthy");
await hearth(() => (window.__hearth.healthOpen = false));

// 10. Purge restores the original game folder.
await hearth(() => (window.__hearth.view = "settings"));
await settle(300);
await page.evaluate(async () => {
  const core = window.__TAURI_INTERNALS__;
  await core.invoke("purge");
});
await settle(600);
check(read(path.join(data, "textures", "sky", "cloud.dds")) === "ORIGINAL CLOUD TEXTURE", "purge restored the original file");
check(read(path.join(data, "BetterArmor.esp")) === null, "purge removed deployed plugins");
const leftovers = fs.readdirSync(data).sort();
check(JSON.stringify(leftovers) === JSON.stringify(["Dawnguard.esm", "Dragonborn.esm", "HearthFires.esm", "Skyrim.esm", "Update.esm", "textures"].sort()), `Data folder back to original contents (${leftovers})`);
await shot("07-settings");

console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
await browser.close();
process.exit(failures ? 1 : 0);

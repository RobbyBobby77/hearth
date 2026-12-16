// Hogwarts Legacy e2e: ~mods prefixes, LogicMods, UE4SS Mods.txt, purge.
// Usage: node e2e-hogwarts-legacy.mjs <fixture dir> <screenshot dir>
import { connectDesktop } from "./desktop.mjs";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots] = process.argv.slice(2);
const game = path.join(fixture, "game", "HogwartsLegacy");
const arch = path.join(fixture, "archives", "hogwarts");
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};
const exists = (...p) => fs.existsSync(path.join(game, ...p));
const read = (...p) => fs.readFileSync(path.join(game, ...p));
const modsTxt = () => read("Phoenix", "Binaries", "Win64", "Mods", "Mods.txt").toString("utf8");
const bodyLines = (text) => text.split(/\r?\n/).map((line) => line.trim()).filter((line) => line && !line.startsWith(";"));

const { browser, page } = await connectDesktop();
const shot = (name) => page.screenshot({
  path: path.join(shots, `${name}.png`),
  mask: [page.getByText(/[a-z]:[\\/]/i)],
  maskColor: "#30343a",
});
const hearth = (fn, arg) => page.evaluate(fn, arg);
const settle = (ms = 500) => page.waitForTimeout(ms);
const waitIdle = async () => {
  for (let i = 0; i < 100; i++) {
    if (!(await hearth(() => window.__hearth.deploying || window.__hearth.deployDirty))) return;
    await settle(200);
  }
  throw new Error("deploy never settled");
};
const install = async (file) => {
  await hearth((p) => window.__hearth.installFiles([p]), path.join(arch, file));
  await waitIdle();
  await settle(900);
  await hearth(() => window.__hearth.refreshHealth());
};
const health = () => hearth(() => window.__hearth.health.map((i) => `${i.severity}: ${i.title}`));
const waitHealth = async (pred) => {
  let rows = [];
  for (let i = 0; i < 20; i++) {
    await hearth(() => window.__hearth.refreshHealth());
    rows = await health();
    if (pred(rows)) return rows;
    await settle(300);
  }
  return rows;
};

await hearth((p) => window.__hearth.manageGame("hogwartslegacy", p), game);
await settle();
const g = await hearth(() => window.__hearth.game);
check(g?.id === "hogwartslegacy" && g.family === "hogwarts_legacy", "Hogwarts Legacy managed");
check(g?.steamAppId === 990080, `Steam artwork uses app 990080 (${g?.steamAppId})`);
const nav = await page.locator("nav").innerText();
check(nav.includes("Load order"), "Load order page is available");

await install("Lanterns-1-1-0-1700000001.zip");
check(exists("Phoenix", "Content", "Paks", "~mods", "AAA-lanterns", "lanterns_P.pak"), "the first pak mod is prefixed AAA");
check(exists("Phoenix", "Content", "Paks", "~mods", "AAA-lanterns", "lanterns_P.ucas"), "ucas stays beside the pak");
check(exists("Phoenix", "Content", "Paks", "~mods", "AAA-lanterns", "lanterns_P.utoc"), "utoc stays beside the pak");
check(!exists("Phoenix", "Content", "Paks", "~mods", "lanterns"), "the stable folder is prefixed at deploy");
check(read("Phoenix", "Content", "Paks", "pakchunk0-Windows.pak").equals(Buffer.from("ORIGINAL PAK")), "the official pak is untouched");
check(!exists("Phoenix", "Binaries", "Win64", "dwmapi.dll"), "an asset pak does not invent UE4SS");

await install("Robes-2-1-0-1700000002.zip");
check(exists("Phoenix", "Content", "Paks", "~mods", "AAB-robes", "outfit_P.pak"), "the higher priority pak gets the later prefix");
check(exists("Phoenix", "Content", "Paks", "~mods", "AAA-lanterns", "outfit_P.pak"), "the earlier pak keeps AAA");
let h = await waitHealth((rows) => rows.some((row) => row.includes("Robes overrides 1 file from Lanterns")));
console.log("  health:", h.join(" | ") || "(none)");
check(h.some((row) => row.includes("Robes overrides 1 file from Lanterns")), "the later pak wins the shared file");
check(!h.some((row) => /needs? UE4SS/.test(row)), "asset paks do not warn about UE4SS");

await hearth(() => (window.__hearth.view = "plugins"));
await settle(400);
let names = await hearth(() => window.__hearth.plugins.map((p) => p.name));
check(JSON.stringify(names) === JSON.stringify(["lanterns", "robes"]), `load order is low priority first (${names})`);
await shot("p01-hogwarts-legacy-order");

await hearth((next) => window.__hearth.setPluginOrder(next), ["robes", "lanterns"]);
await waitIdle();
check(exists("Phoenix", "Content", "Paks", "~mods", "AAA-robes", "outfit_P.pak"), "drag gives Robes the earlier prefix");
check(exists("Phoenix", "Content", "Paks", "~mods", "AAB-lanterns", "outfit_P.pak"), "drag gives Lanterns the later prefix");
check(!exists("Phoenix", "Content", "Paks", "~mods", "AAA-lanterns"), "the old Lanterns prefix is removed");
check(!exists("Phoenix", "Content", "Paks", "~mods", "AAB-robes"), "the old Robes prefix is removed");
names = await hearth(() => window.__hearth.plugins.map((p) => p.name));
check(JSON.stringify(names) === JSON.stringify(["robes", "lanterns"]), `the page follows the dragged order (${names})`);
h = await waitHealth((rows) => rows.some((row) => row.includes("Lanterns overrides 1 file from Robes")));
console.log("  health after reorder:", h.join(" | ") || "(none)");
check(h.some((row) => row.includes("Lanterns overrides 1 file from Robes")), "after a drag, the last pak wins");

await install("Spells-3-1-0-1700000003.zip");
check(exists("Phoenix", "Binaries", "Win64", "Mods", "Spells", "Scripts", "main.lua"), "lua installs under Win64/Mods");
check(!exists("Phoenix", "Binaries", "Win64", "Mods", "Spells", "enabled.txt"), "enabled.txt is not deployed");
let txt = modsTxt();
check(txt.includes("Spells : 1"), `Mods.txt enables the lua mod (${txt})`);
check(txt.includes("does not decide which pak wins"), "Mods.txt says paks use folder prefixes");
h = await waitHealth((rows) => rows.some((row) => /needs? UE4SS/.test(row)));
console.log("  health after lua:", h.join(" | ") || "(none)");
check(h.some((row) => /needs? UE4SS/.test(row)), "a lua mod warns when UE4SS is missing");

check(await hearth(() => window.__hearth.health.some((i) => i.modIds.includes(window.__hearth.mods.find((m) => m.name === "Spells").id) && /needs? UE4SS/.test(i.title))), "the shared warning identifies Spells");
await install("RE-UE4SS-4-1-0-1700000004.zip");
check(exists("Phoenix", "Binaries", "Win64", "dwmapi.dll"), "dwmapi.dll lands in Win64");
check(!exists("dwmapi.dll"), "dwmapi.dll is not left at the game root");
check(exists("Phoenix", "Content", "Paks", "~mods", "AAB-lanterns", "lanterns_P.pak"), "installing UE4SS keeps the pak mods");
txt = modsTxt();
const lines = bodyLines(txt);
console.log("  Mods.txt:", lines.join(" | "));
check(lines.some((line) => line.startsWith("Spells")), "the lua mod stays in Mods.txt");
check(lines.at(-1)?.startsWith("Keybinds"), `Keybinds stays last (${lines.at(-1)})`);
check(lines.some((line) => line.startsWith("CheatManagerEnablerMod")), "an unknown framework line is kept");
h = await waitHealth((rows) => !rows.some((row) => /needs? UE4SS/.test(row)));
console.log("  health after UE4SS:", h.join(" | ") || "(none)");
check(!h.some((row) => /needs? UE4SS/.test(row)), "installing UE4SS clears the missing-injector warning");

await install("Logic-5-1-0-1700000005.zip");
check(exists("Phoenix", "Content", "Paks", "LogicMods", "spell.pak"), "a logic marker pak goes to LogicMods");
check(exists("Phoenix", "Content", "Paks", "LogicMods", "spell.ucas"), "logic ucas stays in LogicMods");
check(!exists("Phoenix", "Content", "Paks", "~mods", "apparition"), "a logic pak is not a ~mods folder");
check(exists("Phoenix", "Content", "Paks", "~mods", "AAB-lanterns", "outfit_P.pak"), "LogicMods does not delete asset paks");
check(exists("Phoenix", "Binaries", "Win64", "Mods", "Mods.txt"), "LogicMods does not delete Mods.txt");
check(!exists("Phoenix", "Content", "Paks", "LogicMods", "ue4sslogicmod.info"), "the logic marker is not deployed");

const disableRobes = (enabled) => hearth((enabled) => {
  const app = window.__hearth;
  return app.setModsEnabled(app.mods.filter((mod) => mod.name === "Robes"), enabled);
}, enabled);
await disableRobes(false);
await waitIdle();
check(exists("Phoenix", "Content", "Paks", "~mods", "AAA-lanterns", "outfit_P.pak")
  && !exists("Phoenix", "Content", "Paks", "~mods", "AAB-lanterns")
  && !exists("Phoenix", "Content", "Paks", "~mods", "AAA-robes"), "disabling the first pak compacts the prefixes");
await disableRobes(true);
await waitIdle();

const removed = await hearth(() => window.__TAURI_INTERNALS__.invoke("remove_mods", {
  modIds: window.__hearth.mods.filter((mod) => ["Robes", "Logic"].includes(mod.name)).map((mod) => mod.id),
}));
check(removed.removed.length === 2 && !removed.failures.length, "bulk removal removes Robes and Logic");
check(exists("Phoenix", "Content", "Paks", "~mods", "AAA-lanterns", "outfit_P.pak")
  && !exists("Phoenix", "Content", "Paks", "~mods", "AAB-lanterns")
  && !exists("Phoenix", "Content", "Paks", "~mods", "AAA-robes"), "bulk removal compacts the remaining pak prefix immediately");

await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("purge"));
await settle(600);
check(exists("HogwartsLegacy.exe"), "purge keeps the game executable");
check(read("Phoenix", "Content", "Paks", "pakchunk0-Windows.pak").equals(Buffer.from("ORIGINAL PAK")), "purge keeps the official pak");
check(!exists("Phoenix", "Content", "Paks", "~mods"), "purge removes ~mods");
check(!exists("Phoenix", "Content", "Paks", "LogicMods"), "purge removes LogicMods");
check(!exists("Phoenix", "Binaries", "Win64", "Mods", "Spells"), "purge removes the lua mod");
check(!exists("Phoenix", "Binaries", "Win64", "dwmapi.dll"), "purge removes dwmapi.dll");
check(!exists("Phoenix", "Binaries", "Win64", "Mods", "Mods.txt"), "purge removes Mods.txt when it was not already there");

const userModsTxt = path.join(game, "Phoenix", "Binaries", "Win64", "Mods", "Mods.txt");
const originalModsTxt = Buffer.from("; user comment\r\nManualMod : 0\r\n");
fs.mkdirSync(path.dirname(userModsTxt), { recursive: true });
fs.writeFileSync(userModsTxt, originalModsTxt);
await hearth(() => window.__TAURI_INTERNALS__.invoke("deploy"));
check(modsTxt().includes("ManualMod : 0") && modsTxt().includes("Spells : 1"), "deploy keeps the user-owned Mods.txt entry and adds Spells");
await hearth(() => window.__TAURI_INTERNALS__.invoke("purge"));
check(fs.readFileSync(userModsTxt).equals(originalModsTxt), "purge restores the original user-owned Mods.txt byte for byte");

console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
await browser.close();
process.exit(failures ? 1 : 0);

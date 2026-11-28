// Monster Hunter Wilds e2e: natives, scripts, paks, REFramework, purge.
// Usage: node e2e-monster-hunter-wilds.mjs <fixture dir> <screenshot dir>
import { connectDesktop } from "./desktop.mjs";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots] = process.argv.slice(2);
const game = path.join(fixture, "game", "MonsterHunterWilds");
const arch = path.join(fixture, "archives", "wilds");
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};
const exists = (...p) => fs.existsSync(path.join(game, ...p));
const read = (...p) => fs.readFileSync(path.join(game, ...p));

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
const needsFramework = (rows) => rows.some((row) => /need(s)? REFramework/.test(row));

await hearth((p) => window.__hearth.manageGame("monsterhunterwilds", p), game);
await settle();
const g = await hearth(() => window.__hearth.game);
check(g?.id === "monsterhunterwilds" && g.family === "re_engine", "Monster Hunter Wilds managed");
check(g?.steamAppId === 2246340, "Steam artwork id is 2246340");
const nav = await page.locator("nav").innerText();
check(!nav.includes("Load order"), "Wilds has no load-order page");

await install("Fluffy Armor-1-1-0-1700000001.zip");
check(exists("natives", "STM", "player", "body.tex"), "Fluffy natives/ tree deploys at the game root");
check(read("natives", "STM", "player", "body.tex").equals(Buffer.from("BODY TEX")), "native file bytes are kept");
check(!exists("modinfo.ini") && !exists("Armor", "modinfo.ini"), "modinfo.ini is not deployed");
check(!exists("readme.txt") && !exists("preview.png"), "readme and preview are not deployed");
let h = await health();
console.log("  health:", h.join(" | ") || "(none)");
check(needsFramework(h), "natives without dinput8.dll need REFramework");

await install("Loose Lua-2-1-0-1700000002.zip");
check(exists("reframework", "autorun", "mark.lua"), "loose lua installs to reframework/autorun");
check(read("reframework", "autorun", "mark.lua").equals(Buffer.from("print('mark')\n")), "lua bytes are kept");

await install("Cool Pak-3-1-0-1700000003.zip");
check(exists("pak_mods", "Cool Armor.pak"), "a named pak installs under pak_mods");
check(!exists("Cool Armor.pak"), "a named pak does not land on the game root");
h = await health();
check(h.some((row) => row.includes("pak_mods")), "pak_mods explains the REFramework hook");

await install("Patch Pak-4-1-0-1700000004.zip");
check(exists("re_chunk_000.pak.sub_000.pak.patch_016.pak"), "a patch-shaped pak stays at the game root");
check(read("re_chunk_000.pak").equals(Buffer.from("ORIGINAL CHUNK")), "the official chunk pak is untouched");
check(
  read("re_chunk_000.pak.sub_000.pak.patch_001.pak").equals(Buffer.from("ORIGINAL PATCH")),
  "the official patch pak is untouched",
);
h = await health();
check(h.some((row) => row.includes("Patch pak")), "a patch pak warns that its number must match the game");

await install("REFramework-5-1-0-1700000005.zip");
check(exists("dinput8.dll"), "REFramework's dinput8.dll installs at the game root");
check(exists("reframework", "plugins", "sample.dll"), "REFramework plugins stay under reframework/plugins");
h = [];
for (let i = 0; i < 20; i++) {
  await hearth(() => window.__hearth.refreshHealth());
  h = await health();
  if (!needsFramework(h)) break;
  await settle(300);
}
console.log("  health after REFramework:", h.join(" | ") || "(none)");
check(!needsFramework(h), "dinput8.dll clears the missing REFramework warning");

await install("DLSS-6-1-0-1700000006.zip");
check(read("nvngx_dlss.dll").equals(Buffer.from("NEW DLSS")), "a root graphics dll replaces the game copy");
await hearth(() => (window.__hearth.view = "mods"));
await settle(400);
await shot("p01-wilds-mods");

await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("purge"));
await settle(600);
check(exists("MonsterHunterWilds.exe"), "purge keeps the game executable");
check(read("re_chunk_000.pak").equals(Buffer.from("ORIGINAL CHUNK")), "purge keeps the official chunk pak");
check(
  read("re_chunk_000.pak.sub_000.pak.patch_001.pak").equals(Buffer.from("ORIGINAL PATCH")),
  "purge keeps the official patch pak",
);
check(read("nvngx_dlss.dll").equals(Buffer.from("ORIGINAL DLSS")), "purge restores the original graphics dll");
check(!exists("natives", "STM", "player", "body.tex"), "purge removes loose natives");
check(!exists("pak_mods", "Cool Armor.pak"), "purge removes pak_mods");
check(!exists("re_chunk_000.pak.sub_000.pak.patch_016.pak"), "purge removes the mod's patch pak");
check(!exists("dinput8.dll"), "purge removes dinput8.dll");
check(!exists("reframework", "autorun", "mark.lua"), "purge removes loose lua");
check(!exists("reframework", "plugins", "sample.dll"), "purge removes REFramework plugins");

console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
await browser.close();
process.exit(failures ? 1 : 0);

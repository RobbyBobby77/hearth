// Cyberpunk 2077 e2e: mod-type placement, framework health checks, purge.
// Usage: node e2e-cyberpunk.mjs <fixture dir> <screenshot dir>
import { connectDesktop } from "./desktop.mjs";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots] = process.argv.slice(2);
const game = path.join(fixture, "game", "Cyberpunk 2077");
const arch = path.join(fixture, "archives", "cyberpunk");
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};
const exists = (...p) => fs.existsSync(path.join(game, ...p));
const listAll = (dir, base = dir) =>
  fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? listAll(path.join(dir, e.name), base) : [path.relative(base, path.join(dir, e.name)).replaceAll("\\", "/")],
  );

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
  await settle(900); // per-mod and setup health checks run right after
  await hearth(() => window.__hearth.refreshHealth());
};
const health = () => hearth(() => window.__hearth.health.map((i) => `${i.severity}: ${i.title}`));

await hearth((p) => window.__hearth.manageGame("cyberpunk2077", p), game);
await settle();
const g = await hearth(() => window.__hearth.game);
check(g?.id === "cyberpunk2077" && g.family === "red_engine", "Cyberpunk 2077 managed (RedEngine)");
const nav = await page.locator("nav").innerText();
check(nav.includes("Load order"), "Load order page is available for Cyberpunk archives");
check(!nav.includes("Saves"), "Saves tab stays hidden for Cyberpunk");
check(g?.managesInis === false && g?.managesLocalSaves === false, "Cyberpunk has no profile INIs or local saves");

await install("Better Lights-1234-1-0-1700000002.zip");
check(exists("archive", "pc", "mod", "BetterLights.archive"), "loose .archive goes to archive/pc/mod");

await install("Hotkeys CET.zip");
check(exists("bin", "x64", "plugins", "cyber_engine_tweaks", "mods", "HotkeysMod", "init.lua"), "CET mod goes to cyber_engine_tweaks/mods/<name>");
let h = await health();
console.log("  health:", h.join(" | ") || "(none)");
check(h.some((x) => /cyber engine tweaks/i.test(x)), "warns that the CET mod needs Cyber Engine Tweaks");
await hearth(() => (window.__hearth.healthOpen = true));
await settle(400);
await shot("p01-needs-cet");
await hearth(() => (window.__hearth.healthOpen = false));

await install("Fast Travel Script.zip");
const reds = listAll(game).find((f) => f.startsWith("r6/scripts/") && f.endsWith("FastTravel.reds"));
check(!!reds, `redscript goes to r6/scripts/<mod>/ (${reds})`);
h = await health();
check(h.some((x) => /redscript/i.test(x)), "warns that the script mod needs redscript");

await install("Cyber Engine Tweaks.zip");
check(exists("bin", "x64", "plugins", "cyber_engine_tweaks.asi"), "CET itself installs to bin/x64/plugins");
h = await health();
console.log("  health after CET:", h.join(" | ") || "(none)");
check(!h.some((x) => /cyber engine tweaks/i.test(x)), "the CET warning clears once CET is installed");
check(h.some((x) => /redscript/i.test(x)), "the redscript warning remains (redscript still missing)");
await hearth(() => (window.__hearth.view = "mods"));
await settle(500);
await shot("p02-cyberpunk-mods");

await install("Alpha Clothes-9-1-0-1700000003.zip");
await install("Zebra Clothes-8-1-0-1700000004.zip");
check(exists("archive", "pc", "mod", "AlphaClothes.archive"), "Alpha Clothes archive is deployed");
check(exists("archive", "pc", "mod", "ZebraClothes.archive"), "Zebra Clothes archive is deployed");
check(!exists("archive", "pc", "mod", "modlist.txt"), "the default ASCII order does not write modlist.txt");
await hearth(() => (window.__hearth.view = "plugins"));
await settle(400);
let names = await hearth(() => window.__hearth.plugins.map((p) => p.name));
check(
  JSON.stringify(names) === JSON.stringify(["AlphaClothes.archive", "BetterLights.archive", "ZebraClothes.archive"]),
  `archives start in ASCII order (${names})`,
);
await shot("p03-archive-order");
await hearth((order) => window.__hearth.setPluginOrder(order), [
  "ZebraClothes.archive",
  "AlphaClothes.archive",
  "BetterLights.archive",
]);
const modlistPath = path.join(game, "archive", "pc", "mod", "modlist.txt");
const modlist = fs.readFileSync(modlistPath);
const expected = Buffer.from("ZebraClothes.archive\r\nAlphaClothes.archive\r\nBetterLights.archive");
check(modlist.equals(expected), `modlist.txt is the dragged order (${modlist})`);
names = await hearth(() => window.__hearth.plugins.map((p) => p.name));
check(
  JSON.stringify(names) === JSON.stringify(["ZebraClothes.archive", "AlphaClothes.archive", "BetterLights.archive"]),
  `the page follows the dragged order (${names})`,
);
// Reorder deploys inside the command, then the health check runs after it.
const wanted = "Zebra Clothes overrides 1 file from Alpha Clothes";
h = [];
for (let i = 0; i < 20; i++) {
  await hearth(() => window.__hearth.refreshHealth());
  h = await health();
  if (h.some((x) => x.includes(wanted))) break;
  await settle(300);
}
console.log("  health after reorder:", h.join(" | ") || "(none)");
check(h.some((x) => x.includes(wanted)), "warns that the first archive wins the shared files");
await shot("p04-archive-reordered");

await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("purge"));
await settle(600);
const left = listAll(game);
check(JSON.stringify(left) === JSON.stringify(["bin/x64/Cyberpunk2077.exe"]), `purge leaves only the original game files (${left})`);

console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
await browser.close();
process.exit(failures ? 1 : 0);

// Kingdom Come: Deliverance II e2e: install routing, mod_order.txt, purge.
// Usage: node e2e-kcd2.mjs <fixture dir> <screenshot dir>
import { connectDesktop } from "./desktop.mjs";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots] = process.argv.slice(2);
const game = path.join(fixture, "game", "KingdomComeDeliverance2");
const arch = path.join(fixture, "archives", "kcd2");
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

await hearth((p) => window.__hearth.manageGame("kingdomcomedeliverance2", p), game);
await settle();
const g = await hearth(() => window.__hearth.game);
check(g?.id === "kingdomcomedeliverance2" && g.family === "kingdom_come", "Kingdom Come: Deliverance II managed");
const nav = await page.locator("nav").innerText();
check(nav.includes("Load order"), "Load order page is available");

await install("Tourist-1-1-0-1700000001.zip");
check(exists("Mods", "tourist_mod", "mod.manifest"), "manifest mod installs as Mods/<modid>");
check(exists("Mods", "tourist_mod", "Data", "tourist.pak"), "pak stays inside the mod's Data folder");
check(!exists("Mods", "Mods"), "deploy does not nest a second Mods folder");

await install("Loose Pak-2-1-0-1700000002.zip");
check(exists("Mods", "loose", "mod.manifest"), "loose Data/*.pak is wrapped with a generated manifest");
check(exists("Mods", "loose", "Data", "loose.pak"), "loose pak is Mods/loose/Data/loose.pak");
const generated = read("Mods", "loose", "mod.manifest").toString("utf8");
check(generated.includes("<modid>loose</modid>"), "generated manifest uses the pak name as the id");

const orderPath = path.join(game, "Mods", "mod_order.txt");
let order = fs.readFileSync(orderPath);
const afterInstall = Buffer.from("workshop_example\ntourist_mod\nloose");
check(order.equals(afterInstall), `mod_order.txt keeps the unknown id and puts the higher priority last (${order})`);

await install("User Cfg-3-1-0-1700000003.zip");
check(exists("user.cfg"), "user.cfg installs at the game root");
check(!exists("Mods", "user_cfg", "user.cfg"), "user.cfg is not wrapped into a mod folder");
order = fs.readFileSync(orderPath);
check(order.equals(afterInstall), "a user.cfg-only mod does not add a load-order line");
let h = await health();
console.log("  health:", h.join(" | ") || "(none)");
check(h.some((x) => x.includes("Loose Pak overrides 1 file from Tourist")), "the later mod wins the shared pak path");
check(h.some((x) => /user\.cfg needs launch options/i.test(x)), "user.cfg tells the player about launch options");

await hearth(() => (window.__hearth.view = "plugins"));
await settle(400);
let names = await hearth(() => window.__hearth.plugins.map((p) => p.name));
check(
  JSON.stringify(names) === JSON.stringify(["workshop_example", "tourist_mod", "loose"]),
  `load order lists mod ids, last wins (${names})`,
);
await shot("p01-kcd2-order");

await hearth((next) => window.__hearth.setPluginOrder(next), ["workshop_example", "loose", "tourist_mod"]);
await waitIdle();
order = fs.readFileSync(orderPath);
const dragged = Buffer.from("workshop_example\nloose\ntourist_mod");
check(order.equals(dragged), `dragged order is written to mod_order.txt (${order})`);
names = await hearth(() => window.__hearth.plugins.map((p) => p.name));
check(
  JSON.stringify(names) === JSON.stringify(["workshop_example", "loose", "tourist_mod"]),
  `the page follows the dragged order (${names})`,
);
const wanted = "Tourist overrides 1 file from Loose Pak";
h = [];
for (let i = 0; i < 20; i++) {
  await hearth(() => window.__hearth.refreshHealth());
  h = await health();
  if (h.some((x) => x.includes(wanted))) break;
  await settle(300);
}
console.log("  health after reorder:", h.join(" | ") || "(none)");
check(h.some((x) => x.includes(wanted)), "after a drag, the last mod wins the shared pak path");

await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("purge"));
await settle(600);
check(exists("Bin", "Win64MasterMasterSteamPGO", "KingdomCome.exe"), "purge keeps the game executable");
check(!exists("Mods", "tourist_mod"), "purge removes the manifest mod");
check(!exists("Mods", "loose"), "purge removes the wrapped pak mod");
check(!exists("user.cfg"), "purge removes user.cfg");
const restored = fs.readFileSync(orderPath);
check(restored.equals(Buffer.from("workshop_example\n")), `purge restores the original mod_order.txt (${restored})`);

console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
await browser.close();
process.exit(failures ? 1 : 0);

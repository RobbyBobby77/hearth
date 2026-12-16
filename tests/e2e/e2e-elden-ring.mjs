// Elden Ring e2e: Mod Engine 2 load order, Seamless Co-op, ban warning, purge.
// Usage: node e2e-elden-ring.mjs <fixture dir> <screenshot dir>
import { connectDesktop } from "./desktop.mjs";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots] = process.argv.slice(2);
const game = path.join(fixture, "game", "EldenRing");
const arch = path.join(fixture, "archives", "elden");
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};
const exists = (...p) => fs.existsSync(path.join(game, ...p));
const read = (...p) => fs.readFileSync(path.join(game, ...p));
const tomlPath = path.join(game, "Game", "modengine2", "config_eldenring.toml");
const originalToml = fs.readFileSync(tomlPath);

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

await hearth((p) => window.__hearth.manageGame("eldenring", p), game);
await settle();
const g = await hearth(() => window.__hearth.game);
check(g?.id === "eldenring" && g.family === "elden_ring", "Elden Ring managed");
check(g?.steamAppId === 1245620, `Steam artwork uses app 1245620 (${g?.steamAppId})`);
const nav = await page.locator("nav").innerText();
check(nav.includes("Load order"), "Load order page is available");

await install("Merchant-1-1-0-1700000001.zip");
check(exists("Game", "modengine2", "mod", "merchant", "regulation.bin"), "regulation.bin installs under mod/merchant");
check(read("Game", "regulation.bin").equals(Buffer.from("ORIGINAL REG")), "the game's regulation.bin is untouched");
check(!exists("Game", "modengine2", "modengine2_launcher.exe"), "the asset mod does not invent Mod Engine 2");
let h = await waitHealth((rows) => rows.some((row) => row.includes("ban")) && rows.some((row) => /Mod Engine 2/.test(row)));
console.log("  health:", h.join(" | ") || "(none)");
check(h.filter((row) => row.includes("ban")).length === 1 && h.some((row) => row.startsWith("warning:") && row.includes("ban")), "online play with modified files is a prominent ban warning");
check(h.some((row) => /Mod Engine 2/.test(row)), "asset mods ask for Mod Engine 2");
let toml = fs.readFileSync(tomlPath, "utf8");
check(toml.includes("mod/merchant") && toml.includes("custom_hook.dll"), "the generated config keeps custom_hook.dll and lists merchant");
check(!toml.includes("SHIPPED CONFIG"), "the generated config is not the loader zip's config");
check(!/path = "mod"\s*[,}]/.test(toml), "the engine default mod path is not kept as a mod id");

await install("ModEngine-2.1.0.0-win64.zip");
check(exists("Game", "modengine2", "modengine2_launcher.exe"), "Mod Engine 2 launcher lands in Game/modengine2");
check(exists("Game", "modengine2", "modengine2", "bin", "modengine2.dll")
  && exists("Game", "modengine2", "modengine2", "crashpad", "crashpad_handler.exe"),
  "Mod Engine 2 keeps the release's nested runtime files");
check(exists("Game", "modengine2", "mod", "merchant", "regulation.bin"), "installing Mod Engine 2 leaves the asset mod in place");
toml = fs.readFileSync(tomlPath, "utf8");
check(!toml.includes("SHIPPED CONFIG") && toml.includes("custom_hook.dll") && toml.includes("mod/merchant"), "the loader zip does not replace the live config");
h = await waitHealth((rows) => !rows.some((row) => /Mod Engine 2/.test(row)));
console.log("  health:", h.join(" | ") || "(none)");
check(!h.some((row) => /Mod Engine 2/.test(row)), "the Mod Engine 2 warning clears once the launcher is installed");
check(h.some((row) => row.includes("ban")), "the ban warning stays while modified files are installed");

await install("Cleavers-2-1-0-1700000002.zip");
check(exists("Game", "modengine2", "mod", "cleavers", "regulation.bin"), "the second regulation.bin gets its own folder");
check(exists("Game", "modengine2", "mod", "cleavers", "parts", "wp_a_0000.partsbnd.dcx"), "Parts is canonicalized to parts/");
check(read("Game", "regulation.bin").equals(Buffer.from("ORIGINAL REG")), "a second regulation.bin still does not replace the game file");
toml = fs.readFileSync(tomlPath, "utf8");
check(toml.indexOf("mod/cleavers") !== -1 && toml.indexOf("mod/cleavers") < toml.indexOf("mod/merchant"), `the higher priority mod is written first (${toml})`);
h = await waitHealth((rows) => rows.some((row) => row.includes("Cleavers overrides 1 file from Merchant")));
console.log("  health:", h.join(" | ") || "(none)");
check(h.some((row) => row.includes("Cleavers overrides 1 file from Merchant")), "the first mod wins the shared file");

await install("Seamless-510-1-0-1700000003.zip");
check(exists("Game", "ersc_launcher.exe"), "Seamless Co-op launcher stays in Game/");
check(exists("Game", "SeamlessCoop", "ersc_settings.ini"), "Seamless settings stay beside its DLL");
check(exists("Game", "SeamlessCoop", "ersc.dll"), "ersc.dll stays in SeamlessCoop");
check(exists("Game", "modengine2", "mod", "merchant", "regulation.bin"), "Seamless does not remove merchant");
check(exists("Game", "modengine2", "mod", "cleavers", "regulation.bin"), "Seamless does not remove cleavers");
check(exists("Game", "modengine2", "config_eldenring.toml"), "Seamless does not delete the Mod Engine 2 config");
toml = fs.readFileSync(tomlPath, "utf8");
check(toml.split("../SeamlessCoop/ersc.dll").length - 1 === 1, "ersc.dll is listed once");
check(toml.includes("custom_hook.dll") && toml.includes("mod/cleavers") && toml.includes("mod/merchant"), "Seamless keeps the other external DLL and both mod folders");

await install("Hook-4-1-0-1700000004.zip");
check(exists("Game", "modengine2", "hook.dll"), "a DLL-only mod lands beside the Mod Engine 2 launcher");
check(exists("Game", "modengine2", "hook.ini"), "the DLL's ini stays with it");
check(exists("Game", "ersc_launcher.exe") && exists("Game", "SeamlessCoop", "ersc.dll"), "the DLL mod does not remove Seamless Co-op");
toml = fs.readFileSync(tomlPath, "utf8");
check(toml.includes("hook.dll") && toml.includes("../SeamlessCoop/ersc.dll"), "external_dlls lists the new DLL and Seamless");

await hearth(() => (window.__hearth.view = "plugins"));
await settle(400);
let names = await hearth(() => window.__hearth.plugins.map((p) => p.name));
check(
  JSON.stringify(names) === JSON.stringify(["cleavers", "merchant"]),
  `load order lists mod folders, first wins (${names})`,
);
await shot("p01-elden-ring-order");

await hearth((next) => window.__hearth.setPluginOrder(next), ["merchant", "cleavers"]);
await waitIdle();
toml = fs.readFileSync(tomlPath, "utf8");
check(toml.indexOf("mod/merchant") < toml.indexOf("mod/cleavers"), `dragged order writes merchant first (${toml})`);
names = await hearth(() => window.__hearth.plugins.map((p) => p.name));
check(
  JSON.stringify(names) === JSON.stringify(["merchant", "cleavers"]),
  `the page follows the dragged order (${names})`,
);
h = await waitHealth((rows) => rows.some((row) => row.includes("Merchant overrides 1 file from Cleavers")));
console.log("  health after reorder:", h.join(" | ") || "(none)");
check(h.some((row) => row.includes("Merchant overrides 1 file from Cleavers")), "after a drag, the first mod wins the shared file");

const removed = await hearth(() => window.__TAURI_INTERNALS__.invoke("remove_mods", {
  modIds: window.__hearth.mods.filter((mod) => ["Merchant", "Hook"].includes(mod.name)).map((mod) => mod.id),
}));
check(removed.removed.length === 2 && !removed.failures.length, "bulk removal removes Merchant and Hook");
toml = fs.readFileSync(tomlPath, "utf8");
check(toml.includes("mod/cleavers") && !toml.includes("mod/merchant"),
  "bulk removal lists only the remaining asset mod in the TOML");
check(toml.includes('"custom_hook.dll"') && toml.includes("../SeamlessCoop/ersc.dll") && !toml.includes('"hook.dll"'),
  "bulk removal drops only the removed external DLL from the TOML");

await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("purge"));
await settle(600);
check(!(await waitHealth((rows) => !rows.some((row) => row.includes("ban")))).some((row) => row.includes("ban")), "purge clears the warning about deployed mods");
check(exists("Game", "eldenring.exe"), "purge keeps eldenring.exe");
check(exists("Game", "start_protected_game.exe"), "purge keeps start_protected_game.exe");
check(read("Game", "regulation.bin").equals(Buffer.from("ORIGINAL REG")), "purge keeps the original regulation.bin");
check(!exists("Game", "modengine2", "mod", "merchant"), "purge removes merchant");
check(!exists("Game", "modengine2", "mod", "cleavers"), "purge removes cleavers");
check(!exists("Game", "modengine2", "modengine2_launcher.exe"), "purge removes the deployed launcher");
check(!exists("Game", "ersc_launcher.exe"), "purge removes the Seamless launcher");
check(!exists("Game", "SeamlessCoop", "ersc.dll"), "purge removes ersc.dll");
check(!exists("Game", "modengine2", "hook.dll"), "purge removes the external DLL");
const restored = fs.readFileSync(tomlPath);
check(restored.equals(originalToml), "purge restores the original config_eldenring.toml");

console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
await browser.close();
process.exit(failures ? 1 : 0);

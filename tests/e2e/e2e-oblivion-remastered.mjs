import fs from "node:fs";
import path from "node:path";
import { connectDesktop } from "./desktop.mjs";

const [fixture] = process.argv.slice(2);
const steam = path.join(fixture, "game", "Oblivion Remastered");
const xboxParent = path.join(fixture, "game", "Xbox Oblivion Remastered");
const xbox = path.join(xboxParent, "Content");
const archives = path.join(fixture, "archives", "oblivionremastered");
const documents = path.join(fixture, "documents", "My Games", "Oblivion Remastered", "Saved");
const data = "OblivionRemastered/Content/Dev/ObvData/Data";
const paks = "OblivionRemastered/Content/Paks";
const win64 = "OblivionRemastered/Binaries/Win64";
const wingdk = "OblivionRemastered/Binaries/WinGDK";
const exists = (root, file) => fs.existsSync(path.join(root, file));
const list = (root, file) => fs.readFileSync(path.join(root, data, file), "latin1").trim().split(/\r?\n/);
let failures = 0;
const check = (ok, label) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${label}`);
  if (!ok) failures++;
};

const { browser, page } = await connectDesktop();
const invoke = (cmd, args) => page.evaluate(([name, params]) => window.__TAURI_INTERNALS__.invoke(name, params), [cmd, args]);
const install = async (filename) => {
  await page.evaluate((file) => window.__hearth.installFiles([file]), path.join(archives, filename));
  await page.waitForFunction(() => !window.__hearth.deploying && !window.__hearth.deployDirty);
};
const issue = (code) => page.evaluate(async (prefix) => {
  await window.__hearth.refreshHealth();
  return window.__hearth.health.some((entry) => entry.id.startsWith(prefix));
}, code);
const waitForIssue = async (code, expected = true) => {
  for (let i = 0; i < 30; i++) {
    if (await issue(code) === expected) return true;
    await page.waitForTimeout(200);
  }
  return false;
};

try {
  await page.evaluate((root) => window.__hearth.manageGame("oblivionremastered", root), steam);
  const game = await page.evaluate(() => window.__hearth.game);
  check(game?.family === "oblivion_remastered" && game.steamAppId === 2623190, "remaster managed with Steam artwork");
  check(await page.getByRole("navigation").getByText("Load order", { exact: true }).isVisible(), "Load order tab is available");
  check(game?.managesInis === true && game?.managesLocalSaves === false, "remaster has separate INIs and one shared save folder");
  check(await page.getByRole("navigation").getByText("Saves", { exact: true }).isVisible(), "Saves tab is available for Oblivion Remastered");
  const engine = await invoke("read_game_ini", { game: "oblivionremastered", storage: "Saved/Config/Windows/Engine.ini" });
  check(engine.text.includes("fixture=documents"), "INI editor reads Engine.ini from Documents\\My Games\\Oblivion Remastered\\Saved");
  const saves = await invoke("list_saves");
  check(saves.length === 1 && saves[0].character === "Casey" && saves[0].path.includes(path.join("documents", "My Games", "Oblivion Remastered", "Saved", "SaveGames")),
    "saves are listed from Documents\\My Games\\Oblivion Remastered\\Saved\\SaveGames");
  await invoke("set_profile_separate_inis", { enabled: true });
  const { revision } = await invoke("read_game_ini", { game: "oblivionremastered", storage: "Saved/Config/Windows/Engine.ini" });
  await invoke("write_game_ini", { game: "oblivionremastered", storage: "Saved/Config/Windows/Engine.ini", revision, text: "[Core.System]\nfixture=profile\n" });
  check(fs.readFileSync(path.join(documents, "Config", "Windows", "Engine.ini"), "utf8").includes("fixture=profile")
    && !exists(steam, "Saved"), "per-profile INIs change the Documents file and nothing in the install");
  await invoke("set_profile_separate_inis", { enabled: false });
  check(fs.readFileSync(path.join(documents, "Config", "Windows", "Engine.ini"), "utf8").includes("fixture=documents"),
    "turning per-profile INIs off restores the Documents file");
  await install("Hybrid.zip");
  check(exists(steam, `${data}/Trails.esp`) && exists(steam, `${data}/Trails.bsa`), "ESP and BSA deploy to the buried Data directory");
  check(["pak", "utoc", "ucas"].every((ext) => exists(steam, `${paks}/~mods/Trails.${ext}`)), "Unreal container files deploy together under ~mods");
  check(exists(steam, `${win64}/ue4ss/Mods/TrailMenu/Scripts/main.lua`)
    && exists(steam, `${win64}/ue4ss/Mods/TrailMenu/enabled.txt`), "Steam UE4SS Lua mod has its entry point and activation marker");
  check(exists(steam, `${win64}/ue4ss/Mods/TrailBackend/dlls/main.dll`), "UE4SS C++ mod retains its dlls layout");
  check(exists(steam, `${data}/MagicLoader/Trails.json`), "MagicLoader configuration goes under Data");
  check(await waitForIssue("missing-ue4ss"), "health reports a missing UE4SS installation");
  check(await waitForIssue("misplaced-unreal-pak"), "health reports an externally misplaced pak");
  await install("Missing Master.zip");
  check(await waitForIssue("missing-master"), "health reports a missing ESM master");
  await install("OBSE Addon.zip");
  check(exists(steam, `${win64}/OBSE/Plugins/TrailOBSE.dll`), "OBSE64 DLL deploys to Binaries/Win64/OBSE/Plugins");
  check(await waitForIssue("missing-obse64"), "health reports a missing OBSE64 installation");
  await install("UE4SS.zip");
  await install("OBSE64.zip");
  check(await waitForIssue("missing-ue4ss", false) && await waitForIssue("missing-obse64", false), "framework warnings clear after installation");

  const base = (await invoke("list_plugins")).find((plugin) => plugin.name === "Oblivion.esm");
  check(base?.active && base.locked, "base master is active and locked");
  const customOrder = ["Oblivion.esm", "Knights.esp", "Roads.esm", "Trails.esp"];
  const order = await invoke("set_plugin_order", { names: customOrder });
  check(order.map((plugin) => plugin.name).join() === customOrder.join(), "ESP and ESM load order can be set together");
  check(list(steam, "Plugins.txt").join() === customOrder.join(), "Plugins.txt records active names in order without asterisks");
  await invoke("set_plugin_active", { name: "Trails.esp", active: false });
  check(!list(steam, "Plugins.txt").includes("Trails.esp") && list(steam, "loadorder.txt").includes("Trails.esp"),
    "disabling a plugin updates Plugins.txt and retains its place in loadorder.txt");
  await invoke("purge");
  check(!exists(steam, `${data}/Trails.esp`) && !exists(steam, `${paks}/~mods/Trails.pak`)
    && !exists(steam, `${win64}/ue4ss/Mods/TrailMenu/enabled.txt`), "purge removes deployed Gamebryo, Unreal, and UE4SS files");
  check(list(steam, "Plugins.txt").join() === "Oblivion.esm,Knights.esp" && exists(steam, `${paks}/Misplaced.pak`),
    "purge keeps the official plugins and unmanaged pak");

  await page.evaluate((root) => window.__hearth.manageGame("oblivionremastered", root), xboxParent);
  check(await page.evaluate(() => window.__hearth.game.store) === "xbox", "manual selection of the Xbox parent finds its Content install");
  await invoke("deploy");
  check(exists(xbox, `${wingdk}/ue4ss/Mods/TrailMenu/Scripts/main.lua`) && !exists(xbox, `${win64}/ue4ss`),
    "same staged UE4SS mod deploys to WinGDK without a Win64 directory");
  check(!list(xbox, "Plugins.txt").includes("Trails.esp") && exists(xbox, `${data}/Trails.esp`),
    "redeploying a profile keeps its disabled plugin off");
  await invoke("set_plugin_active", { name: "Trails.esp", active: true });
  check(exists(xbox, `${paks}/~mods/Trails.pak`) && list(xbox, "Plugins.txt").includes("Trails.esp"),
    "Game Pass uses the same pak directory and in-game Plugins.txt");
  check(await waitForIssue("obse64-unsupported-store"), "health reports that OBSE64 needs the Steam edition");
  await invoke("purge");
  check(!exists(xbox, `${wingdk}/ue4ss/Mods/TrailMenu/enabled.txt`) && exists(xbox, "gamelaunchhelper.exe"),
    "Game Pass purge removes the deployed files and keeps the Xbox launcher");
} finally {
  await browser.close();
}
console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
process.exit(failures ? 1 : 0);

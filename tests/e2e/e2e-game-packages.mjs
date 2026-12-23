// Synthetic installations only. Cancel Play before the desktop can start a process.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { connectDesktop } from "./desktop.mjs";

const fixture = process.argv[2];
const { browser, page } = await connectDesktop();
const invoke = (cmd) => page.evaluate((c) => window.__TAURI_INTERNALS__.invoke(c), cmd);
const manage = async (id, folder) => {
  const root = path.join(fixture, "game", folder);
  await page.evaluate(([id, root]) => window.__hearth.manageGame(id, root), [id, root]);
  assert.equal(await page.evaluate(() => window.__hearth.game.id), id);
  return root;
};
async function install(file) {
  await page.evaluate((p) => window.__hearth.installFiles([p]), path.join(fixture, "archives", "packages", file));
  await page.waitForFunction(() => !window.__hearth.deploying && !window.__hearth.deployDirty);
}
const health = async () => page.evaluate(async () => {
  await window.__hearth.refreshHealth();
  return window.__hearth.health.map((issue) => issue.title).join(" ");
});
async function cancelPlay(text) {
  await page.evaluate(() => { void window.__hearth.playGame(); });
  await page.getByText(text, { exact: true }).waitFor({timeout: 10000});
  await page.getByRole("button", { name: "Cancel", exact: true }).last().click();
  await page.waitForFunction(() => !window.__hearth.launchingGame);
}
try {
  const world = await manage("monsterhunterworld", "World");
  await install("Armor.zip");
  assert.ok(fs.existsSync(path.join(world, "nativePC/plugins/armor.dll")));
  for (const extra of ["modinfo.ini", "preview.png", "Mod page.url", "Screenshots"]) {
    assert.ok(!fs.existsSync(path.join(world, extra)), extra);
  }
  await page.waitForTimeout(600);
  assert.match(await health(), /Stracker/);
  await install("Loader.zip");
  await page.waitForTimeout(600);
  assert.doesNotMatch(await health(), /Stracker|REFramework/);
  assert.equal(fs.readFileSync(path.join(world, "dinput8.dll"), "utf8"), "loader");
  await invoke("purge");
  assert.equal(fs.readFileSync(path.join(world, "dinput8.dll"), "utf8"), "original");
  assert.ok(!fs.existsSync(path.join(world, "nativePC/plugins/armor.dll")));
  console.log("PASS  World plugin detection, Stracker installation and original DLL restoration");

  const red = await manage("reddeadredemption2", "RedDead");
  await install("Horse.zip");
  assert.ok(fs.existsSync(path.join(red, "Horse.asi")));
  assert.ok(fs.existsSync(path.join(red, "lml/Horse/install.xml")));
  await cancelPlay("Use Story Mode only");
  await invoke("purge");
  assert.ok(!fs.existsSync(path.join(red, "Horse.asi")));
  console.log("PASS  RDR2 script and LML routing, Story Mode warning and purge");

  const banner = await manage("mountandblade2bannerlord", "Bannerlord");
  await install("Kingdom.zip");
  assert.deepEqual((await invoke("bannerlord_order")).slice(-2), ["Library", "Extra"]);
  await cancelPlay("Single-player module order");
  await install("Missing.zip");
  await invoke("rescan_health");
  assert.match(await health(), /Check Bannerlord/);
  await assert.rejects(invoke("bannerlord_order"), /Quest needs MissingLib/);
  console.log("PASS  Missing required modules are reported in Health and block launch");
  await invoke("purge");
  assert.ok(!fs.existsSync(path.join(banner, "Modules/Library/SubModule.xml")));
  assert.ok(fs.existsSync(path.join(banner, "Modules/Native/SubModule.xml")));
  console.log("PASS  Bannerlord dependency order, Play preview and preservation of base modules");

  const lethal = await manage("lethalcompany", "Lethal");
  assert.equal(await page.evaluate(() => window.__hearth.game.support), "community");
  await install("Tool.zip");
  assert.ok(fs.existsSync(path.join(lethal, "BepInEx/plugins/Tool.dll")));
  assert.ok(!fs.existsSync(path.join(lethal, "BepInEx/plugins/icon.png")));
  await invoke("purge");
  assert.ok(!fs.existsSync(path.join(lethal, "BepInEx/plugins/Tool.dll")));
  console.log("PASS  Community definition routes and purges BepInEx plugins");

  for (const [id, folder, archive, dest, loader] of [
    ["residentevil42023", "VillageSquare", "Script.zip", "reframework/autorun/Script.lua", "REFramework"],
    ["megabonk", "Megabonk", "Tool.zip", "Mods/Tool.dll", "MelonLoader"],
    ["schedule1", "Schedule", "Labelled.zip", "Mods/Example.dll", "MelonLoader"],
  ]) {
    const root = await manage(id, folder);
    await install(archive);
    assert.ok(fs.existsSync(path.join(root, dest)), dest);
    await invoke("rescan_health");
    assert.match(await health(), new RegExp(loader));
    await invoke("purge");
    assert.ok(!fs.existsSync(path.join(root, dest)));
  }
  console.log("PASS  Community script and plugin deployment, loader warnings and purge");

  const expedition = await manage("clairobscurexpedition33", "Expedition");
  await install("Outfit.zip");
  const files = [
    ...["pak", "ucas", "utoc"].map(ext => path.join(expedition, "Sandfall/Content/Paks/~mods", "Outfit." + ext)),
    path.join(expedition, "Sandfall/Binaries/Win64/ue4ss/Mods/Outfit/Scripts/main.lua"),
  ];
  for (const file of files) assert.ok(fs.existsSync(file), file);
  await invoke("rescan_health");
  assert.match(await health(), /UE4SS/);
  await invoke("purge");
  for (const file of files) assert.ok(!fs.existsSync(file), file);
  console.log("PASS  Unreal IoStore and UE4SS install, loader warning and purge");

  const borderlands = await manage("borderlands4", "Borderlands");
  const original = path.join(borderlands, "OakGame/Content/Paks/Original.pak");
  await install("Original.zip");
  assert.equal(fs.readFileSync(original, "utf8"), "replacement");
  await invoke("purge");
  assert.equal(fs.readFileSync(original, "utf8"), "original");
  console.log("PASS  Paks root deployment restores the original after purge");
} finally {
  await browser.close();
}

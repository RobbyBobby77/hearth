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
async function cancelPlay(title, text) {
  await page.evaluate(() => { void window.__hearth.playGame(); });
  await page.getByText(title, { exact: true }).waitFor({timeout: 10000});
  if (text) await page.getByText(text).waitFor({timeout: 10000});
  await page.getByRole("button", { name: "Cancel", exact: true }).last().click();
  await page.waitForFunction(() => !window.__hearth.launchingGame);
}
try {
  const world = await manage("monsterhunterworld", "World");
  await page.evaluate(() => { window.__hearth.view = "games"; });
  await page.getByText("Beta", { exact: true }).first().waitFor({timeout: 10000});
  assert.equal(await page.getByText("Experimental", { exact: true }).count(), 0);
  await page.evaluate(() => { window.__hearth.view = "mods"; });
  console.log("PASS  Games with their own rules in testing are labelled Beta");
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

  const banner = await manage("mountandblade2bannerlord", "steamapps/common/Bannerlord");
  const launcher = path.join(fixture, "documents/Mount and Blade II Bannerlord/Configs/LauncherData.xml");
  const choices = fs.readFileSync(launcher, "utf8");
  await install("Kingdom.zip");
  const lineup = await invoke("bannerlord_order");
  assert.deepEqual(lineup.modules,
    ["Native", "SandBoxCore", "Sandbox", "StoryMode", "NavalDLC", "Taverns", "Library", "Extra"]);
  assert.deepEqual(lineup.names.slice(4, 6), ["War Sails", "Tavern Keepers"]);
  await cancelPlay("Single-player module order", "so staying off: CustomBattle and Quarry.");
  await cancelPlay("Single-player module order", "so also loading: War Sails and Tavern Keepers.");
  assert.equal(fs.readFileSync(launcher, "utf8"), choices);
  console.log("PASS  Bannerlord loads its own launcher's choices with Hearth's mods and names the rest");
  await invoke("purge");
  assert.deepEqual((await invoke("bannerlord_order")).modules, lineup.modules.slice(0, 6));
  await invoke("rescan_health");
  assert.doesNotMatch(await health(), /Check Bannerlord/);
  await invoke("deploy");
  assert.deepEqual((await invoke("bannerlord_order")).modules, lineup.modules);
  console.log("PASS  Purging Bannerlord keeps launcher and Workshop choices until redeployment");
  await install("Fleet.zip");
  await assert.rejects(invoke("bannerlord_order"), /Fleet needs Quarry, which is installed but not turned on/);
  // Do what the message says: turn it on in Bannerlord's own launcher.
  const off = "<Id>Quarry</Id><IsSelected>false";
  assert.ok(choices.includes(off));
  fs.writeFileSync(launcher, choices.replace(off, off.replace("false", "true")));
  assert.deepEqual((await invoke("bannerlord_order")).modules.slice(-4), ["Quarry", "Library", "Extra", "Fleet"]);
  console.log("PASS  A mod that needs a module the launcher has off says how to turn it on");
  // The launcher still lists a mod after it's turned off in Hearth.
  const fleet = "<UserModData><Id>Fleet</Id><IsSelected>true</IsSelected></UserModData></ModDatas>";
  fs.writeFileSync(launcher, fs.readFileSync(launcher, "utf8").replace("</ModDatas>", fleet));
  await page.evaluate(() => window.__hearth.setEnabled(window.__hearth.mods.find((mod) => mod.name === "Fleet"), false));
  await page.waitForFunction(() => !window.__hearth.deploying && !window.__hearth.deployDirty);
  assert.ok(!fs.existsSync(path.join(banner, "Modules/Fleet/SubModule.xml")));
  const without = await invoke("bannerlord_order");
  assert.deepEqual(without.modules.slice(-3), ["Quarry", "Library", "Extra"]);
  assert.doesNotMatch(without.notes.join(" "), /Fleet/);
  console.log("PASS  A mod that's off in Hearth stays out, even if the launcher still lists it");
  await install("Missing.zip");
  await invoke("rescan_health");
  assert.match(await health(), /Check Bannerlord/);
  await assert.rejects(invoke("bannerlord_order"), /Quest needs MissingLib/);
  console.log("PASS  Missing required modules are reported in Health and block launch");
  await invoke("purge");
  assert.ok(!fs.existsSync(path.join(banner, "Modules/Library/SubModule.xml")));
  for (const kept of ["Native", "NavalDLC"]) {
    assert.ok(fs.existsSync(path.join(banner, "Modules", kept, "SubModule.xml")), kept);
  }
  console.log("PASS  Bannerlord dependency order, Play preview and preservation of base modules");

  const lethal = await manage("lethalcompany", "Lethal");
  assert.equal(await page.evaluate(() => window.__hearth.game.support), "community");
  await install("Tool.zip");
  assert.ok(fs.existsSync(path.join(lethal, "BepInEx/plugins/Tool.dll")));
  assert.ok(!fs.existsSync(path.join(lethal, "BepInEx/plugins/icon.png")));
  await cancelPlay("Check the game’s mod rules");
  await invoke("rescan_health");
  await health();
  await page.evaluate(() => { window.__hearth.healthOpen = true; });
  const readiness = page.getByRole("region", { name: "Game readiness" });
  await readiness.getByRole("button", { name: "Works", exact: true }).click();
  await readiness.getByText("You marked this setup as working.").waitFor();
  await readiness.getByRole("button", { name: "Safe mode" }).click();
  await readiness.getByRole("button", { name: "Turn off managed mods" }).click();
  await page.waitForFunction(() => window.__hearth.restorable && !window.__hearth.deploying && !window.__hearth.deployDirty);
  assert.ok(!fs.existsSync(path.join(lethal, "BepInEx/plugins/Tool.dll")));
  await readiness.getByText("This setup has changed since your last report.").waitFor();
  await readiness.getByRole("button", { name: /Restore 1 mod/ }).click();
  await page.waitForFunction(() => !window.__hearth.restorable && !window.__hearth.deploying && !window.__hearth.deployDirty);
  assert.ok(fs.existsSync(path.join(lethal, "BepInEx/plugins/Tool.dll")));
  await page.evaluate(() => { window.__hearth.healthOpen = false; });
  console.log("PASS  Community launch warning, local report, safe mode and restore");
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
  const marker = path.join(expedition, "Sandfall/Binaries/Win64/ue4ss/Mods/Outfit/enabled.txt");
  assert.ok(!fs.existsSync(marker));
  const options = (orderPaks, activateScripts) => page.evaluate(([orderPaks, activateScripts]) => {
    const game = window.__hearth.game;
    return window.__TAURI_INTERNALS__.invoke("unreal_options", {
      game: game.id, profile: game.activeProfile, options: { orderPaks, activateScripts },
    });
  }, [orderPaks, activateScripts]);
  await options(true, true);
  assert.ok(fs.existsSync(marker));
  for (const file of files.slice(0, 3)) {
    assert.ok(!fs.existsSync(file));
    assert.ok(fs.existsSync(file.replace("Outfit.", "000001-Outfit.")));
  }
  const originalProfile = await page.evaluate(() => window.__hearth.game.activeProfile);
  const copy = await page.evaluate(async (id) => {
    const app = window.__hearth;
    if (!await app.duplicateProfile(id, "Outfit copy")) throw new Error("Could not copy profile");
    return app.game.profiles.find((p) => p.name === "Outfit copy").id;
  }, originalProfile);
  async function switchTo(id) {
    await page.evaluate((id) => window.__hearth.switchProfile(id), id);
    await page.waitForFunction((id) => window.__hearth.game.activeProfile === id &&
      !window.__hearth.deploying && !window.__hearth.deployDirty, id);
  }
  await switchTo(copy);
  assert.ok(fs.existsSync(marker));
  const prefixed = files[0].replace("Outfit.", "000001-Outfit.");
  assert.ok(fs.existsSync(prefixed));
  await options(false, false);
  assert.ok(!fs.existsSync(marker) && !fs.existsSync(prefixed));
  await switchTo(originalProfile);
  assert.ok(fs.existsSync(marker) && fs.existsSync(prefixed));
  assert.ok(await page.evaluate((id) => window.__hearth.deleteProfile(id), copy));
  console.log("PASS  Copied profiles keep Unreal deployment choices and can change them independently");
  await options(false, true);
  assert.ok(fs.existsSync(marker));
  for (const file of files) assert.ok(fs.existsSync(file));
  await invoke("purge");
  assert.ok(!fs.existsSync(marker));
  for (const file of files) assert.ok(!fs.existsSync(file), file);
  console.log("PASS  Unreal IoStore and UE4SS install, loader warning and purge");

  const borderlands = await manage("borderlands4", "Borderlands");
  const original = path.join(borderlands, "OakGame/Content/Paks/Original.pak");
  await install("Original.zip");
  assert.equal(fs.readFileSync(original, "utf8"), "replacement");
  await invoke("purge");
  assert.equal(fs.readFileSync(original, "utf8"), "original");
  console.log("PASS  Paks root deployment restores the original after purge");

  const manual = await manage("daemonxmachinatitanicscion", "ManualSample");
  await assert.rejects(page.evaluate((root) => window.__TAURI_INTERNALS__.invoke("manage_game", {
    game: "runefactoryguardiansofazuma", path: root,
  }), manual), /already looks after Daemon X Machina/);
  console.log("PASS  Community games with an identical layout cannot share a manual install");
} finally {
  await browser.close();
}

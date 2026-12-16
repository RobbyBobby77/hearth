// Exercise the real game-management and deployment commands on a fake install.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { connectDesktop } from "./desktop.mjs";

const [fixture] = process.argv.slice(2);
const game = path.join(fixture, "game", "Kerbal Space Program");
const archive = path.join(fixture, "archives", "basic", "kerbalspaceprogram", "Example.zip");
const badge = "Installs and deploys mods with limited game-specific support.";
const { browser, page } = await connectDesktop();

try {
  // Make Welcome's found and manual rows deterministic regardless of real Steam installs.
  await page.evaluate((install) => {
    for (const game of window.__hearth.state.games) {
      game.detected = game.id === "kerbalspaceprogram" ? [{ path: install, store: "steam" }] : [];
    }
  }, game);
  const found = page.getByRole("button", { name: /Kerbal Space Program/ });
  await found.getByTitle(badge).and(found.getByText("Basic", { exact: true })).waitFor();
  await page.getByRole("button", { name: "My game isn't here" }).click();
  const locate = page.getByRole("button", { name: /Breaking Wheel/ });
  await locate.getByTitle(badge).and(locate.getByText("Basic", { exact: true })).waitFor();
  await found.click();
  await page.waitForFunction(() => window.__hearth.game?.id === "kerbalspaceprogram");
  const managed = await page.evaluate(() => window.__hearth.game);
  assert.equal(managed.support, "basic");
  assert.equal(managed.path, game);
  console.log("PASS  Welcome labels found and manually located Basic games");

  await page.evaluate((file) => window.__hearth.installFiles([file]), archive);
  await page.waitForFunction(() => !window.__hearth.deploying && !window.__hearth.deployDirty);
  const deployed = path.join(game, "GameData", "ExampleParts", "Parts", "part.cfg");
  assert.equal(fs.readFileSync(deployed, "utf8"), "example mod");
  assert.equal(fs.existsSync(path.join(game, "GameData", "GameData")), false);
  console.log("PASS  Basic install deploys into GameData");

  const rar = fileURLToPath(new URL("../../crates/hearth-install/tests/fixtures/compressed.rar", import.meta.url));
  await page.evaluate((file) => window.__hearth.installFiles([file]), rar);
  await page.waitForFunction(() => !window.__hearth.deploying && !window.__hearth.deployDirty);
  assert.equal(fs.statSync(path.join(game, "GameData", "Textures", "stream.bsa")).size, 1507328);
  assert.equal(fs.statSync(path.join(game, "GameData", "Docs", "note.txt")).size, 65536);
  console.log("PASS  Solid RAR5 installs and deploys both entries");

  await page.getByRole("button", { name: "Games", exact: true }).click();
  const tile = page.getByRole("article", { name: "Kerbal Space Program" });
  await tile.getByTitle(badge).and(tile.getByText("Basic", { exact: true })).waitFor();
  assert.equal(await page.getByRole("button", { name: "Load order" }).count(), 0);
  console.log("PASS  Games shows the Basic badge and omits load order");

  await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("purge"));
  assert.equal(fs.existsSync(deployed), false);
  assert.equal(fs.existsSync(path.join(game, "GameData", "Squad")), true);
  console.log("PASS  Purge removes deployed files and keeps the stock install");

  const elex = path.join(fixture, "game", "Elex");
  await page.evaluate((install) => window.__hearth.manageGame("elex", install), elex);
  await page.waitForFunction(() => window.__hearth.game?.id === "elex");
  const pakArchive = path.join(fixture, "archives", "basic", "elex", "Example.zip");
  await page.evaluate((file) => window.__hearth.installFiles([file]), pakArchive);
  await page.waitForFunction(() => !window.__hearth.deploying && !window.__hearth.deployDirty);
  assert.equal(fs.readFileSync(path.join(elex, "data", "packed", "Example.pak"), "utf8"), "example mod");
  assert.equal(fs.existsSync(path.join(elex, "data", "packed", "wrapped")), false);
  console.log("PASS  Imported Elex rule installs a wrapped .pak into data/packed");

  const originalId = await page.evaluate(() => window.__hearth.mods[0].id);
  const duplicate = page.getByRole("dialog", { name: "Mod already installed" });
  await page.evaluate((file) => window.__hearth.installFiles([file]), pakArchive);
  await duplicate.getByRole("button", { name: "Replace", exact: true }).click();
  await page.waitForFunction(() => window.__hearth.toasts.some((t) => t.title.startsWith("Reinstalled ")));
  assert.deepEqual(await page.evaluate(() => window.__hearth.mods.map((m) => m.id)), [originalId]);
  await page.evaluate((file) => window.__hearth.installFiles([file]), pakArchive);
  await duplicate.getByRole("button", { name: "Install a copy" }).click();
  await page.waitForFunction(() => window.__hearth.mods.length === 2 && !window.__hearth.deploying && !window.__hearth.deployDirty);
  const copies = await page.evaluate(() => window.__hearth.mods.map(({ id, name }) => ({ id, name })));
  assert.ok(copies.some((m) => m.id === originalId));
  assert.ok(copies.some((m) => m.id !== originalId && m.name.endsWith("(copy 2)")));
  assert.equal(await page.evaluate(() => window.__hearth.toasts.some((t) => t.kind === "error")), false);
  console.log("PASS  Replace preserves the original row and Install a copy makes a distinct mod");
} finally {
  await browser.close();
}

// Update a real fixture installation against the loopback Nexus server.
// Exercise the cases where a downloaded file isn't an installed update.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { connectDesktop, sandboxDesktopEnv } from "./desktop.mjs";
import { mockNexusUrl } from "./ports.mjs";

const [fixture, shots, exe] = process.argv.slice(2);
const game = path.join(fixture, "game", "Skyrim Special Edition");
const read = (file) => fs.readFileSync(path.join(game, "Data", "textures", file), "utf8");
const { browser, page } = await connectDesktop();
const set = (query) => fetch(`${mockNexusUrl}/__set?${query}`).then((r) => r.json());
const button = (name) => page.getByRole("button", { name, exact: true });
const group = (name) => page.getByRole("region", { name, exact: true });
const downloads = () => page.evaluate(() => (window.__hearth.view = "downloads"));
const notice = page.getByRole("region", { name: "Latest mod update" });
const history = page.getByRole("dialog", { name: "Mod update history" });
const newest = history.locator("section").first();
const send = (link) => execFileSync(exe, [`nxm://skyrimspecialedition/mods/${link}`], {
  env: sandboxDesktopEnv(fixture), timeout: 20_000, windowsHide: true,
});
const signIn = async (premium) => {
  await set(`premium=${premium ? 1 : 0}`);
  await page.evaluate(async () => {
    window.__hearth.state = await window.__TAURI_INTERNALS__.invoke("nexus_set_api_key", { key: "e2e-key" });
  });
};
const results = async (summary) => {
  await notice.getByText(summary, { exact: true }).waitFor();
  await button("View results").click();
  await newest.getByText(summary, { exact: true }).waitFor();
};
const close = async () => {
  await page.keyboard.press("Escape");
  await history.waitFor({ state: "hidden" });
};

const requests = () => fetch(`${mockNexusUrl}/__requests`).then((r) => r.json());
const limitLink = (modId, fileId, seconds) => set(`rateLimit=1&rateLimitSeconds=${seconds}&rateLimitPath=${
  encodeURIComponent(`/v1/games/skyrimspecialedition/mods/${modId}/files/${fileId}/download_link.json`)}`);

try {
  await page.evaluate((path) => window.__hearth.manageGame("skyrimse", path), game);
  // Signing in looks up the game's category list, unless automatic checks are off.
  const categoryList = "/v1/games/skyrimspecialedition.json";
  const automatic = page.getByRole("switch", { name: "Check for mod updates automatically", exact: true });
  await page.evaluate(() => (window.__hearth.view = "settings"));
  assert.equal(await automatic.getAttribute("aria-checked"), "true");
  await automatic.click();
  await page.waitForFunction(() => window.__hearth.state?.automaticChecks === false);
  await page.reload();
  await page.waitForFunction(() => window.__hearth?.ready && !document.querySelector("[data-intro]"));
  await page.evaluate(() => (window.__hearth.view = "settings"));
  assert.equal(await automatic.getAttribute("aria-checked"), "false");
  await signIn(true);
  await page.waitForTimeout(1500);
  assert.equal((await requests())[categoryList], undefined);
  await automatic.click();
  await page.waitForFunction(() => window.__hearth.state?.automaticChecks === true);
  await signIn(true);
  for (let tries = 0; !((await requests())[categoryList] > 0); tries++) {
    assert.ok(tries < 50, "with automatic checks on, signing in looks up the category list");
    await page.waitForTimeout(200);
  }
  console.log("PASS  automatic checks start on, stay off once turned off, and while off signing in asks Nexus Mods nothing more");
  await signIn(true);
  for (const file of [41, 51]) {
    send(file === 41 ? "4444/files/41?user_id=1" : "5555/files/51?user_id=1");
    if (file === 51) {
      await page.getByText("Frost", { exact: true }).click();
      await button("Install").click();
    }
    await page.waitForFunction((id) => window.__hearth.mods.some((m) => m.nexus?.fileId === id)
      && !window.__hearth.deployDirty && !window.__hearth.deploying, file);
  }
  await set("updates=1");
  await signIn(false);
  await page.evaluate(() => (window.__hearth.view = "mods"));
  await button("Check for updates").click();
  await button("Updates (2)").waitFor();
  await button("Update all").click();
  await page.waitForFunction(() => window.__hearth.modUpdateGuide?.count === 2);
  await button("Cancel").click();
  await results("1 cancelled · 1 skipped");
  assert.equal(await newest.getByText("Cancelled", { exact: true }).count(), 1);
  assert.equal(await newest.getByText("Skipped", { exact: true }).count(), 1);
  await close();
  assert.equal(await button("Updates (2)").count(), 1);
  console.log("PASS  cancelling the free-account guide distinguishes cancelled and unattempted updates");

  await signIn(true);
  await set("askAgain=1");
  await button("Update Winter Lanterns").click();
  const wizard = page.getByRole("dialog", { name: "Winter Lanterns" });
  await wizard.waitFor();
  assert.equal(await page.evaluate(() => window.__hearth.modUpdateProgress?.stage), "choosing");
  await wizard.getByRole("button", { name: "Cancel" }).click();
  await results("1 cancelled");
  assert.equal(await newest.getByText("Updated", { exact: true }).count(), 0);
  assert.equal(read("lanterns/glass.dds"), "old frost glass");
  await close();
  await downloads();
  const notInstalled = group("Updates not installed");
  await notInstalled.getByText("Winter Lanterns", { exact: true }).waitFor();
  await notInstalled.getByRole("button", { name: "Go to Mods" }).click();
  console.log("PASS  cancelling the installer after download keeps the old version and reports cancellation");

  await set("askAgain=0&holdUpdate=1");
  await button("Update Woven Banners").click();
  await page.getByRole("status").filter({ hasText: "Downloading · 1 of 1" }).waitFor();
  await button("View downloads").click();
  await button("Pause Woven Banners").click();
  await button("Resume Woven Banners").waitFor();
  await page.evaluate(() => (window.__hearth.view = "mods"));
  await page.getByRole("status").filter({ hasText: "Download paused · 1 of 1" }).waitFor();
  await button("View downloads").click();
  await button("Resume Woven Banners").click();
  await button("Pause Woven Banners").waitFor();
  console.log("PASS  pausing and resuming a transfer keeps the update queued and reports the paused state");
  await button("Cancel Woven Banners").click();
  await page.waitForFunction(() => window.__hearth.modUpdateHistory.length === 3);
  await page.evaluate(() => (window.__hearth.view = "mods"));
  await results("1 cancelled");
  assert.equal(await newest.getByText("Woven Banners", { exact: true }).count(), 1);
  await close();
  console.log("PASS  cancelling a download releases the queue and keeps the correct mod in history");

  await set("holdUpdate=0&failDownload=1");
  await button("Update Woven Banners").click();
  await results("1 failed");
  assert.equal(await newest.getByText(/^Download failed\./).count(), 1);
  await close();
  assert.equal(read("banners/banner.dds"), "old banner");
  await downloads();
  const failed = group("Failed");
  await failed.getByText("Woven Banners", { exact: true }).waitFor();
  assert.equal(await button("Retry Woven Banners").count(), 0);
  const retryError = await page.evaluate(async () => {
    const { id } = window.__hearth.downloads.find((d) => d.modUpdate && d.state === "failed");
    return window.__TAURI_INTERNALS__.invoke("resume_download", { id }).catch((e) => JSON.stringify(e));
  });
  assert.match(retryError, /Start this update again from the Mods page/);
  await failed.getByRole("button", { name: "Go to Mods" }).click();
  console.log("PASS  a failed transfer can only be restarted through Mods so the update will be installed");

  await set("failDownload=0&broken=1");
  const lanternsLink = "/v1/games/skyrimspecialedition/mods/5555/files/52/download_link.json";
  const lanternsLinksBefore = (await requests())[lanternsLink] ?? 0;
  await limitLink(5555, 52, 4);
  await button("Update all").click();
  await page.getByRole("status").filter({ hasText: /Waiting for the Nexus Mods request limit · \d of 2/ }).waitFor();
  await results("1 mod updated · 1 failed");
  assert.equal((await requests())[lanternsLink] - lanternsLinksBefore, 2);
  assert.equal(await newest.getByRole("listitem").filter({ hasText: "Woven Banners" }).getByText("Failed", { exact: true }).count(), 1);
  assert.equal(await newest.getByRole("listitem").filter({ hasText: "Winter Lanterns" }).getByText("2.0 → 2.1").count(), 1);
  assert.equal(read("banners/banner.dds"), "old banner");
  assert.equal(read("lanterns/glass.dds"), "new frost glass");
  await page.screenshot({ path: path.join(shots, "mixed-mod-updates.png"), animations: "disabled",
    mask: [page.getByText(/[a-z]:[\\/]/i)] });
  await close();
  await button("Updates (1)").waitFor();
  console.log("PASS  a partial batch waits out the request limit, reports each outcome and leaves only the failed update pending");

  await set("broken=0");
  await limitLink(4444, 42, 60);
  await button("Update Woven Banners").click();
  const waiting = page.getByRole("status").filter({ hasText: "Waiting for the Nexus Mods request limit · 1 of 1" });
  await waiting.waitFor();
  assert.match(await waiting.innerText(), /Woven Banners · continues at \S/);
  await button("Stop").click();
  await results("1 skipped");
  await close();
  await button("Updates (1)").waitFor();
  assert.equal(read("banners/banner.dds"), "old banner");
  console.log("PASS  Stop ends an update waiting for the request limit and leaves it available");

  await set("broken=0");
  await signIn(false);
  await button("Update Woven Banners").click();
  await page.waitForFunction(() => window.__hearth.modUpdateGuide?.count === 1);
  // Deliver the mock link as if handed off from the browser. No site clicks.
  send("4444/files/42?key=fixture&expires=9999999999&user_id=1");
  await notice.getByText(/Woven Banners · 1\.2 → 1\.3/).waitFor();
  assert.equal(read("banners/banner.dds"), "new banner");
  assert.equal(await page.getByText("Updated Woven Banners", { exact: true }).count(), 1);
  console.log("PASS  a successful single update shows its name and both versions exactly once in the notification");
  await downloads();
  await group("Finished").getByText(/Update installed/).nth(1).waitFor();
  assert.equal(await group("Finished").getByText(/Update installed/).count(), 2);
  assert.equal(await group("Failed").count(), 0);
  assert.equal(await group("Updates not installed").count(), 0);
  assert.equal(await group("Finished").getByText(/A later attempt installed this update/).count(), 3);
  console.log("PASS  Downloads confirms only the two updates that were actually installed");

  await page.reload();
  await page.waitForFunction(() => window.__hearth?.ready && !document.querySelector("[data-intro]"));
  await button("Update history").click();
  await newest.getByText("1.2 → 1.3", { exact: true }).waitFor();
  assert.equal(await history.locator("section").count(), 7);
  assert.equal(await history.getByText("1 mod updated · 1 failed", { exact: true }).count(), 1);
  assert.equal(await page.evaluate(() => window.__hearth.modUpdateHistory.every((r) => !Object.keys(r.errors).length)), true);
  console.log("PASS  reopening the interface restores outcomes in order without keeping raw error messages");
} finally {
  await browser.close();
}

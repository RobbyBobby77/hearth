// Collection install e2e against the mock Nexus server.
// Usage: node e2e-collections.mjs <fixture dir> <screenshot dir> <hearth-app.exe> <app pid>
import { connectDesktop, debuggerUrl, sandboxDesktopEnv } from "./desktop.mjs";
import { mockNexusUrl as MOCK, viteUrl } from "./ports.mjs";
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots, appExe, initialPid] = process.argv.slice(2);
if (!/^\d+$/.test(initialPid)) throw new Error("Run through run.ps1 so the suite owns the app it restarts.");
const data = path.join(fixture, "game", "Skyrim Special Edition", "Data");
const game = path.dirname(data);
const pluginsTxt = path.join(fixture, "localappdata", "Skyrim Special Edition", "plugins.txt");
const LINK = "https://www.nexusmods.com/games/skyrimspecialedition/collections/testcol";
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};
const read = (p) => (fs.existsSync(p) ? fs.readFileSync(p, "utf8") : null);

const checkpoint = path.join(fixture, "hearth-data", "collections.json");
const cache = path.join(fixture, "hearth-data", "tmp", "collections", "testcol-1");
const currentCache = () => path.join(cache, fs.readFileSync(path.join(cache, "current"), "utf8"));
const sandboxEnv = sandboxDesktopEnv(fixture);
let browser, page, restarted;
let appPid = Number(initialPid);
process.once("exit", () => {
  if (restarted?.exitCode === null) {
    try { execFileSync("taskkill.exe", ["/T", "/F", "/PID", String(restarted.pid)], { stdio: "ignore" }); } catch {}
  }
});
async function connect() {
  await waitUntil(async () => (await fetch(`${debuggerUrl}/json/list`).then((r) => r.json()))
    .some((target) => target.url.startsWith(`${viteUrl}/`)), "main webview");
  ({ browser, page } = await connectDesktop());
}

async function waitUntil(pred, what) {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (await Promise.resolve().then(pred).catch(() => false)) return;
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  throw new Error(`timed out waiting for ${what}`);
}

async function restart(session, item, expectedState, afterStop = () => {}) {
  await waitUntil(() => {
    const saved = JSON.parse(fs.readFileSync(checkpoint, "utf8"))[session];
    return saved?.items.some((i) => i.planned.name === item && i.state === expectedState);
  }, "the collection checkpoint");
  execFileSync("taskkill.exe", ["/T", "/F", "/PID", String(appPid)], { stdio: "ignore" });
  await browser.close();
  await waitUntil(() => fetch(`${debuggerUrl}/json/version`).then(() => false, () => true), "the old app to stop");
  afterStop();
  restarted = spawn(appExe, { env: sandboxEnv, stdio: "ignore", windowsHide: true });
  await new Promise((resolve, reject) => restarted.once("spawn", resolve).once("error", reject));
  appPid = restarted.pid;
  await connect();
  await hearth(() => (window.__hearth.view = "collections"));
}

const downloadedFiles = () => fetch(`${MOCK}/__downloads`).then((r) => r.json());
const shot = (name) => page.screenshot({
  path: path.join(shots, `${name}.png`),
  animations: "disabled",
  mask: [page.getByText(/[a-z]:[\\/]/i)],
  maskColor: "#30343a",
});
const hearth = (fn, arg) => page.evaluate(fn, arg);
const invoke = (cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
const settle = (ms = 500) => page.waitForTimeout(ms);
const session = () => hearth(() => window.__hearth.collections[0] ?? null);
async function waitFor(pred, what, timeout = 60000) {
  const t0 = Date.now();
  for (;;) {
    const s = await session();
    if (s && pred(s)) return s;
    if (Date.now() - t0 > timeout) {
      console.log("  last state:", JSON.stringify(s?.items?.map((i) => `${i.name}:${i.state}${i.error ? "(" + i.error + ")" : ""}`)), s?.stage);
      throw new Error(`timed out waiting for ${what}`);
    }
    await settle(300);
  }
}
const state = (s, name) => s.items.find((i) => i.name === name)?.state;
async function sendNxm(link) {
  // The same path a browser click takes: a second launch hands the link over.
  // Same sandbox as the app under test, so even this short-lived launch never
  // touches the real Hearth data folder (it logs before handing the link over).
  await new Promise((resolve, reject) => spawn(appExe, [link], { stdio: "ignore", env: sandboxEnv }).on("exit", resolve).on("error", reject));
}

await connect();
await hearth((p) => window.__hearth.manageGame("skyrimse", p), game);
await settle();

// ---------- Connecting: the guided "copy on Nexus, Paste & connect" flow ----------
await fetch(`${MOCK}/__set?premium=1`);
// Debug builds read "the clipboard" from the sandbox under HEARTH_E2E_FIXTURE,
// so the suite never reads or replaces the real one.
const clipboardFile = path.join(fixture, "clipboard.txt");
const copy = (text) => fs.writeFileSync(clipboardFile, text);
await hearth(() => window.__hearth.connectNexus());
await settle(400);
check(await hearth(() => window.__hearth.view === "browse" && window.__hearth.nexusGuide), "Connect opens the key page with instructions");
await shot("c00-connect-guide");
await hearth(() => window.__hearth.pasteNexusKey());
check(!(await hearth(() => window.__hearth.state.nexus)), "an empty clipboard is rejected");
copy("just some copied text");
await hearth(() => window.__hearth.pasteNexusKey());
check(!(await hearth(() => window.__hearth.state.nexus)), "random clipboard text is rejected, not sent to Nexus");
copy("e2eTestKey0123456789abcdefABCDEF==--e2eIv==--e2eTag==");
await hearth(() => window.__hearth.pasteNexusKey());
await settle(300);
let st = await hearth(() => window.__hearth.state);
check(st.nexus?.isPremium === true, "Paste & connect signs in (premium account)");
check(await hearth(() => !window.__hearth.nexusGuide), "the guide closes after connecting");

await hearth(() => (window.__hearth.view = "collections"));
await hearth((l) => window.__hearth.previewCollection(l), LINK);
const preview = await hearth(() => window.__hearth.collectionPreview);
check(preview?.name === "Test Collection" && preview.author === "Tester", "preview shows name and author");
check(preview?.mods.length === 5, `preview lists all 5 entries (${preview?.mods.length})`);
check(preview?.mods.find((m) => m.name === "Optional Snow")?.optional === true, "optional mod marked optional");
check(preview?.mods.find((m) => m.name === "ENB Binaries")?.source === "browse", "external mod marked as outside Nexus");
check(preview?.canAutoDownload === true, "premium preview says downloads are automatic");
await settle(300);
await shot("c01-preview");

await hearth(() => window.__hearth.installCollection([])); // no optional mods
let s = await waitFor((s) => state(s, "ENB Binaries") === "waitingUser", "the ENB item to wait for the user");
check(true, "external ENB item waits for the user instead of guessing");
s = await waitFor((s) => state(s, "Better Armor") === "installed", "the first Nexus mod to install");
const interrupted = s.session;
const beforeRestart = await downloadedFiles();
await restart(interrupted, "Better Armor", "installed", () => {
  // Keep the archive but remove the extraction to exercise local recovery.
  fs.rmSync(path.join(currentCache(), "x"), { recursive: true });
});
s = await waitFor((s) => s.stage === "paused", "the paused session after the first restart");
check(s.session === interrupted && state(s, "Better Armor") === "installed", "same session and progress restored after force-stopping Hearth");
check(await page.getByText("Paused: 2 of 4 installed").isVisible(), "Collections displays the paused installed count");
check(await page.getByRole("button", { name: "Cancel", exact: true }).isVisible(), "paused install offers Cancel");
check(await page.getByText("Your collection install was interrupted. Resume it from Collections.", { exact: true }).count() === 1, "startup shows the interruption toast once");
await shot("c06-paused-premium");
const oldArmor = await hearth(() => window.__hearth.mods.find((m) => m.name === "Better Armor"));
const oldBundle = await hearth(() => window.__hearth.mods.find((m) => m.name === "Bundled Tweaks"));
await hearth((m) => window.__hearth.removeMod(m), oldArmor);
await hearth((m) => window.__hearth.removeMod(m), oldBundle);
await page.getByRole("button", { name: "Resume", exact: true }).click();
s = await waitFor((s) => state(s, "ENB Binaries") === "waitingUser" && state(s, "Better Armor") === "installed" && state(s, "Bundled Tweaks") === "installed", "the removed mods to reinstall");
const afterRestart = await downloadedFiles();
const armorArchive = "Better Armor-1234-1-0-1700000000.zip";
check(beforeRestart[armorArchive] > 0 && afterRestart[armorArchive] === beforeRestart[armorArchive], "resume reinstalls deleted Nexus mod without another download");
check(afterRestart["collection.zip"] === beforeRestart["collection.zip"], "resume restores the missing bundle from the cached collection archive");
await invoke("collection_skip", { session: s.session, key: s.items.find((i) => i.name === "ENB Binaries").key });
s = await waitFor((s) => ["done", "failed"].includes(s.stage), "the collection to finish");
await settle(800);
await shot("c02-done-premium");
console.log("  items:", s.items.map((i) => `${i.name}=${i.state}`).join(", "));
check(s.stage === "done", "collection finished");
check(["Better Armor", "Lighting Overhaul", "Bundled Tweaks"].every((n) => state(s, n) === "installed"), "Nexus and bundled mods installed");
check(!s.items.some((i) => i.name === "Optional Snow"), "unselected optional mod not installed");
check(read(path.join(data, "BetterArmor.esp")) !== null && read(path.join(data, "Tweaks.esp")) !== null, "plugins deployed (incl. bundled mod)");
check(read(path.join(data, "textures", "light", "glow.dds")) === "dark glow", "author's FOMOD choice 'Dark' applied without the wizard");
check(read(path.join(data, "meshes", "fx", "smoke.nif")) === "smoke", "author's FOMOD extra 'Candle smoke' applied");
const mods = await hearth(() => window.__hearth.mods.map((m) => ({ name: m.name, priority: m.priority, enabled: m.enabled })));
const prio = (n) => mods.find((m) => m.name === n)?.priority ?? -1;
check(prio("Better Armor") > prio("Lighting Overhaul"), "mod order follows the collection's rule (Better Armor after Lighting)");
const ptxt = read(pluginsTxt) ?? "";
check(/^\*BetterArmor\.esp$/im.test(ptxt), "author-enabled plugin is active");
check(/^Lighting\.esp$/im.test(ptxt), "author-disabled plugin is inactive");
// The LOOT sort after the install must not download the masterlist: tests stay offline.
const logs = path.join(fixture, "hearth-data", "logs");
const refusedMasterlist = () => fs.readdirSync(logs)
  .some((f) => /refused a network request request="LOOT masterlist"/.test(read(path.join(logs, f)) ?? ""));
await waitUntil(refusedMasterlist, "the masterlist refusal in the log").catch(() => {});
check(refusedMasterlist() && !fs.existsSync(path.join(fixture, "hearth-data", "loot", "skyrimse", "masterlist.yaml")),
  "LOOT sort after the collection refuses the masterlist download");

// ---------- Free account: guided clicks, caught as nxm links ----------
await fetch(`${MOCK}/__set?premium=0`);
st = await invoke("nexus_set_api_key", { key: "test-key" });
await hearth((s) => (window.__hearth.state = s), st);
check(st.nexus?.isPremium === false, "reconnected as a free account");
const armor = await hearth(() => window.__hearth.mods.find((m) => m.name === "Better Armor"));
await hearth((m) => window.__hearth.removeMod(m), armor);
await settle(1200);
await hearth(() => { window.__hearth.collections = []; window.__hearth.view = "collections"; });
await hearth((l) => window.__hearth.previewCollection(l), LINK);
const p2 = await hearth(() => window.__hearth.collectionPreview);
check(p2?.canAutoDownload === false, "free preview warns that clicks are needed");
check(p2?.mods.find((m) => m.name === "Lighting Overhaul")?.alreadyInstalled === true, "preview recognizes mods already installed");
await shot("c03-preview-free");
const snowKey = p2.mods.find((m) => m.name === "Optional Snow").key;
const armorDownloads = async () => (await invoke("list_downloads", {})).filter((d) => d.nexus?.modId === 1234).length;
const armorBefore = await armorDownloads();
await hearth((k) => window.__hearth.installCollection([k]), snowKey);
s = await waitFor((s) => state(s, "ENB Binaries") === "waitingUser", "the ENB item to wait for the user");
check(state(s, "Optional Snow") === "pending", "optional mod waits for its own (last) phase");
check(state(s, "Lighting Overhaul") === "installed", "already-installed mod is not downloaded again");
await invoke("collection_skip", { session: s.session, key: s.items.find((i) => i.name === "ENB Binaries").key });
s = await waitFor((s) => state(s, "Better Armor") === "installed", "Better Armor to reinstall from its earlier download");
check((await armorDownloads()) === armorBefore, "an archive downloaded earlier is reused (no new download, no click)");
await shot("c04-waiting-free");

s = await waitFor((s) => state(s, "Optional Snow") === "waitingUser", "the optional phase to ask for its click");
const freeSession = s.session;
const optionalPhase = s.phase;
const beforeFreeRestart = await downloadedFiles();
await restart(freeSession, "Optional Snow", "waitingUser", () => {
  fs.rmSync(path.join(currentCache(), "x"), { recursive: true });
  fs.rmSync(path.join(currentCache(), "collection.archive"));
});
s = await waitFor((s) => s.stage === "paused", "the paused free-account session");
check(s.session === freeSession && s.phase === optionalPhase, "free-account session restores its selected optional phase");
check(await page.getByRole("heading", { name: "Install history" }).isVisible(), "earlier completed session appears in history");
await shot("c07-paused-free");
await page.getByRole("button", { name: "Resume", exact: true }).click();
await page.waitForFunction(() => window.__hearth.browserGuide?.modName === "Optional Snow");
check(true, "resuming a free account reopens the guided browser banner");
const browserFixture = `${MOCK}/__browser-fixture`;
let nexusPage;
for (let attempt = 0; attempt < 100 && !nexusPage; attempt++) {
  nexusPage = browser.contexts().flatMap((context) => context.pages()).find((p) => p !== page);
  if (!nexusPage) await settle(100);
}
if (!nexusPage) throw new Error("The embedded Nexus page is missing");
await hearth((url) => window.__TAURI_INTERNALS__.invoke("browser_navigate", { url }), browserFixture);
await nexusPage.waitForURL(browserFixture);
// Hearth handles the link and cancels the navigation. Wait for the install below.
await nexusPage.getByRole("link", { name: "Slow download" }).click({ noWaitAfter: true });
s = await waitFor((s) => ["done", "failed"].includes(s.stage), "the free-account install to finish");
check(true, "a site click (nxm link) for a waiting file is claimed by the collection");
check(state(s, "Optional Snow") === "installed" && s.stage === "done", "selected optional mod installed; collection done");
check(read(path.join(data, "textures", "snow", "snow.dds")) === "snow", "optional mod deployed");
const afterFreeRestart = await downloadedFiles();
check(afterFreeRestart["Lighting FOMOD.zip"] === beforeFreeRestart["Lighting FOMOD.zip"], "resume leaves previously installed files in place");
check(afterFreeRestart["collection.zip"] === beforeFreeRestart["collection.zip"] + 1, "resume fetches the original revision when the collection cache is gone");
await hearth(() => (window.__hearth.view = "collections"));
await settle(600);
await shot("c05-done-free");

await hearth((l) => window.__hearth.previewCollection(l), LINK);
await hearth(() => window.__hearth.installCollection([]));
s = await waitFor((s) => state(s, "ENB Binaries") === "waitingUser", "a new session to pause and cancel");
const toCancel = s.session;
await restart(toCancel, "ENB Binaries", "waitingUser");
await page.getByRole("button", { name: "Cancel", exact: true }).click();
await waitFor((s) => s.session === toCancel && s.stage === "cancelled", "the cancelled history entry");
await waitUntil(() => JSON.parse(fs.readFileSync(checkpoint, "utf8"))[toCancel]?.stage === "cancelled", "cancellation to persist");
check(await page.getByRole("button", { name: "Resume", exact: true }).count() === 0, "Cancel removes the paused install from the active list");
check(await hearth(() => window.__hearth.mods.some((m) => m.name === "Better Armor")), "cancelling a paused session keeps installed mods");

// ---------- Collection updates require an explicit override ----------
await fetch(`${MOCK}/__set?premium=1`);
st = await invoke("nexus_set_api_key", { key: "test-key" });
await hearth((s) => (window.__hearth.state = s), st);
await sendNxm("nxm://skyrimspecialedition/mods/4444/files/41");
await page.waitForFunction(() => window.__hearth.mods.some((m) => m.nexus?.fileId === 41)
  && !window.__hearth.deployDirty && !window.__hearth.deploying);
await fetch(`${MOCK}/__set?updates=1&collectionUpdate=1`);
await hearth(() => (window.__hearth.view = "mods"));
await page.getByRole("button", { name: "Check for updates" }).click();
await page.waitForFunction(() => !window.__hearth.checkingModUpdates);
const updatesTab = page.getByRole("button", { name: "Updates (1)" });
await updatesTab.click();
const newerArmor = page.getByRole("button", { name: "Newer version for Better Armor" });
check(await newerArmor.isVisible() && await page.getByText("In collections", { exact: true }).isVisible(),
  "Updates groups the collection mod under In collections");
check(await newerArmor.getAttribute("title") === "Installed by Test Collection; it was tested with 1.0",
  "the collection update tooltip names the collection and tested version");
check(await page.getByTitle("1 mod update", { exact: true }).isVisible(), "the Mods badge counts only the normal update");
await hearth(() => (window.__hearth.view = "games"));
await page.getByText("1 update", { exact: true }).waitFor();
check(await page.getByText("2 updates", { exact: true }).count() === 0, "the Games tile counts only the normal update");
await hearth(() => (window.__hearth.view = "mods"));
await page.getByRole("button", { name: "Update all", exact: true }).click();
await page.waitForFunction(() => window.__hearth.mods.some((m) => m.nexus?.fileId === 42)
  && !window.__hearth.modUpdateRunning);
check(read(path.join(data, "textures", "banners", "banner.dds")) === "new banner", "Update all replaces the normal mod");
check(await hearth(() => window.__hearth.mods.some((m) => m.nexus?.fileId === 11))
  && !(await downloadedFiles())["Better Armor 1.1.zip"], "Update all leaves the collection mod at its tested version");
await newerArmor.click();
const confirmation = page.getByRole("dialog", { name: "Update a collection mod" });
const warning = "Test Collection was tested with 1.0. Updating Better Armor to 1.1 may break the collection.";
check(await confirmation.getByText(warning, { exact: true }).isVisible()
  && await hearth(() => window.__hearth.modalOpen), "the collection confirmation names both versions and activates modal handling");
await confirmation.getByRole("button", { name: "Cancel", exact: true }).click();
check(!(await confirmation.isVisible()) && !(await downloadedFiles())["Better Armor 1.1.zip"],
  "Cancel closes the confirmation without downloading the update");
await newerArmor.click();
await confirmation.getByRole("button", { name: "Update anyway", exact: true }).click();
await page.waitForFunction(() => window.__hearth.mods.some((m) => m.nexus?.fileId === 12)
  && !window.__hearth.modUpdateRunning);
check(read(path.join(data, "textures", "armor", "iron.dds")) === "updated iron", "Update anyway replaces the collection mod");

// ---------- A bundled archive whose mod folder the player picks ----------
await hearth(() => (window.__hearth.view = "collections"));
await hearth((p) => window.__hearth.openCollectionFile(p), path.join(fixture, "root-collection.zip"));
await page.waitForFunction(() => window.__hearth.collectionPreview?.name === "Folder Pick");
await hearth(() => window.__hearth.installCollection([]));
s = await waitFor((s) => s.name === "Folder Pick" && s.items[0]?.needsRoot, "the bundled item to ask for its folder");
check(state(s, "Choice Pack") === "waitingUser" && !/Downloads/.test(s.items[0].error ?? ""),
  "a bundled archive with an unclear layout waits for a folder choice instead of pointing at Downloads");
const chooseFolder = page.getByRole("button", { name: "Choose folder", exact: true });
const picker = page.getByRole("dialog", { name: "Choose mod folder" });
await chooseFolder.click();
await picker.waitFor();
await shot("c08-collection-root");
await picker.getByRole("button", { name: "Cancel", exact: true }).click();
await picker.waitFor({ state: "hidden" });
s = await session();
check(s.items[0].needsRoot && state(s, "Choice Pack") === "waitingUser", "closing the folder choice keeps the item waiting");
await chooseFolder.click();
await picker.waitFor();
await picker.getByText("Option B", { exact: true }).click();
await picker.getByRole("button", { name: "Install", exact: true }).click();
s = await waitFor((s) => s.name === "Folder Pick" && ["done", "failed"].includes(s.stage), "the folder-pick collection to finish");
check(state(s, "Choice Pack") === "installed" && s.stage === "done", "the picked folder installs the collection item and the collection finishes");
check(read(path.join(data, "textures", "choice", "choice.dds")) === "option b", "the picked folder's files are deployed");
check(await hearth(() => window.__hearth.rootPick === null), "the folder choice closes after installing");

await invoke("nexus_logout", {}); // removes the test key from the credential store
console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
await browser.close();
process.exit(failures ? 1 : 0);

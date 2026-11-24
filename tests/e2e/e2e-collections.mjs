// Collection install e2e against the mock Nexus server.
// Usage: node e2e-collections.mjs <fixture dir> <screenshot dir> <hearth-app.exe>
import { chromium } from "playwright-core";
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots, appExe] = process.argv.slice(2);
const data = path.join(fixture, "game", "Skyrim Special Edition", "Data");
const game = path.dirname(data);
const pluginsTxt = path.join(fixture, "localappdata", "Skyrim Special Edition", "plugins.txt");
const MOCK = "http://127.0.0.1:9444";
const LINK = "https://www.nexusmods.com/games/skyrimspecialedition/collections/testcol";
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};
const read = (p) => (fs.existsSync(p) ? fs.readFileSync(p, "utf8") : null);

const browser = await chromium.connectOverCDP("http://127.0.0.1:9333");
const page = browser.contexts()[0].pages().find((p) => p.url().includes("localhost:5199"));
page.on("console", (m) => m.type() === "error" && console.log("  [ui error]", m.text()));
const shot = (name) => page.screenshot({ path: path.join(shots, `${name}.png`) });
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
  const env = {
    ...process.env,
    HEARTH_DATA_DIR: path.join(fixture, "hearth-data"),
    LOCALAPPDATA: path.join(fixture, "localappdata"),
    HEARTH_NEXUS_API_BASE: `${MOCK}/v1`,
    HEARTH_KEYRING_SERVICE: "Hearth E2E Test",
  };
  await new Promise((resolve) => spawn(appExe, [link], { stdio: "ignore", env }).on("exit", resolve));
}

await page.waitForFunction(() => window.__hearth?.ready === true, null, { timeout: 30000 });
await hearth((p) => window.__hearth.manageGame("skyrimse", p), game);
await settle();

// ---------- Connecting: the guided "copy on Nexus, Paste & connect" flow ----------
await fetch(`${MOCK}/__set?premium=1`);
const ps = (cmd) => execFileSync("powershell", ["-NoProfile", "-Command", cmd], { encoding: "utf8" });
// Keep the user's clipboard: save it to a file, restore it from that file.
const clipFile = path.join(fixture, "clipboard-backup.txt");
ps(`Get-Clipboard -Raw | Set-Content -NoNewline -Encoding utf8 -LiteralPath '${clipFile}'`);
try {
  await hearth(() => window.__hearth.connectNexus());
  await settle(400);
  check(await hearth(() => window.__hearth.view === "browse" && window.__hearth.nexusGuide), "Connect opens the key page with instructions");
  await shot("c00-connect-guide");
  ps("Set-Clipboard -Value 'just some copied text'");
  await hearth(() => window.__hearth.pasteNexusKey());
  check(!(await hearth(() => window.__hearth.state.nexus)), "random clipboard text is rejected, not sent to Nexus");
  ps("Set-Clipboard -Value 'e2eTestKey0123456789abcdefABCDEF==--e2eIv==--e2eTag=='");
  await hearth(() => window.__hearth.pasteNexusKey());
  await settle(300);
} finally {
  // Put the user's clipboard back (empty stays empty).
  ps(`$t = Get-Content -Raw -Encoding utf8 -LiteralPath '${clipFile}'; if ($t) { Set-Clipboard -Value $t } else { Set-Clipboard -Value ' ' }`);
}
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
await sendNxm("nxm://skyrimspecialedition/mods/3333/files/33?key=def&expires=9999999999&user_id=1");
s = await waitFor((s) => ["done", "failed"].includes(s.stage), "the free-account install to finish");
check(true, "a site click (nxm link) for a waiting file is claimed by the collection");
check(state(s, "Optional Snow") === "installed" && s.stage === "done", "selected optional mod installed; collection done");
check(read(path.join(data, "textures", "snow", "snow.dds")) === "snow", "optional mod deployed");
await hearth(() => (window.__hearth.view = "collections"));
await settle(600);
await shot("c05-done-free");

await invoke("nexus_logout", {}); // removes the test key from the credential store
console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
await browser.close();
process.exit(failures ? 1 : 0);

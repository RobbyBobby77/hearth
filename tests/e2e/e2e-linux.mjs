// Drives the same dev UI state as e2e.mjs, through WebKitGTK WebDriver.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createServer } from "node:http";
import { createServer as tcpServer } from "node:net";
import { mkdtemp, mkdir, readFile, readdir } from "node:fs/promises";
import { cleanupLinuxFixture } from "./cleanup-linux.mjs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as pause } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const binary = resolve(process.argv[2] ?? join(repo, "target/debug/hearth-app"));
const fixture = await mkdtemp(join(tmpdir(), "hearth-linux-e2e-"));
const children = [];
let checks = 0;
let session;
const check = (condition, label) => {
  assert.ok(condition, label);
  console.log(`PASS  ${++checks}. ${label}`);
};
const unusedPort = async () => {
  const server = tcpServer();
  await new Promise((done, fail) => server.once("error", fail).listen(0, "127.0.0.1", done));
  const { port } = server.address();
  await new Promise((done, fail) => server.close(error => error ? fail(error) : done()));
  return port;
};
const driverPort = await unusedPort();
const nativePort = await unusedPort();
let childPageVisited = false;
const browserFixture = createServer((req, res) => {
  if (req.url === "/nexus") childPageVisited = true;
  res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" });
  res.end('<title>Fake Nexus</title><script>setTimeout(() => location.href = "nxm://test", 300)</script>');
});
await new Promise((done, fail) => browserFixture.once("error", fail).listen(0, "127.0.0.1", done));
const fixtureUrl = `http://127.0.0.1:${browserFixture.address().port}`;

async function webdriver(method, path, body) {
  const res = await fetch(`http://127.0.0.1:${driverPort}${path}`, {
    method, headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
    signal: AbortSignal.timeout(30_000),
  });
  const { value } = await res.json();
  if (!res.ok) throw new Error(value?.message ?? JSON.stringify(value));
  return value;
}

async function waitFor(label, predicate) {
  for (let i = 0; i < 100; i++) {
    try {
      if (await predicate()) return;
    } catch (error) {
      if (![ "ENOENT", undefined ].includes(error.code)) throw error;
      if (error.code === undefined && !(error instanceof TypeError)) throw error;
    }
    await pause(200);
  }
  throw new Error(`Timed out waiting for ${label}`);
}

function start(command, args, env, cwd = repo) {
  const child = spawn(command, args, { cwd, env, detached: true, stdio: "inherit" });
  children.push(child);
  child.on("error", error => console.error(error.message));
  return child;
}

try {
  execFileSync("python3", [join(repo, "tests/e2e/linux_fixture.py"), fixture], { stdio: "inherit", env: { ...process.env, PYTHONDONTWRITEBYTECODE: "1" } });
  const runtime = join(fixture, "runtime");
  await mkdir(runtime, { mode: 0o700 });
  const env = {
    ...process.env,
    PATH: `${join(fixture, "bin")}:${process.env.PATH}`,
    XDG_RUNTIME_DIR: runtime,
    XDG_DATA_HOME: join(fixture, "xdg-data"),
    XDG_CONFIG_HOME: join(fixture, "xdg-config"),
    XDG_CACHE_HOME: join(fixture, "xdg-cache"),
    HEARTH_DATA_DIR: join(fixture, "hearth"),
    HEARTH_E2E_FIXTURE: fixture,
    HEARTH_NEXUS_API_BASE: fixtureUrl,
    WEBKIT_DISABLE_DMABUF_RENDERER: "1",
  };
  delete env.HEARTH_SKIP_INSTALL_DISCOVERY;
  delete env.HEARTH_E2E_VITE_PORT;
  delete env.APPIMAGE;
  const vite = start(process.execPath, ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1"], env, join(repo, "app"));
  // The default development Tauri config points to localhost:5199.
  await waitFor("Vite", async () => {
    assert.equal(vite.exitCode, null, "the test Vite server must own its port");
    return (await fetch("http://127.0.0.1:5199/")).ok;
  });
  start("dbus-run-session", ["--", "tauri-driver", "--port", String(driverPort), "--native-port", String(nativePort)], env);
  await waitFor("tauri-driver", async () => !!await webdriver("GET", "/status"));
  ({ sessionId: session } = await webdriver("POST", "/session", {
    capabilities: { alwaysMatch: { "tauri:options": { application: binary } } },
  }));
  const evaluate = async (fn, ...args) => {
    const result = await webdriver("POST", `/session/${session}/execute/async`, {
      script: `
        const done = arguments[arguments.length - 1];
        Promise.resolve().then(() => (${fn})(...Array.from(arguments).slice(0, -1)))
          .then(value => done({ value: value ?? null }), error => done({ error: String(error) }));
      `,
      args,
    });
    if (result?.error) throw new Error(result.error);
    return result?.value;
  };
  await waitFor("Steam discovery", () => evaluate(() => window.__hearth?.state?.games
    .find(game => game.id === "skyrimse")?.detected.length === 1));
  const games = await evaluate(() => window.__hearth.state.games.map(game => game.id).sort());
  assert.deepEqual(games, [
    "baldursgate3", "cyberpunk2077", "eldenring", "fallout4", "hogwartslegacy",
    "monsterhunterwilds", "skyrimse",
  ]);
  check(true, "Linux shows the seven supported Steam games");
  const game = join(fixture, "Steam/steamapps/common/Skyrim Special Edition");
  check(await evaluate(path => window.__hearth.manageGame("skyrimse", path), game), "manage Steam Skyrim with a Proton prefix");
  await evaluate(() => window.__hearth.playGame());
  await waitFor("Steam game link", async () => (await readFile(join(fixture, "opened-uri"), "utf8")).trim() === "steam://rungameid/489830");
  check(true, "Play asks Steam to launch the selected app ID");
  const install = name => evaluate(path => window.__hearth.installFiles([path]), join(fixture, name));
  const data = join(game, "data");
  const cloud = join(data, "Textures/Sky/Cloud.DDS");
  const hasContent = (path, expected) => readFile(path, "utf8").then(text => text === expected);

  await install("Low.zip");
  await waitFor("first deploy", () => hasContent(cloud, "low"));
  check(await hasContent(cloud, "low"), "mixed-case archive replaces the correct vanilla path");
  assert.ok(!(await readdir(game)).includes("Data"));
  const plugins = join(fixture, "Steam/steamapps/compatdata/489830/pfx/drive_c/users/steamuser/AppData/Local/Skyrim Special Edition/Plugins.txt");
  await waitFor("plugin activation", async () => /\*Low\.esp/i.test(await readFile(plugins, "utf8")));
  assert.deepEqual(await readdir(resolve(plugins, "..")), ["Plugins.txt"]);
  check(true, "plugin activation writes inside the Proton prefix");

  await install("High.zip");
  await waitFor("priority deploy", () => hasContent(cloud, "high"));
  await waitFor("conflict counts", () => evaluate(() => {
    const mods = window.__hearth.mods;
    return mods.find(mod => mod.name === "High")?.overwrites > 0
      && mods.find(mod => mod.name === "Low")?.overwrittenBy > 0;
  }));
  check(true, "higher-priority mod wins and the UI reports the conflict");
  const textureDirs = await readdir(join(data, "Textures"));
  check(textureDirs.filter(name => name.toLowerCase() === "fx").length === 1, "both mods share one physical directory");
  const toggle = enabled => evaluate(value => {
    const app = window.__hearth;
    return app.setEnabled(app.mods.find(mod => mod.name === "High"), value);
  }, enabled);
  await toggle(false);
  await waitFor("disable deploy", () => hasContent(cloud, "low"));
  check(true, "disabling the winner restores the lower-priority mod");
  await toggle(true);
  await waitFor("enable deploy", () => hasContent(cloud, "high"));
  check(true, "enabling the winner deploys its files again");
  await evaluate(async () => {
    const { api } = await import("/src/lib/api.ts");
    return api.purge();
  });
  check(await hasContent(cloud, "vanilla"), "purge restores the vanilla file to its original path");
  assert.deepEqual(await readdir(join(data, "Textures")), ["Sky"]);
  assert.deepEqual((await readdir(data)).sort(), ["Skyrim.esm", "Textures"]);
  check(true, "purge removes both mods and their shared directory");

  await waitFor("Elden Ring Steam discovery", () => evaluate(() => window.__hearth.state.games
    .find(game => game.id === "eldenring")?.detected[0]?.store === "steam"));
  const elden = join(fixture, "Steam/steamapps/common/ELDEN RING");
  check(await evaluate(path => window.__hearth.manageGame("eldenring", path), elden), "manage Steam Elden Ring with a case-mixed executable path");
  await waitFor("Play button to be available", () => evaluate(() => !window.__hearth.launchingGame));
  await evaluate(() => window.__hearth.playGame());
  await waitFor("Elden Ring Steam link", async () => (await readFile(join(fixture, "opened-uri"), "utf8")).trim() === "steam://rungameid/1245620");
  check(true, "Elden Ring launches through Steam with Mod Engine 2 installed");

  const registered = await evaluate(async () => {
    const { api } = await import("/src/lib/api.ts");
    return (await api.registerNxm()).nxmRegistered;
  });
  check(registered, "registers an NXM handler in the isolated XDG environment");

  await evaluate(url => {
    window.__hearth.browserTarget = url;
    window.__hearth.view = "browse";
  }, `${fixtureUrl}/nexus`);
  await waitFor("embedded WebKitGTK page", () => childPageVisited);
  await waitFor("embedded NXM interception", () => evaluate(() => window.__hearth.toasts
    .some(toast => toast.title === "Unsupported link")));
  check(true, "embedded WebKitGTK browser opens a page and intercepts NXM navigation");
} finally {
  if (session) await webdriver("DELETE", `/session/${session}`).catch(() => {});
  browserFixture.close();
  for (const child of children.reverse()) {
    if (!child.pid) continue;
    try { process.kill(-child.pid, "SIGTERM"); }
    catch (error) { if (error.code !== "ESRCH") throw error; }
  }
  await cleanupLinuxFixture(fixture);
}

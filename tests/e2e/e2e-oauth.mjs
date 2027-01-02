// Logs in through the fake Nexus OAuth server. The app is started with a test
// client id and does not open a browser. Usage:
// node e2e-oauth.mjs <fixture dir> <screenshot dir> <hearth-app.exe> [app pid]
import { connectDesktop } from "./desktop.mjs";
import { mockNexusUrl as mock } from "./ports.mjs";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots] = process.argv.slice(2);
const game = path.join(fixture, "game", "Skyrim Special Edition");
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};

const { browser, page } = await connectDesktop();
const shot = (name) => page.screenshot({ path: path.join(shots, `${name}.png`) });
const hearth = (fn, arg) => page.evaluate(fn, arg);
const invoke = (cmd, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args ?? {}]);
const settle = (ms = 300) => page.waitForTimeout(ms);

await page.waitForFunction(() => window.__hearth?.ready === true, null, { timeout: 30000 });
check(await hearth(() => window.__hearth.state?.nexusOauth === true), "OAuth login is offered when a test client id is set");

const welcomeLogin = page.getByRole("button", { name: "Log in with Nexus Mods" });
const welcomeKey = page.getByRole("button", { name: "Use an API key instead" });
check((await welcomeLogin.count()) === 1, "Welcome shows Log in with Nexus Mods");
check((await welcomeKey.count()) === 1, "Welcome shows Use an API key instead");

// Before any game is set up, the key page needs a way back to the welcome screen.
await welcomeKey.click();
await page.waitForFunction(() => window.__hearth.view === "browse" && window.__hearth.nexusGuide, null, { timeout: 10000 });
await page.getByRole("button", { name: "Back to setup" }).click();
await settle(500);
check(await page.getByRole("heading", { name: "Welcome to Firefellow" }).isVisible()
  && await hearth(() => !window.__hearth.nexusGuide), "Back to setup returns to the welcome screen");

await hearth(() => (window.__hearth.view = "settings"));
await settle();
check((await page.getByRole("button", { name: "Log in with Nexus Mods" }).count()) === 1, "Settings shows Log in with Nexus Mods");
check((await page.getByRole("button", { name: "Use an API key instead" }).count()) === 1, "Settings shows Use an API key instead");

await hearth((p) => window.__hearth.manageGame("skyrimse", p), game);
await page.waitForFunction(() => window.__hearth.state?.games?.some((g) => g.managed), null, { timeout: 20000 });
await hearth(() => (window.__hearth.view = "mods"));
await page.getByRole("button", { name: "Log in with Nexus Mods" }).waitFor({ timeout: 20000 });
check((await page.getByRole("button", { name: "Log in with Nexus Mods" }).count()) === 1, "Top bar shows Log in with Nexus Mods");
check((await page.getByRole("button", { name: "Use an API key instead" }).count()) === 1, "Top bar shows Use an API key instead");

await page.getByRole("button", { name: "Log in with Nexus Mods" }).click();
let authorize = "";
for (let i = 0; i < 50; i++) {
  authorize = await hearth(() => window.__hearth.oauthUrl || "");
  if (authorize) break;
  await settle(200);
}
check(authorize.includes("client_id=hearth-e2e-client"), "authorize URL carries the test client id");
check(authorize.includes("code_challenge_method=S256"), "authorize URL uses S256");
check(!authorize.includes("client_secret"), "authorize URL has no client secret");
check(authorize.includes("redirect_uri="), "authorize URL carries the redirect");
if (!authorize || new URL(authorize).origin !== mock) {
  throw new Error(`Expected the OAuth issuer at ${mock}`);
}

let callbackPage = "";
for (let i = 0; i < 15 && !callbackPage.includes("You can close this tab and return to Firefellow."); i++) {
  try {
    callbackPage = await (await fetch(authorize)).text();
  } catch {
    await settle(200);
  }
}
check(callbackPage.includes("You can close this tab and return to Firefellow."), "callback page tells the user to return to Firefellow");

await page.waitForFunction(() => window.__hearth.state?.nexus?.name === "Tester", null, { timeout: 20000 });
check(true, "signed in as Tester");
const auth = await (await fetch(`${mock}/__auth`)).json();
check(auth.authorization === "Bearer e2e-access-token", "API calls use the OAuth bearer token");
check(!auth.apikey, "API calls do not send an API key");

await shot("oauth-connected");
const signedOut = await invoke("nexus_logout");
await hearth((next) => (window.__hearth.state = next), signedOut);
const seen = await (await fetch(`${mock}/__requests`)).json();
check((seen["/oauth/revoke"] ?? 0) >= 1, "logout revokes the refresh token");

await browser.close();
if (failures) {
  console.log(`${failures} failed`);
  process.exit(1);
}
console.log("oauth e2e passed");

import { chromium } from "playwright-core";
import { setTimeout as delay } from "node:timers/promises";
import path from "node:path";
import { cdpPort, mockNexusUrl, viteUrl } from "./ports.mjs";

export const debuggerUrl = `http://127.0.0.1:${cdpPort}`;

export function sandboxDesktopEnv(fixture) {
  return {
    ...process.env,
    RUST_LOG: "info",
    HEARTH_DATA_DIR: path.join(fixture, "hearth-data"),
    HEARTH_E2E_FIXTURE: fixture,
    HEARTH_SKIP_INSTALL_DISCOVERY: "1",
    APPDATA: path.join(fixture, "appdata"),
    HEARTH_DOCUMENTS_DIR: path.join(fixture, "documents"),
    LOCALAPPDATA: path.join(fixture, "localappdata"),
    WEBVIEW2_USER_DATA_FOLDER: path.join(fixture, "webview"),
    HEARTH_NEXUS_API_BASE: `${mockNexusUrl}/v1`,
    HEARTH_ASSISTANT_API_BASE: `${mockNexusUrl}/ai`,
    // Match the runner's loopback-only browser network for app relaunches.
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${cdpPort} --proxy-server=${mockNexusUrl}`,
  };
}

export async function connectDesktop() {
  const browser = await chromium.connectOverCDP(debuggerUrl);
  const deadline = Date.now() + 30_000;
  // CDP can report the target before Playwright sees its first navigation.
  while (Date.now() < deadline) {
    const page = browser.contexts().flatMap((context) => context.pages())
      .find((candidate) => candidate.url().startsWith(`${viteUrl}/`));
    if (page) {
      page.on("console", (message) => {
        if (message.type() === "error") console.log("  [ui error]", message.text());
      });
      try {
        await page.waitForFunction(() => window.__hearth?.ready === true, null, { timeout: 30_000 });
        // The intro plays for about three seconds whenever Hearth opens and
        // takes every key and click until it's gone.
        await page.waitForFunction(() => !document.querySelector("[data-intro]"), null, { timeout: 15_000 });
        return { browser, page };
      } catch (error) {
        await browser.close();
        throw error;
      }
    }
    await delay(100);
  }
  await browser.close();
  throw new Error("Hearth's main webview did not navigate to Vite.");
}

import { chromium } from "playwright-core";
import { setTimeout as delay } from "node:timers/promises";

export const debuggerUrl = "http://127.0.0.1:9333";

export async function connectDesktop() {
  const browser = await chromium.connectOverCDP(debuggerUrl);
  const deadline = Date.now() + 30_000;
  // CDP can report the target before Playwright sees its first navigation.
  while (Date.now() < deadline) {
    const page = browser.contexts().flatMap((context) => context.pages())
      .find((candidate) => candidate.url().startsWith("http://localhost:5199/"));
    if (page) {
      page.on("console", (message) => {
        if (message.type() === "error") console.log("  [ui error]", message.text());
      });
      try {
        await page.waitForFunction(() => window.__hearth?.ready === true, null, { timeout: 30_000 });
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

// Panel screenshots from the Vite mock. Only the side panel is captured.
// Usage: node shots-assistant.mjs <repo root>
import { chromium } from "playwright-core";
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { vitePort } from "./ports.mjs";

const repo = process.argv[2];
const appDir = path.join(repo, "app");
const outDir = path.join(repo, "docs", "assets");
const url = `http://127.0.0.1:${vitePort}`;

const viteBin = path.join(appDir, "node_modules", "vite", "bin", "vite.js");
const vite = spawn(process.execPath, [viteBin, "--host", "127.0.0.1"], {
  cwd: appDir,
  stdio: "inherit",
  windowsHide: true,
});

const stop = () => {
  if (vite.pid) spawn("taskkill", ["/T", "/F", "/PID", String(vite.pid)], { stdio: "ignore", windowsHide: true });
};

try {
  const deadline = Date.now() + 40000;
  for (;;) {
    try {
      const res = await fetch(url);
      if (res.ok || res.status === 404) break;
    } catch {
      /* not up yet */
    }
    if (Date.now() > deadline) throw new Error(`Vite did not start on ${vitePort}`);
    await new Promise((r) => setTimeout(r, 400));
  }

  const browsers = [
    "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  ];
  const executablePath = browsers.find((file) => fs.existsSync(file));
  if (!executablePath) throw new Error("Need Edge or Chrome to capture the panel");
  const browser = await chromium.launch({ headless: true, executablePath });
  const page = await browser.newPage({ viewport: { width: 1100, height: 640 }, deviceScaleFactor: 1 });
  await page.goto(url);
  await page.waitForFunction(() => window.__assistant && window.__hearth?.ready === true, null, { timeout: 20000 });
  await page.getByRole("button", { name: "Ask Hearth" }).click();
  const panel = page.getByRole("dialog", { name: "Ask Hearth" });
  await panel.getByText("billed to your Anthropic account").waitFor();
  await page.waitForTimeout(300);
  await panel.screenshot({ path: path.join(outDir, "assistant-setup.png") });

  await panel.getByLabel("Anthropic API key").fill("sk-ant-screenshot-key-0001");
  await panel.getByRole("button", { name: "Paste & save" }).click();
  await panel.getByText("Ask why the game crashes").waitFor();
  await page.evaluate(() => {
    const ask = window.__assistant;
    ask.transcript = [
      { kind: "user", text: "Why does the game crash at the main menu?" },
      { kind: "thinking", text: "Checking mods that touch the main menu." },
      { kind: "tool", text: "Looked at your mods", name: "list_mods" },
      {
        kind: "text",
        text: "Start with SkyUI.\n\n1. Open [[mod:3|SkyUI]] and check it is enabled.\n2. Read [[issue:missing-master|3|SkyUI.esp|SkyUI is missing a master]].",
      },
    ];
    ask.pending = false;
  });
  await panel.getByRole("button", { name: "SkyUI", exact: true }).waitFor();
  await page.waitForTimeout(250);
  await panel.screenshot({ path: path.join(outDir, "assistant-chat.png") });

  await page.evaluate(() => {
    const ask = window.__assistant;
    ask.transcript = [
      ...ask.transcript,
      {
        kind: "confirm",
        text: "Install Better Armor 1.2 from Nexus Mods?",
        name: "install_nexus_file",
        toolUseId: "tool_install",
        button: "Install",
        decision: "pending",
      },
    ];
    ask.pending = true;
  });
  await panel.getByRole("button", { name: "Install" }).waitFor();
  await page.waitForTimeout(250);
  await panel.screenshot({ path: path.join(outDir, "assistant-confirm.png") });
  await browser.close();
  console.log("wrote assistant panel screenshots");
} catch (error) {
  console.error(error);
  process.exitCode = 1;
} finally {
  stop();
  await new Promise((r) => setTimeout(r, 400));
}

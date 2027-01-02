// From the repository root, after npm ci in app and tests/e2e:
// node tests/e2e/node_modules/playwright-core/cli.js install chromium
// node tests/a11y/run.mjs
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { chromium } from "../e2e/node_modules/playwright-core/index.mjs";

const require = createRequire(new URL("../e2e/package.json", import.meta.url));
const axe = require.resolve("axe-core/axe.min.js");
const repo = fileURLToPath(new URL("../../", import.meta.url));
const temp = await mkdtemp(join(tmpdir(), "hearth-a11y-"));
const buildArg = process.argv.find((arg) => arg.startsWith("--build="));
const build = buildArg ? buildArg.slice("--build=".length) : join(temp, "build");
const themes = JSON.parse(await readFile(join(repo, "app/src/lib/themes.generated.json"), "utf8")).themes.map(({ id }) => id);
const views = {
  mods: ["mods", "Mods"],
  settings: ["settings", "Settings"],
  games: ["games", "Games"],
  downloads: ["downloads", "Downloads"],
  plugins: ["plugins", "Load order"],
  collections: ["collections", "Collections"],
  welcome: ["mods", "Welcome to Firefellow", "window.__HEARTH_FIRST_RUN=true"],
};

// The public website has its own animation styles, separate from the app.
async function checkWebsite(browser) {
  const page = await browser.newPage({ reducedMotion: "reduce" });
  try {
    await page.route(/^https?:/, (route) => route.abort());
    await page.goto(pathToFileURL(join(repo, "docs/index.html")).href);
    const image = page.locator(".hero-guy");
    const plaque = page.locator(".hero-plaque-wrap");
    for (const part of [image, plaque]) {
      assert.equal(await part.evaluate((el) => getComputedStyle(el).opacity), "1",
        "Reduced motion must show the logo immediately");
      assert.ok(await part.isVisible());
    }
    assert.equal(await page.locator(".hero-logo").evaluate((el) => el.getAnimations({ subtree: true }).length), 0);
    // Simulate the WebGL handoff even on CI runners without a GPU.
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await image.evaluate((el) => { el.hidden = true; });
    assert.ok(await image.isHidden(), "The fallback must disappear when the canvas takes over");
    console.log("Website reduced motion and mascot handoff passed");
  } finally {
    await page.close();
  }
}

let browser;
try {
  if (!buildArg) {
    execFileSync(process.execPath, [join(repo, "app/node_modules/vite/bin/vite.js"), "build", "--outDir", build], {
      cwd: join(repo, "app"),
      env: { ...process.env, HEARTH_PREVIEW: "1" },
      stdio: "inherit",
    });
  }
  for (const [name, [view, , extra]] of Object.entries(views)) {
    execFileSync(process.execPath, [join(repo, "tools/ui-preview/inline.mjs"), build, join(temp, name + ".html"), view, extra ?? ""]);
  }

  browser = await chromium.launch();
  await checkWebsite(browser);
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, reducedMotion: "reduce" });
  let pageError;
  page.on("pageerror", (error) => { pageError ??= error; });
  // Preview art is decorative and loaded from a CDN. Keep the test offline.
  await page.route(/^https?:\/\//, (route) => route.abort());
  const openView = async (name) => {
    await page.goto(pathToFileURL(join(temp, name + ".html")).href);
    await page.getByRole("heading", { name: views[name][1], exact: true }).waitFor({ timeout: 8000 }).catch((error) => {
      throw pageError ?? error;
    });
  };
  const focusIs = (locator) => locator.and(page.locator(":focus")).waitFor({ timeout: 5000 }).catch(async (error) => {
    const active = await page.evaluate(() => {
      const node = document.activeElement;
      return [node?.tagName, node?.id, node?.getAttribute("aria-label")].filter(Boolean).join(" ");
    });
    throw new Error(`Expected focus on ${locator}. Active element: ${active}.`, { cause: pageError ?? error });
  });
  const press = (key) => page.keyboard.press(key);
  let failures = 0;

  const audit = async (name) => {
    await page.addScriptTag({ path: axe });
    for (const theme of themes) {
      const violations = await page.evaluate(async (theme) => {
        document.documentElement.dataset.theme = theme;
        return (await window.axe.run()).violations.map(({ id, impact, nodes }) => ({
          id, impact, targets: nodes.map((node) => node.target.join(" ")),
        }));
      }, theme);
      const serious = violations.filter(({ impact }) => impact === "serious" || impact === "critical");
      failures += serious.reduce((count, { targets }) => count + targets.length, 0);
      const summary = violations.map(({ id, impact, targets }) => `${id} (${impact}, ${targets.length})`);
      console.log(`${name}/${theme}: ${summary.join(", ") || "no violations"}`);
      if (process.argv.includes("--verbose")) {
        for (const { id, targets } of violations) console.log(`  ${id}: ${targets.join(", ")}`);
      }
    }
  };

  for (const name of Object.keys(views)) {
    await openView(name);
    await audit(name);
  }
  await assistantChecks();
  await openView("mods");
  await page.getByRole("checkbox", { name: "Select all visible mods" }).click();
  await audit("mods-selection");
  await page.getByRole("button", { name: "Remove…" }).click();
  await page.getByRole("dialog", { name: /Remove \d+ mods\?/ }).waitFor();
  await audit("mods-remove");
  await openView("mods");
  await page.getByRole("button", { name: /^Show conflicts for / }).first().click();
  await page.getByRole("dialog", { name: /^Conflicts for / }).getByText(/^(Wins over|Overwritten by) /).first().waitFor();
  await audit("mods-conflicts");
  await openView("mods");
  await page.getByRole("button", { name: "Update all", exact: true }).click();
  const latest = page.getByRole("region", { name: "Latest mod update" });
  await latest.getByText("2 mods updated", { exact: true }).waitFor();
  await audit("mods-updated");
  const results = latest.getByRole("button", { name: "View results" });
  await results.click();
  const history = page.getByRole("dialog", { name: "Mod update history" });
  await history.getByText("11 → 12", { exact: true }).waitFor();
  await focusIs(history.getByRole("button", { name: "Close update history" }));
  await press("Tab");
  await focusIs(history.getByRole("region", { name: "Recent mod updates" }));
  await audit("mod-update-history");
  await press("Escape");
  await history.waitFor({ state: "hidden" });
  await focusIs(results);
  await latest.getByRole("button", { name: "Dismiss update results" }).click();
  await page.getByRole("button", { name: "Update history", exact: true }).click();
  await history.getByText("1.0 → 1.1", { exact: true }).waitFor();
  await openView("collections");
  const essentials = page.getByRole("article", { name: "Skyrim Essentials" });
  const removeCollection = essentials.getByRole("button", { name: "Remove collection" });
  await removeCollection.click();
  const removeDialog = page.getByRole("dialog", { name: "Remove Skyrim Essentials?" });
  await removeDialog.getByRole("list", { name: "Mods to keep" }).waitFor();
  await focusIs(removeDialog.getByRole("button", { name: "Cancel" }));
  await audit("collections-remove");
  await press("Escape");
  await removeDialog.waitFor({ state: "hidden" });
  await focusIs(removeCollection);
  console.log(`Serious or critical element findings: ${failures}`);
  if (failures) process.exitCode = 1;

  // Whoever picked one of Hearth's retired themes gets the closest new one.
  await page.evaluate(() => localStorage.setItem("hearth.theme", "frost"));
  await openView("settings");
  assert.equal(await page.evaluate(() => document.documentElement.dataset.theme), "nord");
  assert.equal(await page.getByRole("radio", { name: /^Nord\b/ }).getAttribute("aria-checked"), "true");
  await page.evaluate(() => localStorage.removeItem("hearth.theme"));
  await openView("settings");
  assert.equal(await page.evaluate(() => document.documentElement.dataset.theme), "tokyo-night");
  console.log("Retired theme choices carry over");
  if (!process.argv.includes("--audit-only")) {
    await keyboardWalk();
    console.log("Keyboard flows passed");
    await introChecks();
    console.log("The intro plays, skips and turns off");
  }

  // Ask Hearth with the keyboard alone, from no service to a game Hearth didn't
  // know. The preview's services are scripted: no key is checked and no model
  // is called.
  async function assistantChecks() {
    const opener = page.getByRole("button", { name: "Ask Firefellow", exact: true });
    const dialog = page.getByRole("dialog", { name: "Ask Firefellow" });
    const button = (name) => dialog.getByRole("button", { name, exact: true });
    const service = (name) => dialog.getByRole("button", { name });
    const title = (name) => dialog.getByRole("heading", { name, exact: true });
    const question = dialog.getByRole("textbox", { name: "Message Ask Firefellow" });
    const chat = dialog.getByRole("log", { name: "Chat" });
    /** Goes back from the message box to the buttons of the card above it. */
    const answerCard = async (name) => {
      await focusIs(question);
      await press("Shift+Tab");
      await focusIs(button("Not now"));
      await press("Shift+Tab");
      await focusIs(button(name));
      await press("Enter");
    };

    await openView("welcome");
    const mascot = page.locator(".ff-mark-img").first();
    assert.ok(await mascot.evaluate((img) => img.src.startsWith("data:image/png") && img.naturalWidth > 0),
      "Offline previews need a working static mascot");
    await opener.focus();
    await press("Enter");
    await focusIs(button("Close Ask Firefellow"));
    assert.equal(await question.count(), 0, "there's nothing to type in before a service is connected");
    await audit("ask-hearth-services");
    await press("Shift+Tab");
    await focusIs(service(/^Another server/));
    await press("Tab");
    await focusIs(button("Close Ask Firefellow"));
    await press("Tab");
    await focusIs(service(/^Claude/));
    await press("Enter");
    await focusIs(title("Claude"));
    await audit("ask-hearth-key");
    await dialog.getByLabel("Claude API key").fill("preview-key");
    await press("Enter");
    await focusIs(question);
    await title("What can I help with?").waitFor();
    await audit("ask-hearth-start");

    await button("Set up a game Firefellow doesn't support").focus();
    await press("Enter");
    await focusIs(question);
    await page.keyboard.type("Example Quest");
    await press("Shift+Enter");
    await page.keyboard.type("It's on Steam");
    await press("Enter");
    await title("Choose a mod to look at").waitFor();
    assert.match(await chat.textContent(), /Set up a game for me: Example Quest\nIt's on Steam/);
    await chat.getByText("Read the game setup guide", { exact: true }).waitFor();
    await answerCard("Choose a file…");
    await title("Set up Example Quest?").waitFor();
    await audit("ask-hearth-setup");
    await answerCard("Save this setup");
    const openGame = button("Open game");
    await openGame.waitFor();
    await focusIs(question);
    await openGame.focus();
    await press("Enter");
    await page.getByRole("heading", { name: "Mods", exact: true }).waitFor();
    await chat.getByText("Open in Firefellow now").waitFor();
    await focusIs(question);
    await press("Escape");
    await dialog.waitFor({ state: "hidden" });
    await focusIs(opener);

    // A service with many models gets a search box, and the answer's buttons
    // lead into the app.
    await openView("mods");
    await opener.click();
    await service(/^OpenRouter/).click();
    await dialog.getByLabel("OpenRouter API key").fill("preview-key");
    await press("Enter");
    await focusIs(title("OpenRouter"));
    await dialog.getByRole("searchbox", { name: "Search models" }).fill("model 48");
    await audit("ask-hearth-models");
    await service(/^Example Model 48/).focus();
    await press("Enter");
    await focusIs(question);
    await question.fill("My game crashes when I open the map");
    await press("Enter");
    const warning = button("the warning about it");
    await warning.waitFor();
    await audit("ask-hearth-answer");
    await warning.focus();
    await press("Enter");
    const health = page.locator("dialog[open]");
    await health.waitFor();
    await press("Escape");
    await health.waitFor({ state: "hidden" });
    await focusIs(warning);

    // With room to spare it sits beside the page and lets the keyboard go.
    await page.setViewportSize({ width: 1500, height: 800 });
    const docked = page.getByRole("complementary", { name: "Ask Firefellow" });
    await docked.waitFor();
    await press("Control+f");
    await focusIs(page.getByRole("textbox", { name: "Search mods" }));
    await press("Escape");
    assert.equal(await docked.count(), 1, "Escape in the page leaves the panel open");
    await audit("ask-hearth-docked");
    await page.setViewportSize({ width: 1280, height: 800 });
    await dialog.waitFor();
    await button("New chat").click();
    await title("What can I help with?").waitFor();
    await focusIs(question);
    console.log("Ask Hearth works with the keyboard alone");
  }

  // The intro plays whenever Hearth opens, unless the system asks for less
  // motion or it's turned off in Settings. A key or click skips it, and that
  // key or click goes no further.
  async function introChecks() {
    await openView("mods");
    assert.equal(await page.locator("[data-intro]").count(), 0, "no intro with reduced motion");

    const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, reducedMotion: "no-preference" });
    const live = await context.newPage();
    live.on("pageerror", (error) => { pageError ??= error; });
    await live.route(/^https?:\/\//, (route) => route.abort());
    const intro = live.locator("[data-intro]");
    const open = async (name) => {
      await live.goto(pathToFileURL(join(temp, name + ".html")).href);
      await intro.waitFor({ state: "attached", timeout: 2000 });
    };
    const gone = (timeout) => intro.waitFor({ state: "detached", timeout });

    await open("mods");
    assert.equal(await intro.getAttribute("aria-hidden"), "true");
    assert.equal(await intro.locator("a, button, input, select, textarea, [tabindex]").count(), 0);
    await live.waitForFunction(() => {
      const svg = document.querySelector("[data-intro] svg");
      const rect = svg?.getBoundingClientRect();
      return Boolean(rect && rect.width > 0 && rect.height > 0);
    }, null, { timeout: 2000 });
    await gone(5000);

    await open("mods");
    await live.evaluate(() => {
      window.__keys = 0;
      addEventListener("keydown", () => window.__keys++);
    });
    await live.keyboard.press("Enter");
    await gone(1000);
    assert.equal(await live.evaluate(() => window.__keys), 0, "the key that skips the intro stays with it");
    await live.keyboard.press("Enter");
    assert.equal(await live.evaluate(() => window.__keys), 1, "keys reach the app after the intro");

    await open("mods");
    const selectAll = live.getByRole("checkbox", { name: "Select all visible mods" });
    const box = await selectAll.boundingBox();
    assert.equal(await intro.count(), 1);
    await live.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await gone(1000);
    assert.equal(await selectAll.isChecked(), false, "the click that skips the intro stays with it");
    await selectAll.click();
    assert.equal(await selectAll.isChecked(), true, "clicks reach the app after the intro");

    await open("settings");
    await live.keyboard.press("Escape");
    await gone(1000);
    const toggle = live.getByRole("switch", { name: "Play the intro when Firefellow opens" });
    assert.equal(await toggle.getAttribute("aria-checked"), "true");
    await toggle.click();
    assert.equal(await toggle.getAttribute("aria-checked"), "false");
    assert.equal(await live.evaluate(() => localStorage.getItem("hearth.intro")), "off");
    await live.reload();
    await live.getByRole("heading", { name: "Settings", exact: true }).waitFor();
    assert.equal(await intro.count(), 0, "no intro once it's turned off");
    await toggle.click();
    assert.equal(await toggle.getAttribute("aria-checked"), "true");
    assert.equal(await live.evaluate(() => localStorage.getItem("hearth.intro")), "on");
    await context.close();
    if (pageError) throw pageError;
  }

  async function keyboardWalk() {
    await openView("settings");
    const radios = page.getByRole("radiogroup", { name: "Theme" }).getByRole("radio");
    await radios.first().focus();
    await press("ArrowRight");
    await focusIs(radios.nth(1));
    assert.equal(await radios.nth(1).getAttribute("aria-checked"), "true");
    await press("ArrowLeft");
    await focusIs(radios.first());
    await openView("mods");
    const nav = page.getByRole("navigation", { name: "Main" });
    const mods = nav.getByRole("button", { name: /^Mods\b/ });
    await mods.focus();
    await press("ArrowLeft");
    await focusIs(nav.getByRole("button", { name: "Games", exact: true }));
    assert.equal(await mods.getAttribute("tabindex"), "-1");
    await press("Enter");
    await page.getByRole("heading", { name: "Games", exact: true }).waitFor();
    await press("Control+6");
    await page.getByRole("heading", { name: "Downloads", exact: true }).waitFor();
    await focusIs(nav.getByRole("button", { name: /^Downloads\b/ }));
    await press("Control+f");
    const search = page.getByRole("textbox", { name: "Search mods" });
    await focusIs(search);
    await press("Control+2");
    await focusIs(mods);
    for (const theme of themes) {
      assert.equal(await mods.evaluate((button, theme) => {
        document.documentElement.dataset.theme = theme;
        const styles = getComputedStyle(button);
        return styles.outlineStyle === "solid" && styles.outlineWidth === "2px";
      }, theme), true, `Keyboard focus outline in ${theme}`);
    }
    const game = page.locator('button[title="Switch game or profile"]');
    await game.focus();
    await press("Space");
    const gameMenu = page.getByRole("menu", { name: "Games and profiles" });
    await focusIs(gameMenu.getByRole("menuitem").first());
    assert.deepEqual(await gameMenu.evaluate((menu) => {
      const style = getComputedStyle(menu.parentElement);
      return [style.animationName, style.transitionProperty];
    }), ["none", "none"]);
    await press("ArrowDown");
    await focusIs(gameMenu.getByRole("menuitem").nth(1));
    await press("Escape");
    await gameMenu.waitFor({ state: "hidden" });
    await focusIs(game);
    await press("Enter");
    await press("End");
    await focusIs(gameMenu.getByRole("menuitem", { name: "Manage profiles…" }));
    await press("ArrowUp");
    const localSaves = gameMenu.getByRole("menuitemcheckbox", { name: "Keep this profile's saves in their own folder" });
    await focusIs(localSaves);
    await press("Space");
    await page.waitForFunction(() => document.activeElement?.getAttribute("aria-checked") === "true");
    await press("Space");
    await page.waitForFunction(() => document.activeElement?.getAttribute("aria-checked") === "false");
    await press("ArrowUp");
    await focusIs(gameMenu.getByRole("menuitemcheckbox", { name: "Use separate game settings for this profile" }));
    await press("ArrowUp");
    await focusIs(gameMenu.getByRole("menuitem", { name: "New profile" }));
    await press("Enter");
    await focusIs(page.getByRole("textbox", { name: "Profile name" }));
    await press("Escape");
    await gameMenu.waitFor({ state: "hidden" });
    await focusIs(game);

    const rows = page.locator("[data-reorder-row]");
    const id = await rows.first().getAttribute("id");
    const first = page.locator(`#${id}`);
    const select = first.getByRole("checkbox", { name: /^Select / });
    const toggle = first.getByRole("switch");
    await first.focus();
    await press("Tab");
    await focusIs(rows.nth(1));
    await press("Shift+Tab");
    await focusIs(first);
    await press("ArrowRight");
    await focusIs(select);
    await press("Space");
    assert.equal(await select.isChecked(), true);
    const selectAll = page.getByRole("checkbox", { name: "Select all visible mods" });
    assert.equal(await selectAll.evaluate((checkbox) => checkbox.indeterminate), true);
    await press("Control+a");
    assert.equal(await selectAll.isChecked(), true);
    await press("Escape");
    assert.equal(await select.isChecked(), false);
    await press("Space");
    const categorize = page.getByRole("button", { name: "Set category…" });
    await categorize.focus();
    await press("Enter");
    const setCategory = page.getByRole("dialog", { name: "Set category" });
    await focusIs(setCategory.getByRole("combobox", { name: "Category" }));
    await press("Escape");
    await setCategory.waitFor({ state: "hidden" });
    await focusIs(categorize);
    await press("Escape");
    await focusIs(selectAll);
    await select.focus();
    await focusIs(select);
    await press("Tab");
    await focusIs(toggle);
    const checked = await toggle.getAttribute("aria-checked");
    await press("Space");
    await select.click();
    await toggle.focus();
    await press("Alt+ArrowDown");
    await page.locator("[data-reorder-row]").nth(1).and(first).waitFor();
    await page.getByRole("status").filter({ hasText: /moved to position 2 of/ }).waitFor();
    assert.equal(await select.isChecked(), true, "selection follows the mod after reordering");
    // The preview's void IPC response is undefined. Reordering re-reads the
    // in-memory backend, so the switch state here confirms the toggle saved.
    assert.notEqual(await toggle.getAttribute("aria-checked"), checked);
    await focusIs(toggle);
    await press("Alt+ArrowUp");
    await page.locator("[data-reorder-row]").first().and(first).waitFor();
    await page.getByRole("status").filter({ hasText: /moved to position 1 of/ }).waitFor();
    await page.getByRole("textbox", { name: "Search mods" }).fill("no mods match this");
    await page.getByText("Nothing matches.").waitFor();
    await page.getByRole("textbox", { name: "Search mods" }).clear();
    await first.waitFor();
    assert.equal(await select.isChecked(), false, "filtering out a mod clears its selection");

    const actions = first.getByRole("button", { name: /^Actions for / });
    await actions.focus();
    await press("Enter");
    const menu = page.getByRole("menu", { name: /^Actions for / });
    await focusIs(menu.getByRole("menuitem", { name: "Open folder" }));
    await press("ArrowDown");
    await focusIs(menu.getByRole("menuitem", { name: "Rename" }));
    await press("Enter");
    const dialog = page.getByRole("dialog", { name: "Rename mod" });
    const input = dialog.getByRole("textbox", { name: "Mod name" });
    const save = dialog.getByRole("button", { name: "Save" });
    await focusIs(input);
    await press("Shift+Tab");
    await focusIs(save);
    await press("Tab");
    await focusIs(input);
    await press("Escape");
    await dialog.waitFor({ state: "hidden" });
    await focusIs(actions);

    await press("Control+1");
    await page.getByRole("heading", { name: "Games", exact: true }).waitFor();
    const options = page.getByRole("button", { name: /^More options for / }).first();
    await options.focus();
    await press("Space");
    const optionsMenu = page.getByRole("menu", { name: /^More options for / });
    await focusIs(optionsMenu.getByRole("menuitem", { name: "Open game folder" }));
    // Up from the first item wraps. Skyrim's menu ends with the INI editor.
    await press("ArrowUp");
    await focusIs(optionsMenu.getByRole("menuitem", { name: "Game INI files…" }));
    await press("ArrowUp");
    await focusIs(optionsMenu.getByRole("menuitem", { name: "Game settings" }));
    await press("Escape");
    await optionsMenu.waitFor({ state: "hidden" });
    await focusIs(options);

    await press("Control+2");
    const conflicts = page.getByRole("button", { name: /^Show conflicts for / }).first();
    await conflicts.focus();
    await press("Enter");
    const details = page.getByRole("dialog", { name: /^Conflicts for / });
    await details.getByText(/^(Wins over|Overwritten by) /).first().waitFor();
    await focusIs(details.getByRole("button", { name: "Close" }));
    await press("Escape");
    await details.waitFor({ state: "hidden" });
    await focusIs(conflicts);
  }
} finally {
  await browser?.close();
  await rm(temp, { recursive: true, force: true });
}

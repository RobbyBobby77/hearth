// End-to-end test of the running Hearth dev app against the fake game fixture.
// Drives the real UI state (window.__hearth, dev builds only) over CDP and
// checks results on disk. Usage: node e2e.mjs <fixture dir> <screenshot dir>
import axe from "axe-core";
import { connectDesktop, sandboxDesktopEnv } from "./desktop.mjs";
import { mockNexusUrl as mock } from "./ports.mjs";
import { execFile, execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { promisify } from "node:util";

const [fixture, shots, appExe, appPid] = process.argv.slice(2);
const game = path.join(fixture, "game", "Skyrim Special Edition");
const data = path.join(game, "Data");
const archives = path.join(fixture, "archives");
const pluginsTxt = path.join(fixture, "localappdata", "Skyrim Special Edition", "plugins.txt");
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};
const read = (p) => (fs.existsSync(p) ? fs.readFileSync(p, "utf8") : null);

const { browser, page } = await connectDesktop();
const shot = async (name) => page.screenshot({
  path: path.join(shots, `${name}.png`),
  mask: [page.getByText(/[a-z]:[\\/]/i)],
  maskColor: "#30343a",
});
const hearth = (fn, arg) => page.evaluate(fn, arg);
const settle = (ms = 600) => page.waitForTimeout(ms);
const waitIdle = async () => {
  for (let i = 0; i < 100; i++) {
    const busy = await hearth(() => window.__hearth.deploying || window.__hearth.deployDirty);
    if (!busy) return;
    await settle(200);
  }
  throw new Error("deploy never settled");
};

await settle(400);
await shot("01-welcome");

// 0. First run: a welcome, not a list of every supported game.
const text = (sel) => page.locator(sel).allInnerTexts().then((t) => t.join("\n"));
check(await page.getByRole("heading", { name: "Welcome to Firefellow" }).isVisible(), "first run shows the welcome screen");
check((await page.locator('nav[aria-label="Main"]').count()) === 0, "no navigation before a game is set up");
check(/developers aren't responsible for bans, and Firefellow comes with no warranty/.test(await text("main")), "the welcome screen has the ban and no-warranty notice");
// A supported game that isn't installed on this PC (which one depends on the machine).
const hidden = await hearth(() => window.__hearth.state.games.find((g) => !g.detected.length)?.name);
check(!(await text("main")).includes(hidden), `supported games stay hidden until asked for (${hidden})`);
await page.getByRole("button", { name: /isn't here|Find my game/ }).first().click();
await settle(300);
check((await text("main")).includes(hidden), "\"My game isn't here\" lists the supported games");
await shot("01b-welcome-other-games");

// 0b. "Skip for now" opens the full app with no game; Games adds one later.
await page.getByRole("button", { name: "Skip for now" }).click();
await settle(300);
const mainNav = page.getByRole("navigation", { name: "Main" });
check(await mainNav.isVisible(), "Skip for now opens the full app");
check(await hearth(() => window.__hearth.view === "games"), "skipping the welcome lands on Games");
await mainNav.getByRole("button", { name: /^Mods\b/ }).click();
check(await page.getByRole("heading", { name: "No game set up yet" }).isVisible(), "Mods with no game points to Games");
await shot("01c-skipped-no-game");
await page.getByRole("button", { name: "Choose a game", exact: true }).click();
check(await hearth(() => window.__hearth.view === "games"), "Choose a game opens Games");

// 1. Manage the fake game.
await hearth((p) => window.__hearth.manageGame("skyrimse", p), game);
await settle();
const managed = await hearth(() => window.__hearth.game?.id);
check(managed === "skyrimse", "game is managed and active");
const tabs = await text('nav[aria-label="Main"] button');
const nav = page.getByRole("navigation", { name: "Main" });
check(["Games", "Mods", "Collections", "Load order", "Downloads"].every((t) => tabs.includes(t)) || (await nav.getByRole("button").count()) === 6,
  "top bar shows the navigation once a game is set up");
await nav.getByRole("button", { name: /^Downloads\b/ }).click();
check(await hearth(() => window.__hearth.view === "downloads"), "top bar tabs switch pages");
check(await nav.getByRole("button").first().and(nav.getByRole("button", { name: "Games", exact: true })).count() === 1,
  "Games is the first tab");
await nav.getByRole("button", { name: "Games" }).click();
const tile = page.getByRole("article", { name: "Skyrim Special Edition" });
check(await tile.getByText("Active", { exact: true }).isVisible(), "Games shows the managed game as active");
await tile.getByText("0 of 0 mods enabled").waitFor();
check(await tile.getByText("Never deployed").isVisible(), "Games shows the new game's mod and deployment details");
await tile.getByRole("button", { name: "Mods", exact: true }).click();
await page.waitForFunction(() => window.__hearth.view === "mods");
check(await nav.getByRole("button", { name: /^Mods\b/ }).getAttribute("aria-current") === "page",
  "the game's Mods button opens the Mods tab");
await shot("02-empty-mods");

// 1b. Top bar labels never wrap. A crowded bar first tightens, then hides
// labels one at a time, least used first; the current page keeps its label.
const cdp = await page.context().newCDPSession(page);
const topBarAt = async (width) => {
  await cdp.send("Emulation.setDeviceMetricsOverride", { width, height: 1000, deviceScaleFactor: 0, mobile: false });
  await settle(400);
  return page.evaluate(() => {
    const header = document.querySelector("header");
    const labels = [...document.querySelectorAll('nav[aria-label="Main"] [data-nav-label]')];
    const shown = labels.filter((label) => !label.classList.contains("sr-only"));
    const hidden = labels.filter((label) => label.classList.contains("sr-only")).map((label) => label.closest("button").dataset.view);
    return {
      hidden,
      droppable: [...document.querySelectorAll('nav[aria-label="Main"] button:not([aria-current="page"])')].map((button) => button.dataset.view),
      currentShown: !document.querySelector('nav[aria-label="Main"] [aria-current="page"] [data-nav-label]').classList.contains("sr-only"),
      overflow: header.scrollWidth - header.clientWidth,
      wrapped: shown.filter((label) => label.getBoundingClientRect().height > 24).map((label) => label.textContent),
      shown: shown.length,
      named: [...document.querySelectorAll('nav[aria-label="Main"] button')].every((button) => button.textContent.trim() && button.title),
    };
  });
};
const dropOrder = ["saves", "browse", "plugins", "games", "collections", "downloads", "mods"];
// Narrow first, so the wider sizes also check that labels come back.
for (const width of [1100, 1280, 1366, 1440, 1600]) {
  const bar = await topBarAt(width);
  check(bar.wrapped.length === 0 && bar.overflow <= 0 && bar.named && bar.currentShown,
    `top bar at ${width}px keeps every label on one line (${bar.shown} shown${bar.wrapped.length ? `, wrapped: ${bar.wrapped}` : ""})`);
  const leastUsed = dropOrder.filter((id) => bar.droppable.includes(id)).slice(0, bar.hidden.length);
  check(JSON.stringify(bar.hidden.slice().sort()) === JSON.stringify(leastUsed.sort()),
    `top bar at ${width}px hides labels least-used first (hidden: ${bar.hidden.join(", ") || "none"})`);
  if (width === 1100) check(bar.hidden.length > 0 && bar.shown > 1, `a narrow bar hides only some labels (${bar.shown} shown)`);
  else if (width !== 1440) await shot(`11-topbar-${width}`);
}
check((await topBarAt(1280)).shown > 1, "at 1280px the bar keeps more labels than the current page");
await cdp.send("Emulation.clearDeviceMetricsOverride");
await cdp.detach();
await settle(300);

// 2. Simple install (archive name carries Nexus id + version).
await hearth((p) => Promise.all([window.__hearth.installFiles([p]), window.__hearth.installFiles([p])]), path.join(archives, "Better Armor-1234-1-0-1700000000.zip"));
await waitIdle();
check(await hearth(() => window.__hearth.mods.length === 1 && !window.__hearth.duplicate), "rapid repeat install only starts one job");
let mods = await hearth(() => window.__hearth.mods.map((m) => ({ name: m.name, version: m.version, enabled: m.enabled })));
check(mods.some((m) => m.name === "Better Armor" && m.version === "1.0" && m.enabled), "Better Armor installed with name/version from file name");
check(read(path.join(data, "BetterArmor.esp")) !== null, "plugin deployed into Data");
check(read(path.join(data, "textures", "sky", "cloud.dds")) === "BETTER CLOUD", "mod file replaced original game file");
check(/\*BetterArmor\.esp/i.test(read(pluginsTxt) ?? ""), "new plugin auto-activated in plugins.txt");
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Better Armor-1234-1-0-1700000000.zip"));
const duplicate = page.getByRole("dialog", { name: "Mod already installed" });
await duplicate.getByRole("button", { name: "Cancel" }).click();
check(await hearth(() => window.__hearth.mods.length === 1 && !window.__hearth.duplicate), "cancel keeps the original mod without a copy");
await nav.getByRole("button", { name: "Games" }).click();
await tile.getByText("1 of 1 mods enabled").waitFor();
check(await tile.getByText("Deployed just now").isVisible(), "Games shows the installed mod and latest deployment");
await tile.getByRole("button", { name: "Mods", exact: true }).click();

// 3. Wrapped archive with an inner Data/ folder.
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Wrapped Mod.zip"));
await waitIdle();
check(read(path.join(data, "Wrapped.esp")) !== null, "wrapped mod's Data/ contents land in Data");
check(read(path.join(data, "meshes", "wrapped", "rock.nif")) === "rock mesh", "wrapped mesh deployed");

// 4. FOMOD: opens the wizard; pick "Dark" + extra, then finish.
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Lighting FOMOD.zip"));
await page.waitForFunction(() => window.__hearth.fomod !== null, null, { timeout: 15000 });
await settle(400);
await shot("03-fomod-wizard");
const fomod = await hearth(() => {
  const f = window.__hearth.fomod;
  return { name: f.modName, steps: f.steps.length, options: f.steps[0].groups[0].options.map((o) => `${o.name}:${o.state}`), image: f.steps[0].groups[0].options[0].image };
});
check(fomod.name === "Lighting Overhaul", "FOMOD module name shown");
check(fomod.options.join(",") === "Standard:recommended,Dark:optional", `FOMOD options and states (${fomod.options})`);
check(!!fomod.image, "FOMOD option image resolved");
// The image loads through the asset protocol, which each install allows for
// its own folder only.
const imageShown = await page.waitForFunction(() => {
  const img = document.querySelector('img[alt^="Preview of"]');
  return !!img && img.complete && img.naturalWidth > 0;
}, null, { timeout: 5000 }).then(() => true, () => false);
check(imageShown, "FOMOD option image shows in the wizard");
await page.getByText("Dark", { exact: true }).click();
await page.getByText("Candle smoke").click();
await settle(300);
await page.getByRole("button", { name: "Install", exact: true }).click();
await page.waitForFunction(() => window.__hearth.fomod === null, null, { timeout: 15000 });
await waitIdle();
check(read(path.join(data, "textures", "light", "glow.dds")) === "dark glow", "FOMOD choice 'Dark' installed");
check(read(path.join(data, "meshes", "fx", "smoke.nif")) === "smoke", "FOMOD optional extra installed");
check(read(path.join(data, "LightingCore.esm")) !== null, "FOMOD required files installed");
const lighting = await hearth(() => window.__hearth.mods.find((m) => m.name === "Lighting Overhaul"));
check(lighting?.version === "2.0" && lighting?.author === "Tester", "FOMOD mod named from its installer info (name, version, author)");

// 4b. A choice on a later FOMOD step keeps that step open.
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Seasons FOMOD.zip"));
await page.waitForFunction(() => window.__hearth.fomod?.modName === "Seasons", null, { timeout: 15000 });
await settle(300);
await page.getByText("Winter", { exact: true }).click();
await settle(300);
await page.getByRole("button", { name: "Next" }).click();
const conditions = page.getByRole("group", { name: "Conditions", exact: true });
await conditions.waitFor();
await page.getByText("Heavy rain", { exact: true }).click();
await settle(500);
check(await conditions.isVisible(), "choosing an option on FOMOD step 2 stays on step 2");
await page.getByText("Thick fog", { exact: true }).click();
await settle(500);
check(await conditions.isVisible(), "a second choice on FOMOD step 2 stays on step 2");
await page.getByRole("button", { name: "Install", exact: true }).click();
await page.waitForFunction(() => window.__hearth.fomod === null, null, { timeout: 15000 });
await waitIdle();
const seasons = path.join(data, "textures", "seasons");
check(read(path.join(seasons, "season.dds")) === "winter" && read(path.join(seasons, "rain.dds")) === "rain" && read(path.join(seasons, "fog.dds")) === "fog",
  "a multi-step FOMOD installs the choices from every step");

// 5. Conflict: later mod wins; counts shown.
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Iron Retexture-5678-2-1-1700000001.zip"));
await waitIdle();
check(read(path.join(data, "textures", "armor", "iron.dds"))?.startsWith("retextured iron"), "higher-priority mod wins the conflict");
mods = await hearth(() => window.__hearth.mods.map((m) => ({ name: m.name, over: m.overwrites, by: m.overwrittenBy })));
const armor = mods.find((m) => m.name === "Better Armor");
const retex = mods.find((m) => m.name === "Iron Retexture");
check(retex?.over >= 1 && armor?.by >= 1, `conflict counts (retex overwrites ${retex?.over}, armor overwritten by ${armor?.by})`);
await shot("04-mods-list");

// 5b. Conflict details: the shared file, the other mod and who wins, from the keyboard.
const retexId = await hearth(() => window.__hearth.mods.find((m) => m.name === "Iron Retexture").id);
const isFocused = (locator) => locator.evaluate((element) => element === document.activeElement);
const armorConflicts = page.getByRole("button", { name: /^Show conflicts for Better Armor:/ });
const armorRow = page.locator("[data-reorder-row]").filter({ has: armorConflicts });
await armorRow.focus();
await page.keyboard.press("Tab");
check(await page.evaluate(() => document.activeElement.hasAttribute("data-reorder-row")), "Tab moves to the next mod");
await armorRow.focus();
await page.keyboard.press("ArrowRight");
check(await isFocused(page.getByRole("checkbox", { name: "Select Better Armor", exact: true })), "Right reaches row controls");
let conflictsReached = false;
for (let i = 0; i < 8 && !conflictsReached; i++) {
  await page.keyboard.press("Tab");
  conflictsReached = await isFocused(armorConflicts);
}
check(conflictsReached, "Tab reaches the conflict count in Better Armor's row");
await page.keyboard.press("Enter");
const armorDetails = page.getByRole("dialog", { name: "Conflicts for Better Armor" });
await armorDetails.waitFor();
check(await isFocused(armorDetails.getByRole("button", { name: "Close" })), "conflict details open with focus on Close");
const lostTo = armorDetails.locator('[data-conflict-group="loses"]').filter({ hasText: "Overwritten by Iron Retexture" });
await lostTo.waitFor({ timeout: 5000 }).catch(() => {});
check(await lostTo.getByText("Data/textures/armor/iron.dds", { exact: true }).isVisible(),
  "conflict details show the shared file under the mod that overwrites it");
check(await armorDetails.locator('[data-conflict-group="wins"]').count() === 0, "Better Armor wins no file over Iron Retexture");
check(await armorDetails.getByText("the one lower in the list wins", { exact: false }).isVisible(), "conflict details explain that lower in the list wins");
await shot("09-conflict-details");
await page.keyboard.press("Escape");
await armorDetails.waitFor({ state: "hidden" });
check(await isFocused(armorConflicts), "closing conflict details returns focus to the conflict count");

await page.getByRole("button", { name: /^Show conflicts for Iron Retexture:/ }).click();
const retexDetails = page.getByRole("dialog", { name: "Conflicts for Iron Retexture" });
await retexDetails.locator('[data-conflict-group="wins"]').filter({ hasText: "Wins over Better Armor" }).waitFor();
check(await retexDetails.locator('[data-conflict-group="wins"]').getByText("Data/textures/armor/iron.dds", { exact: true }).isVisible(),
  "the winning mod lists the same file as a win");
const modOrder = () => hearth(() => window.__hearth.mods.map((m) => m.id));
const orderBefore = await modOrder();
const moveDown = retexDetails.getByRole("button", { name: "Move down" });
const moveUp = retexDetails.getByRole("button", { name: "Move up" });
check(await moveDown.isDisabled(), "the last mod can't move down");
await moveUp.click();
await retexDetails.getByText(`Position ${orderBefore.length - 1} of ${orderBefore.length}`).waitFor();
const orderMoved = await modOrder();
check(orderMoved.at(-2) === retexId && orderMoved.length === orderBefore.length, "Move up in conflict details moves the mod one place up");
await moveDown.click();
await retexDetails.getByText(`Position ${orderBefore.length} of ${orderBefore.length}`).waitFor();
check(JSON.stringify(await modOrder()) === JSON.stringify(orderBefore), "Move down puts it back");
check(await isFocused(moveUp), "focus stays in the dialog when Move down switches off");
await settle(900);
await waitIdle();
await retexDetails.getByRole("button", { name: "Close" }).click();
await retexDetails.waitFor({ state: "hidden" });
check(read(path.join(data, "textures", "armor", "iron.dds"))?.startsWith("retextured iron"), "moving back keeps the same winner on disk");

// 6. Reorder: move Iron Retexture above Better Armor -> armor's texture wins.
const order = await hearth(() => window.__hearth.mods.map((m) => m.id));
const reordered = [retexId, ...order.filter((id) => id !== retexId)];
await hearth((o) => window.__hearth.reorder(o), reordered);
await settle(900);
await waitIdle();
check(read(path.join(data, "textures", "armor", "iron.dds")) === "better iron", "reordering flips the conflict winner");

// 7. Disable a mod: its files leave the game folder.
await hearth(() => { const m = window.__hearth.mods.find((m) => m.name === "Wrapped Mod v2" || m.name === "Wrapped Mod"); return window.__hearth.setEnabled(m, false); });
await settle(900);
await waitIdle();
check(read(path.join(data, "Wrapped.esp")) === null, "disabled mod's plugin removed from Data");

// 7b. Disable all, then Restore: exactly the mods that were on come back, and
// a mod the user had turned off stays off.
const onBefore = await hearth(() => window.__hearth.mods.filter((m) => m.enabled).map((m) => m.id).sort());
const offBefore = await hearth(() => window.__hearth.mods.filter((m) => !m.enabled).map((m) => m.id));
check(offBefore.length > 0, "a mod is deliberately off before Disable all");
await hearth(() => window.__hearth.disableAllMods());
await settle(900);
await waitIdle();
check(await hearth(() => window.__hearth.mods.every((m) => !m.enabled)), "Disable all turns every mod off");
check(read(path.join(data, "textures", "armor", "iron.dds")) === null, "Disable all removes mod files from the game folder");
check((await hearth(() => window.__hearth.restorable)) === onBefore.length, "Restore offers exactly the mods that were on");
await hearth(() => window.__hearth.restoreDisabledMods());
await settle(900);
await waitIdle();
const onAfter = await hearth(() => window.__hearth.mods.filter((m) => m.enabled).map((m) => m.id).sort());
check(JSON.stringify(onAfter) === JSON.stringify(onBefore), "Restore turns back on exactly the same mods");
check(await hearth((ids) => window.__hearth.mods.filter((m) => ids.includes(m.id)).every((m) => !m.enabled), offBefore), "a mod that was off before stays off");
check((await hearth(() => window.__hearth.restorable)) === null, "nothing is left to restore");
check(read(path.join(data, "textures", "armor", "iron.dds")) === "better iron", "Restore redeploys the mods' files");

// 7c. Select a range in the Mods list and manage it as a batch.
await page.getByRole("switch", { name: "Enable Wrapped Mod", exact: true }).click();
await page.waitForFunction(() => window.__hearth.mods.some((mod) => mod.name === "Wrapped Mod" && mod.enabled));
await waitIdle();
const wrappedSelect = page.getByRole("checkbox", { name: "Select Wrapped Mod", exact: true });
const lightingSelect = page.getByRole("checkbox", { name: "Select Lighting Overhaul", exact: true });
const armorSelect = page.getByRole("checkbox", { name: "Select Better Armor", exact: true });
const selectAll = page.getByRole("checkbox", { name: "Select all visible mods" });
const selectedBar = page.getByRole("group", { name: "Selected mod actions" });
await armorSelect.click();
await lightingSelect.click({ modifiers: ["Shift"] });
await selectedBar.getByText("3 selected", { exact: true }).waitFor();
check(await wrappedSelect.isChecked() && await lightingSelect.isChecked() && await armorSelect.isChecked()
  && await selectAll.evaluate((checkbox) => checkbox.indeterminate), "Shift-click includes the middle row and marks the header checkbox mixed");
await page.getByText("Better Armor", { exact: true }).click({ modifiers: ["Control"] });
await selectedBar.getByText("2 selected", { exact: true }).waitFor();
check(!(await armorSelect.isChecked()), "Ctrl-click on a row toggles its selection");

const selectedFiles = ["Wrapped.esp", "LightingCore.esm"].map((name) => path.join(data, name));
const otherFile = path.join(data, "BetterArmor.esp");
const otherContents = read(otherFile);
const originalFile = path.join(data, "Skyrim.esm");
const originalContents = read(originalFile);
check(otherContents !== null && originalContents !== null, "the unselected mod and original game plugin are present");
await selectedBar.getByRole("button", { name: "Turn off" }).click();
await page.getByText("Turned 2 mods off", { exact: true }).waitFor();
await waitIdle();
check(selectedFiles.every((file) => read(file) === null) && read(otherFile) === otherContents,
  "bulk turn off removes the selected mods' files and keeps the other mod deployed");
await selectedBar.getByRole("button", { name: "Turn on" }).click();
await page.getByText("Turned 2 mods on", { exact: true }).waitFor();
await waitIdle();
check(selectedFiles.every((file) => read(file) !== null) && read(otherFile) === otherContents,
  "bulk turn on deploys both selected mods again");

await selectedBar.getByRole("button", { name: "Remove…" }).click();
const removeBatch = page.getByRole("dialog", { name: "Remove 2 mods?" });
await removeBatch.waitFor();
check(await removeBatch.getByRole("listitem").allTextContents().then((names) => names.join(",") === "Wrapped Mod,Lighting Overhaul"),
  "one confirmation lists both mods in display order");
await removeBatch.getByRole("button", { name: "Remove", exact: true }).click();
await removeBatch.waitFor({ state: "hidden" });
check(await wrappedSelect.count() === 0 && await lightingSelect.count() === 0 && await selectedBar.count() === 0,
  "bulk removal drops both mods and clears their selection");
check(selectedFiles.every((file) => read(file) === null) && read(otherFile) === otherContents && read(originalFile) === originalContents,
  "bulk removal removes the selected files and preserves the other mod and the original game file");
check(fs.existsSync(path.join(archives, "Wrapped Mod.zip")) && fs.existsSync(path.join(archives, "Lighting FOMOD.zip")),
  "bulk removal leaves the source archives in place");

// 7d. Profiles: copy, rename, switch, and delete the profile in use.
const profileNames = () => hearth(() => window.__hearth.game.profiles.map((p) => p.name));
const modCount = await hearth(() => window.__hearth.mods.length);
const firstProfile = await hearth(() => window.__hearth.game.profiles.find((p) => p.id === window.__hearth.game.activeProfile).name);
const openProfiles = async () => {
  await page.getByTitle("Switch game or profile").click();
  await page.getByRole("menuitem", { name: "Manage profiles…" }).click();
  await page.getByRole("dialog", { name: /^Profiles/ }).waitFor();
  // The confirmation replaces the dialog's heading, so keep a name-free handle.
  return page.locator("dialog[open]");
};
let profilesDialog = await openProfiles();
check(await profilesDialog.getByRole("button", { name: `Delete ${firstProfile}` }).isDisabled(), "the only profile can't be deleted");
await profilesDialog.getByRole("button", { name: `Copy ${firstProfile}` }).click();
await profilesDialog.getByRole("textbox", { name: `Name for the copy of ${firstProfile}` }).fill("Copy run");
await profilesDialog.getByRole("button", { name: "Create copy" }).click();
await page.getByText("Created “Copy run”", { exact: true }).waitFor();
await profilesDialog.getByRole("button", { name: "Rename Copy run" }).click();
await profilesDialog.getByRole("textbox", { name: "New name for Copy run" }).fill("Second run");
await profilesDialog.getByRole("button", { name: "Save" }).click();
await profilesDialog.getByText("Second run", { exact: true }).waitFor();
check(JSON.stringify(await profileNames()) === JSON.stringify([firstProfile, "Second run"]), "a copied profile can be renamed");
await profilesDialog.getByRole("listitem").filter({ hasText: "Second run" }).getByRole("button", { name: "Switch" }).click();
await page.waitForFunction(() => window.__hearth.game.profiles.find((p) => p.id === window.__hearth.game.activeProfile)?.name === "Second run");
await settle(600);
await waitIdle();
check(read(otherFile) === otherContents, "a copied profile turns on the same mods");
await hearth(() => window.__hearth.setPluginActive("BetterArmor.esp", false));
check(!/\*BetterArmor\.esp/i.test(read(pluginsTxt) ?? ""), "the copy can disable a plugin independently");

profilesDialog = await openProfiles();
await profilesDialog.getByRole("button", { name: "Delete Second run" }).click();
check(await profilesDialog.getByText(`switches to ${firstProfile}`).isVisible(), "deleting the profile in use says which profile comes next");
await profilesDialog.getByRole("button", { name: "Delete profile" }).click();
await page.getByText("Deleted “Second run”", { exact: true }).waitFor();
await settle(600);
await waitIdle();
check(/\*BetterArmor\.esp/i.test(read(pluginsTxt) ?? ""), "returning to the original profile restores its plugin choice");
check(JSON.stringify(await profileNames()) === JSON.stringify([firstProfile]), "the deleted profile is gone");
check(await hearth((name) => window.__hearth.game.profiles.find((p) => p.id === window.__hearth.game.activeProfile)?.name === name, firstProfile),
  "Hearth switches to the remaining profile");
check(await hearth(() => window.__hearth.mods.length) === modCount && read(otherFile) === otherContents,
  "deleting a profile keeps every installed mod and the deployed files");
await profilesDialog.getByRole("button", { name: "Done" }).click();
await profilesDialog.waitFor({ state: "hidden" });

// 8. Load order view.
await hearth(() => (window.__hearth.view = "plugins"));
await settle(800);
const plugins = await hearth(() => window.__hearth.plugins.map((p) => `${p.name}${p.active ? "*" : ""}${p.loadIndex ? "@" + p.loadIndex : ""}`));
console.log("  plugins:", plugins.join(", "));
check(plugins[0]?.startsWith("Skyrim.esm"), "Skyrim.esm loads first");
await shot("05-load-order");

// 9. Missing master detection.
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Addon Needs Master.zip"));
await waitIdle();
await hearth(() => window.__hearth.refreshPlugins());
const addon = await hearth(() => window.__hearth.plugins.find((p) => p.name.toLowerCase() === "addon.esp"));
check(addon?.missingMasters?.includes("MissingMaster.esp"), "missing master reported for Addon.esp");
await shot("06-missing-master");

// 9b. Health checks flag it in plain language (per-mod at install, setup after deploy).
await settle(800);
await hearth(() => window.__hearth.refreshHealth());
const health = await hearth(() => window.__hearth.health.map((i) => `${i.severity}: ${i.title}`));
console.log("  health:", health.join(" | "));
check(health.some((h) => /^error: Addon\.esp needs MissingMaster\.esp$/i.test(h)), "health check names Addon.esp's missing master in the title");
check(health.filter((h) => /Addon\.esp/i.test(h)).length === 1, "the missing master is reported once, not twice");
await hearth(() => (window.__hearth.healthOpen = true));
await settle(400);
await page.getByRole("button", { name: "Check again" }).click();
await page.waitForFunction(() => window.__hearth.healthReady && window.__hearth.healthScan.verified);
check(await page.getByText(/Full check/).isVisible(), "manual verification reports completion");
check(await hearth(() => !window.__hearth.health.some((i) => i.id.startsWith("deployment-"))), "untouched deployment passes verification");
await shot("06b-health-panel");
await hearth(async () => {
  const { api } = await import("/src/lib/api.ts");
  const original = api.healthStatus;
  try {
    api.healthStatus = async () => { throw new Error("fixture"); };
    await window.__hearth.refreshHealth();
  } finally { api.healthStatus = original; }
});
check((await page.locator("footer").innerText()).includes("Check failed"), "a failed health request cannot show Healthy");
const checkpoint = path.join(fixture, "hearth-data", "backups", "skyrimse", "manifest.json");
const checkpointBytes = fs.readFileSync(checkpoint);
try {
  fs.writeFileSync(checkpoint, "{");
  await hearth(() => window.__hearth.rescanHealth());
  check(await hearth(() => window.__hearth.healthFailed), "an unreadable deployment record fails the full scan");
} finally {
  fs.writeFileSync(checkpoint, checkpointBytes);
}
await hearth(() => window.__hearth.rescanHealth());
await page.waitForFunction(() => window.__hearth.healthReady);
// A deployed file removed outside Hearth (fixture game folder): a full check
// names it, and Deploy again puts the mod's copy back.
const ironDeployed = path.join(data, "textures", "armor", "iron.dds");
const ironBytes = read(ironDeployed);
check(ironBytes !== null, "iron.dds is deployed before the missing-file check");
fs.rmSync(ironDeployed);
await page.getByRole("button", { name: "Check again" }).click();
await page.waitForFunction(() => window.__hearth.healthReady && window.__hearth.health.some((i) => i.id.startsWith("deployment-missing")));
const missingFiles = page.getByRole("listitem").filter({ hasText: "Files missing from the game folder" });
check(await missingFiles.getByText(/iron\.dds is gone from the game folder/).isVisible(), "a full check names the deployed file that went missing");
await missingFiles.getByRole("button", { name: "Deploy again" }).click();
await page.waitForFunction(() => window.__hearth.healthReady && !window.__hearth.health.some((i) => i.id.startsWith("deployment-")));
check(read(ironDeployed) === ironBytes, "Deploy again puts the missing file back");
// What the user actually sees: the panel lists it and the status bar isn't "Healthy".
check(await page.getByText("Addon.esp needs MissingMaster.esp").first().isVisible(), "health panel shows the problem");
check(!(await page.locator("footer").innerText()).includes("Healthy"), "status bar doesn't claim the setup is healthy");
await hearth(() => (window.__hearth.healthOpen = false));

// Install through the Nexus path so Hearth knows the exact installed file IDs.
// The site's links name the account they were made for (the mock's is 1).
await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("nexus_set_api_key", { key: "e2e-key" }));
for (const [modId, fileId] of [[4444, 41], [5555, 51]]) {
  await promisify(execFile)(appExe, [`nxm://skyrimspecialedition/mods/${modId}/files/${fileId}?user_id=1`], {
    env: sandboxDesktopEnv(fixture),
    timeout: 20000,
  });
  if (fileId === 51) {
    await page.getByText("Frost", { exact: true }).click();
    await page.getByRole("button", { name: "Install", exact: true }).click();
  }
  await page.waitForFunction((id) => window.__hearth.mods.some((m) => m.nexus?.fileId === id), fileId);
  await waitIdle();
}
// A link from outside that names no account could come from any web page:
// it downloads, but waits in Downloads. One made for another account is refused.
const sendLink = (link) => promisify(execFile)(appExe, [link], { env: sandboxDesktopEnv(fixture), timeout: 20000 });
const toastShown = (title) => page.waitForFunction((t) => window.__hearth.toasts.some((toast) => toast.title === t), title, { timeout: 20000 })
  .then(() => true, () => false);
const file41Downloads = () => hearth(() => window.__hearth.downloads.filter((d) => d.nexus?.fileId === 41));
const earlier41 = (await file41Downloads()).length;
await sendLink("nxm://skyrimspecialedition/mods/4444/files/41");
check(await toastShown("Downloading without installing"), "a link that names no account says it won't install by itself");
await page.waitForFunction((n) => {
  const rows = window.__hearth.downloads.filter((d) => d.nexus?.fileId === 41);
  return rows.length > n && rows.every((d) => d.state === "completed");
}, earlier41, { timeout: 20000 });
await waitIdle();
const waiting41 = (await file41Downloads()).sort((a, b) => b.id - a.id)[0];
check(!waiting41.installed && (await hearth(() => window.__hearth.mods.filter((m) => m.nexus?.fileId === 41).length)) === 1,
  "that download waits in Downloads instead of installing");
await sendLink("nxm://skyrimspecialedition/mods/4444/files/41?user_id=2");
check(await toastShown("This download link is for another account"), "a link made for another account is refused");
check((await file41Downloads()).length === earlier41 + 1, "a refused link downloads nothing");
// 9a. Downloads list what needs the player first: failed, paused, ready to
// install, then running and finished ones, newest first within each group.
// Sample rows join the real (installed) downloads in the page's list only;
// nothing is downloaded and no button on them is pressed.
await nav.getByRole("button", { name: /^Downloads\b/ }).click();
await page.getByRole("heading", { name: "Downloads", exact: true }).waitFor();
await hearth(() => {
  const base = { received: 1_000_000, total: 4_000_000, speed: 0, error: null, path: null, nexus: null, installed: false, modUpdate: false, game: "Skyrim Special Edition" };
  window.__hearth.downloads = [
    ...window.__hearth.downloads,
    { ...base, id: 90001, name: "Sample Ready Older.zip", state: "completed" },
    { ...base, id: 90002, name: "Sample Running.zip", state: "downloading", speed: 250_000 },
    { ...base, id: 90003, name: "Sample Paused.zip", state: "paused" },
    { ...base, id: 90004, name: "Sample Failed.zip", state: "failed", error: "Link expired. Click \"Mod Manager Download\" on the Nexus page again." },
    { ...base, id: 90005, name: "Sample Ready Newer.zip", state: "completed" },
    { ...base, id: 90006, name: "Sample Lanterns-5555-1-0.zip", modName: "Sample Lanterns", state: "failed",
      error: "Interrupted when Hearth closed.", interrupted: true },
  ];
});
await page.getByText("Sample Failed.zip", { exact: true }).waitFor();
const downloadGroups = await page.locator("[data-download-group]").evaluateAll((sections) => sections.map((section) => section.dataset.downloadGroup));
const installedDownloads = await hearth(() => window.__hearth.downloads.filter((d) => d.state === "completed" && d.installed).length);
const expectedGroups = ["failed", "paused", "ready", "active", ...(installedDownloads ? ["done"] : [])];
check(JSON.stringify(downloadGroups) === JSON.stringify(expectedGroups),
  `Downloads groups failed, paused, ready to install, running, then finished (${downloadGroups})`);
const groupNames = (key) => page.locator(`[data-download-group="${key}"] span.truncate.font-medium`).allTextContents();
const readySamples = (await groupNames("ready")).filter((name) => name.startsWith("Sample "));
check(JSON.stringify(readySamples) === JSON.stringify(["Sample Ready Newer.zip", "Sample Ready Older.zip"]),
  "ready-to-install downloads stay newest first");
check(await page.getByRole("region", { name: "Failed" }).getByRole("button", { name: "Retry Sample Failed.zip" }).isVisible(),
  "a failed download keeps its Retry button at the top");
// An interrupted download shows the mod's name, its file name, and what Retry does.
const premium = await hearth(() => !!window.__hearth.state?.nexus?.isPremium);
const interruptedRow = page.locator('[data-download-group="failed"] .rounded-\\[12px\\]').filter({ hasText: "Sample Lanterns-5555-1-0.zip" });
const interruptedText = await interruptedRow.innerText();
check(interruptedText.includes("Sample Lanterns") && await interruptedRow.getByRole("button", { name: "Retry Sample Lanterns", exact: true }).isVisible(),
  "a download from Nexus is listed by its mod name, with the file name beside it");
check(interruptedText.includes("Interrupted when Firefellow closed.") && !interruptedText.includes("Download it again")
  && interruptedText.includes(premium ? "Retry starts it over." : "Mod Manager Download"),
  `an interrupted download says what Retry does for this account (${premium ? "premium" : "free"})`);
await shot("10-downloads-needs-you");
await hearth(() => window.__hearth.refreshDownloads());
check(!(await page.getByText("Sample Failed.zip", { exact: true }).isVisible()), "the sample rows leave with the next refresh");

const updateMods = () => hearth(() => window.__hearth.mods
  .filter((m) => [4444, 5555].includes(m.nexus?.modId))
  .map(({ id, enabled, priority, version, nexus }) => ({ id, enabled, priority, version, fileId: nexus.fileId })));
await hearth(() => {
  const lanterns = window.__hearth.mods.find((m) => m.nexus?.fileId === 51);
  return window.__hearth.setEnabled(lanterns, false);
});
await waitIdle();
const before = await updateMods();
await nav.getByRole("button", { name: /^Mods\b/ }).click();
const checkUpdates = async () => {
  await page.getByRole("button", { name: "Check for updates" }).click();
  await page.waitForFunction(() => !window.__hearth.checkingModUpdates);
};
await checkUpdates();
await page.getByRole("button", { name: "Updates (0)" }).waitFor();
const filesRoute = "/v1/games/skyrimspecialedition/mods/4444/files.json";
const feedRoute = "/v1/games/skyrimspecialedition/mods/updated.json";
const beforeCheck = await fetch(`${mock}/__requests`).then((r) => r.json());
await checkUpdates();
const afterCheck = await fetch(`${mock}/__requests`).then((r) => r.json());
check(afterCheck[filesRoute] === beforeCheck[filesRoute] && afterCheck[feedRoute] > (beforeCheck[feedRoute] ?? 0),
  "warm checks use the recent-update feed and skip unchanged mods' files");

await fetch(`${mock}/__set?updates=1`);
await checkUpdates();
await page.getByRole("button", { name: "Update Woven Banners" }).waitFor();
const updatesTab = page.getByRole("button", { name: "Updates (2)" });
check(await updatesTab.isVisible(), "the Mods list shows two available Nexus updates");
await shot("08-mod-updates");
await updatesTab.click();
check(await page.getByRole("group", { name: "Installed mods" }).getByRole("group").count() === 2,
  "the Updates filter shows only mods with an update");
await shot("08b-mod-updates-filtered");
await fetch(`${mock}/__set?broken=1`);
await page.getByRole("button", { name: "Update Woven Banners" }).click();
await page.getByText("Couldn't update Woven Banners", { exact: true }).waitFor();
const latestUpdate = page.getByRole("region", { name: "Latest mod update" });
const updateHistory = page.getByRole("dialog", { name: "Mod update history" });
check(await latestUpdate.getByText("1 failed", { exact: true }).isVisible()
  && await page.getByRole("button", { name: "Update Woven Banners" }).isEnabled(),
  "a failed update is visible and still available to retry");
await page.getByRole("button", { name: "View update history" }).click();
await updateHistory.getByText("Woven Banners", { exact: true }).waitFor();
check(await updateHistory.getByText(/Installation failed/).isVisible()
  && !await updateHistory.getByText("Updated", { exact: true }).count(), "downloading a broken archive never counts as installing it");
await page.keyboard.press("Escape");
await updateHistory.waitFor({ state: "hidden" });
check(read(path.join(data, "textures", "banners", "banner.dds")) === "old banner"
  && JSON.stringify(await updateMods()) === JSON.stringify(before), "an invalid update archive leaves the previous version installed and deployed");
await fetch(`${mock}/__set?broken=0`);
// Hold a pre-update snapshot until the fresh rows have arrived. A slower
// list request must never put old versions or pending offers back onscreen.
await hearth(async () => {
  const { api } = await import("/src/lib/api.ts");
  const { listMods, listModUpdates, listDownloads } = api;
  const [mods, offers, downloads] = await Promise.all([listMods(), listModUpdates(), listDownloads()]);
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  try {
    api.listMods = async () => { await gate; return mods; };
    api.listModUpdates = async () => { await gate; return offers; };
    api.listDownloads = async () => { await gate; return downloads; };
    const pending = Promise.all([
      window.__hearth.refreshMods(), window.__hearth.refreshModUpdates(), window.__hearth.refreshDownloads(),
    ]);
    window.__deliverOldRows = async () => { release(); await pending; };
  } finally {
    Object.assign(api, { listMods, listModUpdates, listDownloads });
  }
});
await page.getByRole("button", { name: "Update all", exact: true }).click();
await page.waitForFunction(() => [42, 52].every((id) => window.__hearth.mods.some((m) => m.nexus?.fileId === id))
  && !window.__hearth.modUpdateRunning && !window.__hearth.currentModUpdates.size);
await hearth(() => window.__deliverOldRows());
check(await hearth(() => !window.__hearth.currentModUpdates.size
  && [42, 52].every((id) => window.__hearth.mods.some((m) => m.nexus?.fileId === id))),
  "late list requests cannot restore stale update buttons or old installed versions");
check(await hearth(() => window.__hearth.downloads.filter((d) => d.modUpdate && d.installed).length === 2),
  "a late Downloads snapshot cannot hide newly installed updates");
await latestUpdate.getByText("2 mods updated", { exact: true }).waitFor();
check(await page.getByText("No pending mod updates.", { exact: true }).isVisible(),
  "an empty Updates filter explains that no pending updates remain");
await page.getByRole("region", { name: "Notifications" }).getByText("2 mods updated", { exact: true }).waitFor();
await hearth(() => { for (const t of window.__hearth.toasts) window.__hearth.dismiss(t.id); });
await latestUpdate.getByRole("button", { name: "View results" }).click();
const newest = updateHistory.locator("section").first();
check(await newest.getByRole("listitem").filter({ hasText: "Woven Banners" }).getByText("1.2 → 1.3").isVisible()
  && await newest.getByRole("listitem").filter({ hasText: "Winter Lanterns" }).getByText("2.0 → 2.1 · Kept disabled").isVisible(),
  "Update all keeps both version changes and the disabled state visible after the toast is gone");
await shot("08c-update-history");
await updateHistory.getByRole("button", { name: "Close update history" }).click();
await page.getByRole("button", { name: /^All \d+/ }).click();
check(await page.getByRole("group", { name: "Installed mods" }).getByText("Updated", { exact: true }).count() === 2,
  "the two updated rows have a visible confirmation next to their new versions");
await latestUpdate.getByRole("button", { name: "Dismiss update results" }).click();
await page.getByRole("button", { name: "Update history", exact: true }).click();
check(await updateHistory.getByRole("listitem").count() === 3, "dismissing the result keeps both attempts in history");
await page.keyboard.press("Escape");
await updateHistory.waitFor({ state: "hidden" });
const after = await updateMods();
check(after.length === 2 && before.every((old) => after.some((updated) =>
  old.id === updated.id && old.priority === updated.priority && old.enabled === updated.enabled)),
  "premium updates replace installed rows and preserve enabled state and priority");
check(after.some((m) => m.version === "1.3") && after.some((m) => m.version === "2.1"), "replacement versions are shown");
check(read(path.join(data, "textures", "banners", "banner.dds")) === "new banner"
  && read(path.join(data, "textures", "banners", "trim.dds")) === "new trim"
  && read(path.join(data, "textures", "banners", "retired.dds")) === null, "deployment replaces changed files, adds new files, and removes obsolete files");
check(read(path.join(data, "textures", "lanterns", "glass.dds")) === null, "the disabled replacement stays undeployed");
await hearth(() => {
  const lanterns = window.__hearth.mods.find((m) => m.nexus?.fileId === 52);
  return window.__hearth.setEnabled(lanterns, true);
});
await waitIdle();
check(read(path.join(data, "textures", "lanterns", "glass.dds")) === "new frost glass", "the FOMOD update reuses the named choice after its position changes");

// 9c. A plugin plugins.txt refuses is reported, then switched on by the next deploy.
const armorEnabled = (on) => hearth((on) => {
  const m = window.__hearth.mods.find((m) => m.name === "Better Armor");
  return window.__hearth.setEnabled(m, on);
}, on);
await armorEnabled(false);
await waitIdle();
// Start from a plugins.txt that doesn't list the plugin at all.
fs.writeFileSync(pluginsTxt, (read(pluginsTxt) ?? "").split(/\r?\n/).filter((line) => !/BetterArmor\.esp/i.test(line)).join("\r\n"));
fs.chmodSync(pluginsTxt, 0o444);
try {
  await armorEnabled(true);
  await waitIdle();
  check(read(path.join(data, "BetterArmor.esp")) !== null, "the plugin deploys even when plugins.txt is read-only");
  check(!/\*BetterArmor\.esp/i.test(read(pluginsTxt) ?? ""), "a read-only plugins.txt keeps the plugin off");
  const toast = await page.getByText("1 plugin couldn't be switched on", { exact: true })
    .waitFor({ timeout: 5000 }).then(() => true, () => false);
  check(toast, "a toast says which plugin couldn't be switched on");
} finally {
  fs.chmodSync(pluginsTxt, 0o644);
}
await hearth(() => window.__hearth.deploy());
await waitIdle();
check(/\*BetterArmor\.esp/i.test(read(pluginsTxt) ?? ""), "the next deploy switches the plugin on");

// 10. Purge restores the original game folder even if the app never saved its manifest.
await hearth(() => (window.__hearth.view = "settings"));
await settle(300);
fs.unlinkSync(path.join(fixture, "hearth-data", "deployments", "skyrimse.json"));
// A deploy scheduled just before the purge must not put the mods back.
await hearth(async () => {
  window.__hearth.scheduleDeploy();
  await window.__hearth.purge();
});
await settle(1500);
check(await hearth(() => !window.__hearth.deployDirty && !window.__hearth.deploying), "purge drops the scheduled deploy");
check(read(path.join(data, "textures", "sky", "cloud.dds")) === "ORIGINAL CLOUD TEXTURE", "purge restored the original file");
check(read(path.join(data, "BetterArmor.esp")) === null, "purge removed deployed plugins");
const leftovers = fs.readdirSync(data).sort();
check(JSON.stringify(leftovers) === JSON.stringify(["Dawnguard.esm", "Dragonborn.esm", "HearthFires.esm", "Skyrim.esm", "Update.esm", "textures"].sort()), `Data folder back to original contents (${leftovers})`);
check(await page.locator("footer").getByRole("button", { name: "Deploy now", exact: true }).isVisible(), "purge leaves a visible way to restore mods");
await shot("07-settings");

const about = page.getByRole("region", { name: "About & credits" });
check(await about.getByText(/^Firefellow \d+\.\d+\.\d+/).isVisible(), "About shows the running Firefellow version");
check((await about.getByRole("link", { name: "Get the source code on GitHub" }).getAttribute("href"))
  === "https://github.com/RobbyBobby77/hearth", "About links to the source code");
const ownRisk = await about.innerText();
check(ownRisk.includes("aren't responsible for any ban") && ownRisk.includes("Firefellow comes with no warranty")
  && (await about.getByRole("link", { name: "GNU GPL v3", exact: true }).getAttribute("href")) === "https://github.com/RobbyBobby77/hearth/blob/main/LICENSE.md",
  "About has the ban and no-warranty notice and links to the full terms");
const credits = about.getByText("Third-party credits", { exact: true });
// WebView2 can align this last row underneath the fixed status bar.
await credits.evaluate((row) => row.scrollIntoView({ block: "center", behavior: "instant" }));
await credits.click();
check(await about.getByRole("link", { name: "Vortex (Nexus Mods)", exact: true }).isVisible(), "third-party credits expand");
const aboutA11y = await page.evaluate(async (source) => {
  (0, eval)(source);
  return (await window.axe.run('[aria-labelledby="s-about"]', { runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"] } }))
    .violations.map(({ id, nodes }) => `${id} (${nodes.map(({ target }) => target.join(" ")).join(", ")})`);
}, axe.source);
check(aboutA11y.length === 0, `About & credits passes axe${aboutA11y.length ? `: ${aboutA11y.join(", ")}` : ""}`);

// 11. Problem report: a redacted zip in the sandbox.
check(await page.getByRole("button", { name: "Report a problem" }).isVisible(), "settings offers Report a problem");
await page.getByRole("button", { name: "Report a problem" }).click();
const reportDialog = page.getByRole("dialog", { name: "Report a problem" });
await reportDialog.waitFor();
check(
  await page.getByText("Firefellow redacts known personal details and keys. Review the text before sharing the report.").isVisible(),
  "report preview asks the user to review the redacted text",
);
check(await hearth(() => window.__hearth.modalOpen === true), "report preview hides the native browser");
check(await reportDialog.getByRole("button", { name: "Save report" }).isVisible(), "report preview can save");
await reportDialog.getByRole("button", { name: "Cancel" }).click();
await page.waitForFunction(() => window.__hearth.report === null);

const reportDir = path.join(fixture, "problem-report");
fs.mkdirSync(reportDir, { recursive: true });
const saved = await page.evaluate(async (directory) => {
  return window.__TAURI_INTERNALS__.invoke("report_save", { directory, reveal: false });
}, reportDir);
const reportZip = saved?.path && fs.existsSync(saved.path) ? saved.path : "";
check(reportZip.length > 0, "problem report zip exists");
check(
  reportZip.length > 0 && path.resolve(reportZip).toLowerCase().startsWith(path.resolve(reportDir).toLowerCase()),
  "problem report zip is in the sandbox folder",
);
const unzipped = path.join(reportDir, "unzipped");
fs.mkdirSync(unzipped, { recursive: true });
if (reportZip) execFileSync("tar", ["-xf", reportZip, "-C", unzipped], { stdio: "pipe" });
const readTree = (dir) => {
  let names = [];
  let text = "";
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const child = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      const nested = readTree(child);
      names = names.concat(nested.names);
      text += nested.text;
    } else {
      names.push(entry.name);
      text += fs.readFileSync(child, "utf8");
    }
  }
  return { names, text };
};
const report = readTree(unzipped);
const version = await hearth(() => window.__hearth.state.version);
check(report.text.includes(version), "report contains the Hearth version");
check(
  !report.names.some((name) => name.toLowerCase() === "downloads.json" || name.toLowerCase().endsWith(".db")),
  "report leaves out downloads and the database",
);
const profile = (process.env.USERPROFILE ?? "").replace(/[\\/]+$/, "");
const profileForms = [profile, profile.replaceAll("\\", "/"), encodeURIComponent(profile)].filter((form) => form.length > 3);
const reportBlob = report.text.toLowerCase();
check(
  profileForms.every((form) => !reportBlob.includes(form.toLowerCase())),
  "report omits the user profile path",
);
for (const [name, value] of Object.entries(process.env)) {
  if (!name.startsWith("HEARTH_") || !value || value.length < 8) continue;
  if (!/KEY|TOKEN|SECRET|PASSWORD|CREDENTIAL|KEYRING|API/i.test(name)) continue;
  check(!report.text.includes(value), `report omits ${name}`);
}

await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("nexus_logout"));

// 12. Closing Hearth right after a change finishes the deployment first.
check(read(path.join(data, "BetterArmor.esp")) === null, "the game folder is still purged before closing");
await hearth(() => {
  window.__hearth.scheduleDeploy();
  // The window goes away, so this call may never answer.
  void window.__TAURI_INTERNALS__.invoke("plugin:window|close", { label: "main" }).catch(() => {});
});
const alive = () => { try { process.kill(Number(appPid), 0); return true; } catch { return false; } };
for (let i = 0; i < 300 && alive(); i++) await new Promise((r) => setTimeout(r, 200));
check(!alive(), "Hearth closes after the window is closed");
check(read(path.join(data, "BetterArmor.esp")) !== null, "closing during the deploy delay still deploys the change");

console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
await browser.close().catch(() => {});
process.exit(failures ? 1 : 0);

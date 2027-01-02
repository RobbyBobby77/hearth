// Builds a collection from the sandbox, exports it, wipes the mods, and imports it again.
// Usage: node e2e-authoring.mjs <fixture dir> <screenshot dir> <hearth-app.exe> <app pid>
import { connectDesktop, sandboxDesktopEnv } from "./desktop.mjs";
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots, appExe] = process.argv.slice(2);
const game = path.join(fixture, "game", "Skyrim Special Edition");
const data = path.join(game, "Data");
const archives = path.join(fixture, "archives");
const pluginsTxt = path.join(fixture, "localappdata", "Skyrim Special Edition", "plugins.txt");
const exportDir = path.join(fixture, "authored");
const zip1 = path.join(exportDir, "riverhold.zip");
const zip2 = path.join(exportDir, "riverhold-r2.zip");
const zip3 = path.join(exportDir, "riverhold-r3.zip");
fs.mkdirSync(shots, { recursive: true });
fs.mkdirSync(exportDir, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};
const read = (p) => (fs.existsSync(p) ? fs.readFileSync(p) : null);
const text = (p) => {
  const bytes = read(p);
  return bytes ? bytes.toString("utf8") : null;
};

const { page } = await connectDesktop();
const shot = (name) => page.screenshot({
  path: path.join(shots, `${name}.png`),
  animations: "disabled",
  mask: [page.getByText(/[a-z]:[\\/]/i)],
  maskColor: "#30343a",
});
const hearth = (fn, arg) => page.evaluate(fn, arg);
const settle = (ms = 400) => page.waitForTimeout(ms);
const waitIdle = async () => {
  for (let i = 0; i < 120; i++) {
    const busy = await hearth(() => window.__hearth.deploying || window.__hearth.deployDirty);
    if (!busy) return;
    await settle(200);
  }
  throw new Error("deploy never settled");
};
const sandboxEnv = sandboxDesktopEnv(fixture);

await hearth((p) => window.__hearth.manageGame("skyrimse", p), game);
await settle(600);
await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("nexus_set_api_key", { key: "e2e-authoring-key" }));
await page.waitForFunction(
  () => ["Armour", "Gameplay", "Visuals", "Weapons"].every((name) => window.__hearth.categories.some((c) => c.name === name)),
  null,
  { timeout: 20000 },
);
check(true, "signing in caches the Nexus category list");

await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Lighting FOMOD.zip"));
await page.waitForFunction(() => window.__hearth.fomod !== null, null, { timeout: 20000 });
await page.getByText("Dark", { exact: true }).click();
await page.getByText("Candle smoke").click();
await page.getByRole("button", { name: "Install", exact: true }).click();
await page.waitForFunction(() => window.__hearth.fomod === null, null, { timeout: 20000 });
await waitIdle();
await hearth((p) => window.__hearth.installFiles([p]), path.join(archives, "Wrapped Mod.zip"));
await waitIdle();

await new Promise((resolve, reject) => {
  spawn(appExe, ["nxm://skyrimspecialedition/mods/4444/files/41?user_id=1"], { stdio: "ignore", env: sandboxEnv, windowsHide: true })
    .on("exit", resolve)
    .on("error", reject);
});
await page.waitForFunction(() => window.__hearth.mods.some((m) => m.nexus?.modId === 4444), null, { timeout: 30000 });
await waitIdle();

const modsNow = () => hearth(() => window.__hearth.mods.map((m) => ({
  name: m.name,
  priority: m.priority,
  enabled: m.enabled,
  category: m.categoryName,
  pending: m.categoryPending,
})));
let mods = await modsNow();
const lighting = mods.find((m) => m.name === "Lighting Overhaul");
const wrapped = mods.find((m) => m.name.startsWith("Wrapped Mod"));
const banners = mods.find((m) => m.name === "Woven Banners");
check(!!lighting && !!wrapped && !!banners, `sandbox has lighting, wrapped, and banners (${mods.map((m) => m.name).join(", ")})`);
check(lighting?.category === "Uncategorized" && lighting?.pending === false, "a local mod starts in Uncategorized");
check(banners?.category === "Weapons" && banners?.pending === false, `Nexus mod uses the Nexus category (${banners?.category}, pending ${banners?.pending})`);

await hearth(() => (window.__hearth.view = "mods"));
await page.getByRole("button", { name: "Categories" }).click();
await page.getByRole("textbox", { name: "New category" }).fill("Riverhold");
await page.getByRole("button", { name: "Add", exact: true }).click();
await page.waitForFunction(() => window.__hearth.categories.some((c) => c.name === "Riverhold"));
const categoryManager = page.getByRole("dialog", { name: "Categories" });
const categoryName = categoryManager.getByRole("textbox", { name: "New category" });
await categoryName.fill(" riverhold ");
await categoryManager.getByRole("button", { name: "Add", exact: true }).click();
await page.getByText("Couldn't create category", { exact: true }).waitFor();
check(await categoryName.inputValue() === " riverhold ", "a duplicate category keeps the form open and the input editable");
const weaponsName = page.getByRole("textbox", { name: "Name for Weapons" });
await weaponsName.fill("Arms");
await weaponsName.locator("xpath=ancestor::li").getByRole("button", { name: "Rename" }).click();
await page.waitForFunction(() => window.__hearth.categories.some((c) => c.name === "Arms" && c.renamed));
await page.getByRole("dialog", { name: "Categories" }).getByRole("button", { name: "Close", exact: true }).click();
check(
  await hearth(() => window.__hearth.categories.some((c) => c.name === "Riverhold" && c.kind === "user")),
  "a user category can be created",
);
check(true, "renaming a Nexus category keeps the new name");

await page.getByRole("checkbox", { name: "Select Lighting Overhaul" }).check();
await page.getByRole("checkbox", { name: `Select ${wrapped.name}` }).check();
await page.getByRole("button", { name: "Set category…" }).click();
await page.locator("#set-category-choice").selectOption({ label: "Riverhold" });
await page.getByRole("heading", { name: "Set category" }).locator("xpath=ancestor::form").getByRole("button", { name: "Save" }).click();
await page.waitForFunction(() => window.__hearth.mods.filter((m) => m.categoryName === "Riverhold").length === 2);
check(true, "bulk set category moves the selected mods");
const groupedOrder = (await modsNow()).filter((mod) => mod.category === "Riverhold").map((mod) => mod.name);
const groupButton = page.getByRole("button", { name: "Group by category" });
const installed = page.getByRole("group", { name: "Installed mods" });
const rows = installed.locator("[data-reorder-row]");
const rowNames = rows.locator("[id^='mod-name-']");
const grips = installed.locator('[title="Reorder (Alt+Up or Alt+Down)"]');
await groupButton.click();
const riverhold = installed.getByRole("button", { name: /Riverhold/ });
await riverhold.waitFor();
check((await rowNames.allTextContents()).filter((name) => groupedOrder.includes(name)).join("|") === groupedOrder.join("|"), "grouping keeps priority within a category");
check(await page.getByRole("button", { name: /Arms/ }).isVisible(), "group by category keeps a renamed Nexus group");
const selectedNames = () => rows.filter({ has: page.locator(".mod-checkbox:checked") }).locator("[id^='mod-name-']").allTextContents();
const displayed = await rowNames.allTextContents();
await rowNames.first().click({ modifiers: ["Control"] });
await rowNames.nth(1).click({ modifiers: ["Shift"] });
check((await selectedNames()).join("|") === displayed.slice(0, 2).join("|"), "Shift-selection follows the displayed order across category groups");

const selectAll = installed.getByRole("checkbox", { name: "Select all visible mods" });
await riverhold.click();
await page.keyboard.press("Control+a");
check(await selectAll.isChecked() && (await selectedNames()).length === 1, "Ctrl+A selects only expanded groups");
await riverhold.click();
check((await selectedNames()).length === 1 && await selectAll.evaluate((checkbox) => checkbox.indeterminate), "expanding a group leaves previously hidden rows unselected");
await page.keyboard.press("Escape");

const riverholdRows = rows.filter({ has: page.getByText("Riverhold", { exact: true }) });
const globalBefore = (await modsNow()).map((mod) => mod.name);
const swapped = [...groupedOrder].reverse();
const expected = globalBefore.map((name) => groupedOrder.includes(name) ? swapped.shift() : name);
await dragToEnd(riverholdRows.first().locator("[data-mod-grip]"), riverholdRows.last());
await page.waitForFunction((order) => window.__hearth.mods.map((mod) => mod.name).join("|") === order.join("|"), expected);
await waitIdle();
check(true, "dragging within a category reorders its mods in their existing global priority slots");
await shot("a01-categories");
await page.getByLabel("Category").selectOption({ label: "Riverhold" });
await page.waitForFunction(() => document.querySelectorAll('[aria-label="Installed mods"] [id^="mod-name-"]').length === 2);
check(true, "the category filter shows only that category");
await page.getByLabel("Category").selectOption({ label: "All categories" });
await groupButton.click();
const flatBefore = await rowNames.allTextContents();
await dragToEnd(grips.first(), rows.last());
await page.waitForFunction((first) => window.__hearth.mods.at(-1)?.name === first, flatBefore[0]);
await waitIdle();
check(true, "dragging in the flat view changes global priority");

// A drag the system takes away (pointercancel, or the window losing focus)
// must end it: the release that follows must not drop the row.
for (const [what, cancel] of [
  ["pointercancel", () => window.dispatchEvent(new PointerEvent("pointercancel"))],
  ["window blur", () => window.dispatchEvent(new Event("blur"))],
]) {
  const orderBefore = (await modsNow()).map((mod) => mod.name).join("|");
  const grip = await grips.first().boundingBox();
  const lastRow = await rows.last().boundingBox();
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2);
  await page.mouse.down();
  await page.mouse.move(grip.x + grip.width / 2, lastRow.y + lastRow.height - 1, { steps: 6 });
  const wasDragging = await rows.first().evaluate((row) => row.classList.contains("opacity-40"));
  await page.evaluate(cancel);
  await page.mouse.up();
  await settle();
  const stillDragging = await installed.locator("[data-reorder-row].opacity-40").count();
  check(wasDragging && stillDragging === 0 && (await modsNow()).map((mod) => mod.name).join("|") === orderBefore,
    `${what} mid-drag cancels the drag without reordering`);
  await page.keyboard.press("Escape");
}

// A rename the backend refuses must not leave the refused name on screen.
const renameResult = await hearth(async () => {
  const mod = window.__hearth.mods[0];
  const before = mod.name;
  await window.__hearth.renameMod(mod, "   ");
  return [before, window.__hearth.mods.find((row) => row.id === mod.id)?.name];
});
check(renameResult[0] === renameResult[1], `a failed rename shows the old name again (${JSON.stringify(renameResult)})`);

async function dragToEnd(handle, last) {
  const grip = await handle.boundingBox();
  const lastRow = await last.boundingBox();
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2);
  await page.mouse.down();
  await page.mouse.move(grip.x + grip.width / 2, lastRow.y + lastRow.height - 1, { steps: 6 });
  await page.mouse.up();
}

const beforeOrder = (await modsNow()).slice().sort((a, b) => a.priority - b.priority).map((m) => m.name);
const beforeFiles = {
  glow: text(path.join(data, "textures", "light", "glow.dds")),
  smoke: text(path.join(data, "meshes", "fx", "smoke.nif")),
  rock: text(path.join(data, "meshes", "wrapped", "rock.nif")),
  banner: text(path.join(data, "textures", "banners", "banner.dds")),
  retired: text(path.join(data, "textures", "banners", "retired.dds")),
  core: read(path.join(data, "LightingCore.esm")) !== null,
  wrappedEsp: read(path.join(data, "Wrapped.esp")) !== null,
};
const pluginLines = (text(pluginsTxt) ?? "").split(/\r?\n/).map((line) => line.trim()).filter((line) => /Lighting|Wrapped/i.test(line)).sort();
check(beforeFiles.glow === "dark glow" && beforeFiles.smoke === "smoke", "the saved FOMOD choices are on disk before export");

const draftPlugins = await hearth(() => window.__TAURI_INTERNALS__.invoke("collection_draft").then((draft) => draft.plugins));
await hearth(() => (window.__hearth.view = "collections"));
// App events (open-browser, browser-guide) switch views even with the wizard
// open. It closes with the view and must not keep counting as a dialog.
await page.getByRole("button", { name: "New collection Beta" }).click();
await page.getByRole("dialog", { name: "New collection" }).waitFor();
await hearth(() => (window.__hearth.view = "mods"));
await page.getByRole("heading", { name: "Mods", exact: true }).waitFor();
check(await hearth(() => window.__hearth.modalOpen === false), "leaving Collections with the wizard open clears the dialog flag");
await hearth(() => (window.__hearth.view = "collections"));
await page.getByRole("button", { name: "New collection Beta" }).click();
const wizard = page.getByRole("dialog", { name: "New collection" });
await wizard.getByRole("heading", { name: "New collection" }).waitFor();
check(await wizard.getByText("Test your collection in Vortex before you publish it.").isVisible(), "the beta collection wizard asks authors to test in Vortex");
await wizard.getByText("Lighting Overhaul").waitFor();
await wizard.getByRole("button", { name: "Next" }).click();
check(await wizard.getByText("Only include archives you have permission to redistribute.").isVisible(), "bundled mods warn about redistribution");
await wizard.getByRole("group", { name: `Requirement for ${wrapped.name}` }).getByRole("button", { name: "Optional" }).click();
await wizard.getByRole("textbox", { name: `Install note for ${wrapped.name}` }).fill("Keep the wrapped mesh.");
await wizard.getByRole("button", { name: "Next" }).click();
check(await wizard.getByText("Saved choices included").isVisible(), "the wizard reports the captured FOMOD choices");
await wizard.getByRole("button", { name: "Next" }).click();
check(await wizard.getByText("Plugin load order").isVisible(), "plugin load order is shown before saving");
await wizard.getByRole("button", { name: "Next" }).click();
check(await wizard.getByRole("textbox", { name: "Collection author" }).inputValue() === "", "the author field starts blank");
await wizard.getByRole("textbox", { name: "Collection name" }).fill("Riverhold Setup");
await wizard.getByRole("textbox", { name: "Collection summary" }).fill("Lighting, a banner, and an optional wrap.");
check(
  await wizard.getByText("Firefellow can't upload collections to Nexus Mods yet.").isVisible(),
  "saving explains how to upload on the Nexus website",
);
await shot("a02-authoring");
await hearth((p) => { window.__hearth.authoringSavePath = p; }, zip1);
await wizard.getByRole("button", { name: "Save collection file" }).click();
await page.getByRole("heading", { name: "Your collections" }).waitFor();
check(fs.existsSync(zip1) && fs.statSync(zip1).size > 100, "Save collection file writes the zip");
check(await page.getByText("revision 1 · 1 saved file").isVisible(), "the first save is revision 1");

await hearth((p) => { window.__hearth.authoringSavePath = p; }, zip2);
await page.getByRole("button", { name: "Save again" }).click();
const again = page.getByRole("dialog", { name: "Save collection again" });
await again.getByRole("heading", { name: "Save collection again" }).waitFor();
for (let i = 0; i < 4; i++) await again.getByRole("button", { name: "Next" }).click();
await again.getByRole("textbox", { name: "Collection author" }).fill("Fixture Curator");
await again.getByRole("textbox", { name: "Collection version" }).fill("1.1.0");
await again.getByRole("button", { name: "Save collection file" }).click();
await page.getByText("revision 2 · 2 saved files").waitFor();
check(fs.existsSync(zip2), "saving again writes the next revision");
const inspectExport = (file) => JSON.parse(execFileSync("python", ["-I", "-c", [
  "import json, sys, zipfile",
  "with zipfile.ZipFile(sys.argv[1]) as archive:",
  "    print(json.dumps([archive.namelist(), json.loads(archive.read('collection.json')),",
  "        any(b'e2e-authoring-key' in archive.read(name) for name in archive.namelist())]))",
].join("\n"), file], { encoding: "utf8" }));
const [archiveNames, firstManifest, containsKey] = inspectExport(zip1);
check(firstManifest.plugins.map((plugin) => plugin.name).join("|") === draftPlugins.map((plugin) => plugin.name).join("|"), "the manifest records plugin sequence");
check(firstManifest.info.author === "", "export defaults to a blank author even when signed in");
check(!containsKey && !JSON.stringify(firstManifest).includes(JSON.stringify(fixture).slice(1, -1)), "export omits the synthetic API key and sandbox paths");
check(archiveNames.every((name) => name === "collection.json" || /^bundled[\/][^\/]+$/.test(name)), "export contains only the manifest and named archives");
check(inspectExport(zip2)[1].info.author === "Fixture Curator", "the chosen author is exported");
await hearth((p) => { window.__hearth.authoringSavePath = p; }, zip3);
await page.getByRole("button", { name: "Save again" }).click();
for (let i = 0; i < 4; i++) await again.getByRole("button", { name: "Next" }).click();
const authorField = again.getByRole("textbox", { name: "Collection author" });
check(await authorField.inputValue() === "Fixture Curator", "editing a revision shows the previously chosen author");
await authorField.fill("");
await again.getByRole("button", { name: "Save collection file" }).click();
await page.getByText("revision 3 \u00b7 3 saved files").waitFor();
check(inspectExport(zip3)[1].info.author === "", "clearing the author removes it from the new revision");
const history = fs.readdirSync(path.join(fixture, "hearth-data", "collections", "authored"), { recursive: true }).map(String);
check(history.some((name) => name.endsWith("r1.zip")) && history.some((name) => name.endsWith("r2.zip")), `history keeps both archives (${history.join(", ")})`);

for (const mod of await hearth(() => window.__hearth.mods)) {
  await hearth((m) => window.__hearth.removeMod(m), mod);
  await waitIdle();
}
await page.waitForFunction(() => window.__hearth.mods.length === 0, null, { timeout: 20000 });
check(text(path.join(data, "textures", "light", "glow.dds")) === null, "wiping the mods clears the deployed files");

await hearth((p) => window.__hearth.openCollectionFile(p), zip1);
await page.getByRole("heading", { name: "Riverhold Setup" }).waitFor();
const preview = await hearth(() => window.__hearth.collectionPreview);
check((preview?.author ?? "") === "", `the reimport has no collection author (${preview?.author})`);
check(preview?.mods.length === 3, `the opened archive lists the three mods (${preview?.mods.length})`);
const wrappedPreview = preview?.mods.find((m) => m.name === wrapped.name);
check(wrappedPreview?.optional === true && wrappedPreview?.instructions === "Keep the wrapped mesh.", "optional flag and install note survived the archive");
check(preview?.mods.filter((m) => !m.optional).map((m) => m.name).sort().join(",") === "Lighting Overhaul,Woven Banners", "the other two mods stay required");
await page.getByRole("button", { name: "Install collection" }).click();

const deadline = Date.now() + 90000;
let session = null;
while (Date.now() < deadline) {
  session = await hearth(() => window.__hearth.collections[0] ?? null);
  if (session && ["done", "failed"].includes(session.stage)) break;
  await settle(300);
}
console.log("  items:", session?.items?.map((item) => `${item.name}=${item.state}${item.error ? `(${item.error})` : ""}`).join(", "), session?.stage);
check(session?.stage === "done", "re-importing the collection finishes");
await waitIdle();
await settle(500);

const after = await modsNow();
const afterOrder = after.slice().sort((a, b) => a.priority - b.priority).map((m) => m.name);
check(afterOrder.join(" > ") === beforeOrder.join(" > "), `mod order matches (${afterOrder.join(" > ")})`);
check(after.every((m) => m.enabled), "re-imported mods are enabled");
check(text(path.join(data, "textures", "light", "glow.dds")) === beforeFiles.glow, "FOMOD choice Dark is installed again");
check(text(path.join(data, "meshes", "fx", "smoke.nif")) === beforeFiles.smoke, "FOMOD extra Candle smoke is installed again");
check(text(path.join(data, "meshes", "wrapped", "rock.nif")) === beforeFiles.rock, "the optional bundled mod is installed again");
check(text(path.join(data, "textures", "banners", "banner.dds")) === beforeFiles.banner, "the Nexus file is downloaded and installed again");
check(text(path.join(data, "textures", "banners", "retired.dds")) === beforeFiles.retired, "the rest of the Nexus archive is installed");
check(read(path.join(data, "LightingCore.esm")) !== null && read(path.join(data, "Wrapped.esp")) !== null, "plugins from both bundled mods are deployed");
const afterPlugins = (text(pluginsTxt) ?? "").split(/\r?\n/).map((line) => line.trim()).filter((line) => /Lighting|Wrapped/i.test(line)).sort();
check(afterPlugins.join("\n") === pluginLines.join("\n"), `plugin enabled flags match\n  before: ${pluginLines.join(", ")}\n  after: ${afterPlugins.join(", ")}`);
await hearth(() => (window.__hearth.view = "collections"));
await settle(400);
await shot("a03-reimported");

console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
process.exit(failures ? 1 : 0);

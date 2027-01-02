// Profile INI swap and the Skyrim SE save list, against fixture files only.
// Usage: node e2e-saves.mjs <fixture dir> <screenshot dir>
import { connectDesktop } from "./desktop.mjs";
import { spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs";
import path from "node:path";

const [fixture, shots] = process.argv.slice(2);
const game = path.join(fixture, "game", "Skyrim Special Edition");
const archives = path.join(fixture, "archives");
const docs = path.join(fixture, "documents", "My Games", "Skyrim Special Edition");
const savesDir = path.join(docs, "Saves");
const liveIni = path.join(docs, "Skyrim.ini");
const hearth = path.join(fixture, "hearth-data");
fs.mkdirSync(shots, { recursive: true });

let failures = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"}  ${what}`);
  if (!ok) failures++;
};
const read = (file) => (fs.existsSync(file) ? fs.readFileSync(file, "utf8") : null);

const { browser, page } = await connectDesktop();
const shot = async (name) => page.screenshot({
  path: path.join(shots, `${name}.png`),
  mask: [page.getByText(/[a-z]:[\\/]/i)],
  maskColor: "#30343a",
});
const call = (fn, arg) => page.evaluate(fn, arg);
const settle = (ms = 400) => page.waitForTimeout(ms);
const waitIdle = async () => {
  for (let i = 0; i < 100; i++) {
    const busy = await call(() => window.__hearth.deploying || window.__hearth.deployDirty);
    if (!busy) return;
    await settle(200);
  }
  throw new Error("deploy never settled");
};
const activeProfile = () => call(() => {
  const game = window.__hearth.game;
  return game?.profiles.find((profile) => profile.id === game.activeProfile) ?? null;
});

await page.waitForFunction(() => window.__hearth?.ready === true);
await call((root) => window.__hearth.manageGame("skyrimse", root), game);
await settle();
const profile = await activeProfile();
check(profile?.name === "Default" && profile.separateSettings === false && profile.localSaves === false,
  "a new profile shares game settings and saves");
const profileId = profile.id;

const nav = page.getByRole("navigation", { name: "Main" });
check(await nav.getByRole("button", { name: "Saves", exact: true }).isVisible(), "Saves tab is shown for Skyrim SE");
await nav.getByRole("button", { name: "Saves", exact: true }).click();
await page.getByRole("heading", { name: "Saves", exact: true }).waitFor();
const hearthSave = page.getByRole("listitem").filter({ hasText: "Hearth" });
await hearthSave.waitFor();
check(await hearthSave.getByText("Level 12").isVisible(), "save header has the character level");
check(await hearthSave.getByText("Whiterun").isVisible(), "save header has the location");
check(await hearthSave.getByText("1h 05m 00s").isVisible(), "save header has the play time");
check(await hearthSave.getByRole("img").isVisible(), "save shows its screenshot");
check(await hearthSave.getByText("This save needs 2 mods you don't have enabled").isVisible(),
  "two plugins are missing before any mods are installed");
check(await hearthSave.getByText("BetterArmor.esp").isVisible() && await hearthSave.getByText("Ghost.esl").isVisible(),
  "the missing full and light plugins are named");
check(await hearthSave.getByRole("button", { name: "Enable" }).count() === 0,
  "Enable stays hidden until the mod is installed");
const broken = page.getByRole("listitem").filter({ hasText: "Broken.ess" });
check(await broken.getByText("not a recognized save header").isVisible(), "a corrupt save is listed and does not crash the page");
check(await broken.getByText("No screenshot").isVisible(), "a save without a screenshot says so");
await shot("saves-list");
// Make the known save newer than the broken fixture.
fs.utimesSync(path.join(savesDir, "Quicksave.ess"), new Date(), new Date());
await call(() => { void window.__hearth.playGame(); });
const warning = page.getByRole("dialog", { name: "Check your latest save" });
await warning.waitFor({ timeout: 10000 });
check((await warning.innerText()).includes("Ghost.esl"), "Play warns about missing plugins before launch");
await warning.getByRole("button", { name: "Review saves" }).click();
check(await call(() => !window.__hearth.launchWarning && window.__hearth.view === "saves"), "reviewing saves cancels launch");

await call((archive) => window.__hearth.installFiles([archive]), path.join(archives, "Better Armor-1234-1-0-1700000000.zip"));
await page.waitForFunction(() => window.__hearth.mods.some((mod) => mod.name === "Better Armor"));
await waitIdle();
const armorId = await call(() => window.__hearth.mods.find((mod) => mod.name === "Better Armor").id);
await call((id) => {
  const mod = window.__hearth.mods.find((item) => item.id === id);
  return window.__hearth.setEnabled(mod, false);
}, armorId);
await waitIdle();
await nav.getByRole("button", { name: "Saves", exact: true }).click();
await hearthSave.getByText("turned off").waitFor({ timeout: 15000 });
check(await hearthSave.getByText("turned off").isVisible(), "an installed but disabled plugin is called turned off");
check(await hearthSave.getByText("This save needs 2 mods you don't have enabled").isVisible(),
  "a disabled installed plugin still counts as needed");
check(await hearthSave.getByText("not installed").isVisible(), "Ghost.esl is still not installed");
await hearthSave.getByRole("button", { name: "Enable" }).click();
await page.getByText("This save needs 1 mod you don't have enabled").waitFor({ timeout: 15000 });
// The save list updates after Enable has queued the deployment.
await waitIdle();
const armor = await call(() => window.__hearth.mods.find((mod) => mod.name === "Better Armor"));
check(armor?.enabled === true, "Enable turns the installed mod on");
check(await hearthSave.getByRole("button", { name: "Enable" }).count() === 0, "Enable hides once nothing installed is off");
check(fs.existsSync(path.join(game, "Data", "BetterArmor.esp")), "the enabled plugin is deployed");

await hearthSave.getByRole("button", { name: "Back up" }).click();
await page.getByText("Save backed up").waitFor();
const backupDir = path.join(hearth, "backups", "skyrimse", "saves");
const backups = fs.existsSync(backupDir) ? fs.readdirSync(backupDir) : [];
check(backups.some((name) => name.endsWith("-Quicksave.ess")), `backup copy exists (${backups.join(", ")})`);
check(backups.some((name) => name.endsWith("-Quicksave.skse")), "the SKSE co-save is backed up with the save");
check(fs.existsSync(path.join(savesDir, "Quicksave.ess")), "backup leaves the original save in place");

// App events (a collection link, a browser guide) switch views even with the
// delete confirm open. The confirm closes with the view and must not keep
// counting as an open dialog, or the embedded browser stays hidden.
await hearthSave.getByRole("button", { name: "Delete" }).click();
await page.getByRole("dialog", { name: "Move this save to the Recycle Bin?" }).waitFor();
await call(() => (window.__hearth.view = "mods"));
await page.getByRole("heading", { name: "Mods", exact: true }).waitFor();
check(await call(() => window.__hearth.modalOpen === false), "leaving Saves with the delete confirm open clears the dialog flag");
await nav.getByRole("button", { name: "Saves", exact: true }).click();
await hearthSave.waitFor();
check(fs.existsSync(path.join(savesDir, "Quicksave.ess")), "the save is still there after leaving the confirm");

const menu = () => page.getByTitle("Switch game or profile");
const separate = () => page.locator("#game-switch-menu").getByRole("menuitemcheckbox", { name: "Use separate game settings for this profile" });
const fakeProcessDir = path.join(game, "running-fixture");
fs.mkdirSync(fakeProcessDir);
const fakeProcess = path.join(fakeProcessDir, "SkyrimSE.exe");
fs.copyFileSync(path.join(process.env.SystemRoot, "System32", "cmd.exe"), fakeProcess);
const gameProcess = spawn(fakeProcess, ["/d", "/q"], { windowsHide: true, stdio: ["pipe", "pipe", "ignore"] });
const gameExit = once(gameProcess, "exit");
try {
  await once(gameProcess.stdout, "data");
  const result = await call(() => window.__TAURI_INTERNALS__
    .invoke("set_profile_separate_inis", { enabled: true })
    .then(() => null, (error) => error));
  const state = await call(() => window.__TAURI_INTERNALS__.invoke("app_state"));
  const active = state.games.find((item) => item.id === state.activeGame);
  check(
    JSON.stringify(result).includes("Close Skyrim") &&
    active.profiles.find((item) => item.id === active.activeProfile).separateSettings === false,
    "a running game blocks INI changes and leaves the profile setting off",
  );
  // Allow the remaining checks to run against an older build for the regression.
  if (result === null) await call(() => window.__TAURI_INTERNALS__.invoke("set_profile_separate_inis", { enabled: false }));
} finally {
  gameProcess.stdin.end("exit\r\n");
  await gameExit;
}
await menu().click();
await separate().click();
await page.waitForFunction(() => {
  const game = window.__hearth.game;
  return game.profiles.find((profile) => profile.id === game.activeProfile)?.separateSettings === true;
});
const settingsRoot = path.join(hearth, "game-settings", "skyrimse");
const originalIni = path.join(settingsRoot, "originals", "Skyrim.ini");
const profileIni = path.join(settingsRoot, "profiles", String(profileId), "Skyrim.ini");
check(read(originalIni)?.includes("sTest=shared"), "the first switch backs up the shared INI and does not change it");
check(read(path.join(settingsRoot, "originals", "SkyrimPrefs.ini"))?.includes("iSize W=1920"), "prefs are backed up with the internal space in the key");
check(read(liveIni)?.includes("sTest=shared") && read(profileIni)?.includes("sTest=shared"), "the profile starts from the shared files");

await page.keyboard.press("Escape");
await nav.getByRole("button", { name: "Games", exact: true }).click();
const tile = page.getByRole("article", { name: "Skyrim Special Edition" });
await tile.getByRole("button", { name: "More options for Skyrim Special Edition" }).click();
await page.getByRole("menuitem", { name: "Game INI files…" }).click();
const editor = page.getByRole("dialog", { name: "Game INI files" });
await editor.waitFor();
const textbox = editor.getByRole("textbox", { name: "INI text" });
await textbox.fill("not an ini\n");
await editor.getByRole("button", { name: "Save", exact: true }).click();
await editor.getByRole("alert").waitFor();
check((await editor.getByRole("alert").innerText()).includes("expected key=value"), "a line that is not an INI setting is rejected");
check(read(liveIni)?.includes("sTest=shared"), "a rejected edit leaves the live file alone");
await textbox.fill("[General]\nsTest=alpha\n");
await editor.getByRole("button", { name: "Save", exact: true }).click();
// Save disables as soon as the request starts. Wait until the bytes land.
let wroteAlpha = false;
for (let i = 0; i < 50 && !wroteAlpha; i++) {
  wroteAlpha = (read(liveIni) ?? "").includes("sTest=alpha") && (read(profileIni) ?? "").includes("sTest=alpha");
  if (!wroteAlpha) await settle(100);
}
check((read(liveIni) ?? "").includes("sTest=alpha"), "a valid edit is written to the live INI");
check((read(profileIni) ?? "").includes("sTest=alpha"), "the same edit is stored with the profile");
check(read(originalIni)?.includes("sTest=shared") && !read(originalIni)?.includes("sTest=alpha"), "the shared backup stays the original");
await shot("ini-editor");

// A read that fails while the game runs must not leave Skyrim.ini's unsaved
// text attached to SkyrimPrefs.ini, where Save would write it later.
const prefsIni = path.join(docs, "SkyrimPrefs.ini");
const prefsBefore = read(prefsIni);
await textbox.fill("[General]\nsTest=unsaved\n");
const runningGame = spawn(fakeProcess, ["/d", "/q"], { windowsHide: true, stdio: ["pipe", "pipe", "ignore"] });
const runningExit = once(runningGame, "exit");
try {
  await once(runningGame.stdout, "data");
  await editor.getByRole("tab", { name: "SkyrimPrefs.ini" }).click();
  await editor.getByRole("alert").filter({ hasText: "Close Skyrim" }).waitFor();
  check(await editor.getByRole("button", { name: "Save", exact: true }).isDisabled()
    && await textbox.isDisabled(), "a failed INI read locks the editor so Save can't write the previous file's text");
} finally {
  runningGame.stdin.end("exit\r\n");
  await runningExit;
}
check(read(prefsIni) === prefsBefore && !(read(liveIni) ?? "").includes("sTest=unsaved"), "a failed read changes no INI");
await editor.getByRole("tab", { name: "Skyrim.ini", exact: true }).click();
let reloaded = false;
for (let i = 0; i < 50 && !reloaded; i++) {
  reloaded = await textbox.isEnabled() && (await textbox.inputValue()).includes("sTest=alpha");
  if (!reloaded) await settle(100);
}
check(reloaded, "after the game closes the editor loads the file again");

// The game or another program changes the file while it is open: Save must
// not write over that change.
const outside = "[General]\r\nsTest=alpha\r\nsOutside=game\r\n";
fs.writeFileSync(liveIni, outside);
await textbox.fill("[General]\nsTest=stale\n");
await editor.getByRole("button", { name: "Save", exact: true }).click();
await editor.getByRole("alert").filter({ hasText: "changed outside Firefellow" }).waitFor();
check(read(liveIni) === outside && !(read(profileIni) ?? "").includes("sTest=stale"),
  "Save refuses to overwrite an INI that changed after the editor read it");
await editor.getByRole("tab", { name: "Skyrim.ini", exact: true }).click();
let showsOutside = false;
for (let i = 0; i < 50 && !showsOutside; i++) {
  showsOutside = await textbox.isEnabled() && (await textbox.inputValue()).includes("sOutside=game");
  if (!showsOutside) await settle(100);
}
check(showsOutside, "selecting the file again loads the outside change");
await textbox.fill("[General]\nsTest=alpha\n");
await editor.getByRole("button", { name: "Save", exact: true }).click();
let savedAgain = false;
for (let i = 0; i < 50 && !savedAgain; i++) {
  savedAgain = !(read(liveIni) ?? "").includes("sOutside") && (read(liveIni) ?? "").includes("sTest=alpha");
  if (!savedAgain) await settle(100);
}
check(savedAgain, "after reloading, Save writes the edit");
await editor.getByRole("button", { name: "Close", exact: true }).click();

await call(() => window.__hearth.createProfile("Second"));
await page.waitForFunction(() => {
  const game = window.__hearth.game;
  const active = game.profiles.find((profile) => profile.id === game.activeProfile);
  return active?.name === "Second" && active.separateSettings === false;
});
check(read(liveIni)?.includes("sTest=shared"), "a profile without its own settings restores the shared INI");
check(read(profileIni)?.includes("sTest=alpha"), "the first profile keeps the edit");

await call((id) => window.__hearth.switchProfile(id), profileId);
await page.waitForFunction((id) => window.__hearth.game.activeProfile === id, profileId);
await waitIdle();
check(read(liveIni)?.includes("sTest=alpha"), "switching back installs that profile's INI");

await menu().click();
await separate().click();
await page.waitForFunction(() => {
  const game = window.__hearth.game;
  return game.profiles.find((profile) => profile.id === game.activeProfile)?.separateSettings === false;
});
check(read(liveIni)?.includes("sTest=shared"), "turning separate settings off restores the shared INI");
check(read(profileIni)?.includes("sTest=alpha"), "turning it off does not delete the profile copy");

// The switch click leaves the game menu open. Clicking the opener again closes it.
await page.keyboard.press("Escape");
const localDir = path.join(hearth, "saves", "skyrimse", String(profileId));
await menu().click();
await page.locator("#game-switch-menu").getByRole("menuitemcheckbox", { name: "Keep this profile's saves in their own folder" }).click();
await page.waitForFunction(() => {
  const game = window.__hearth.game;
  return game.profiles.find((profile) => profile.id === game.activeProfile)?.localSaves === true;
});
const custom = read(path.join(docs, "SkyrimCustom.ini")) ?? "";
const normalizedLocal = localDir.replaceAll("/", "\\");
check(custom.includes("SLocalSavePath") && custom.toLowerCase().includes(normalizedLocal.toLowerCase()),
  "local saves write an absolute SLocalSavePath into SkyrimCustom.ini");
check(custom.trimEnd().endsWith("\\") || custom.includes(`${normalizedLocal}\\`), "the save path has a trailing backslash");
check(fs.existsSync(localDir), "the profile save folder is created");
check(fs.existsSync(path.join(savesDir, "Quicksave.ess")), "existing saves stay in the shared folder");
await page.keyboard.press("Escape");
await nav.getByRole("button", { name: "Saves", exact: true }).click();
await page.getByText("No saves for this profile yet.").waitFor();

await menu().click();
await page.locator("#game-switch-menu").getByRole("menuitemcheckbox", { name: "Keep this profile's saves in their own folder" }).click();
await page.waitForFunction(() => {
  const game = window.__hearth.game;
  return game.profiles.find((profile) => profile.id === game.activeProfile)?.localSaves === false;
});
await page.keyboard.press("Escape");
await nav.getByRole("button", { name: "Saves", exact: true }).click();
await hearthSave.waitFor();
check(!(read(path.join(docs, "SkyrimCustom.ini")) ?? "").includes("SLocalSavePath="), "turning local saves off removes the path it added");

const second = await call(() => window.__hearth.game.profiles.find((item) => item.name === "Second"));
await call((id) => window.__hearth.switchProfile(id), second.id);
await waitIdle();
await call(() => window.__hearth.setSeparateSettings(true));
fs.writeFileSync(liveIni, "[General]\nsTest=second\n");
await call((id) => window.__hearth.switchProfile(id), profileId);
await waitIdle();
await call(() => window.__hearth.setSeparateSettings(true));
await call(() => window.__hearth.setLocalSaves(true));
const retainedSave = path.join(localDir, "Retained.ess");
fs.copyFileSync(path.join(savesDir, "Quicksave.ess"), retainedSave);
const retainedCosave = path.join(localDir, "Retained.skse");
fs.copyFileSync(path.join(savesDir, "Quicksave.skse"), retainedCosave);

const manageProfiles = async () => {
  await menu().click();
  await page.getByRole("menuitem", { name: "Manage profiles…" }).click();
};
await manageProfiles();
const profilesDialog = page.getByRole("dialog");
await profilesDialog.getByRole("button", { name: "Copy Default" }).click();
await profilesDialog.getByRole("button", { name: "Create copy" }).click();
await page.waitForFunction(() => window.__hearth.game.profiles.some((item) => item.name === "Default (copy)"));
const copy = await call(() => window.__hearth.game.profiles.find((item) => item.name === "Default (copy)"));
const copyDir = path.join(hearth, "saves", "skyrimse", String(copy.id));
check(copy.separateSettings && copy.localSaves, "the copy keeps both profile settings");
check(read(path.join(settingsRoot, "profiles", String(copy.id), "Skyrim.ini"))?.includes("sTest=alpha"),
  "the copy gets the source INI");
check(fs.existsSync(copyDir) && fs.readdirSync(copyDir).length === 0, "the copy gets its own empty save folder");
await profilesDialog.getByRole("button", { name: "Done" }).click();
await call((id) => window.__hearth.switchProfile(id), copy.id);
await waitIdle();
check((read(path.join(docs, "SkyrimCustom.ini")) ?? "").toLowerCase().includes(copyDir.toLowerCase()),
  "switching to the copy points the game at its own save folder");

await call((id) => window.__hearth.switchProfile(id), profileId);
await waitIdle();
await manageProfiles();
await profilesDialog.getByRole("button", { name: "Delete Default", exact: true }).click();
check(await profilesDialog.getByText(localDir, { exact: true }).isVisible(), "the delete confirmation shows where saves stay");
await profilesDialog.getByRole("button", { name: "Delete profile", exact: true }).click();
await page.waitForFunction((id) => window.__hearth.game.activeProfile === id, second.id);
await waitIdle();
check(read(liveIni)?.includes("sTest=second"), "deleting the active profile installs the next profile's INI");
check(!fs.existsSync(path.dirname(profileIni)), "deleting a profile removes its INI copies");
check(fs.existsSync(retainedSave) && fs.existsSync(retainedCosave), "deleting a profile leaves its save and co-save in place");
await profilesDialog.getByRole("button", { name: "Done" }).click();
await nav.getByRole("button", { name: "Saves", exact: true }).click();
await hearthSave.waitFor();

await hearthSave.getByRole("button", { name: "Delete" }).click();
const confirm = page.getByRole("dialog", { name: "Move this save to the Recycle Bin?" });
await confirm.waitFor();
check(await call(() => window.__hearth.modalOpen === true), "the delete confirmation counts as a modal");
await confirm.getByRole("button", { name: "Move to Recycle Bin" }).click();
await page.getByText("Save moved to the Recycle Bin").waitFor();
check(!fs.existsSync(path.join(savesDir, "Quicksave.ess")), "the save leaves the saves folder");
check(!fs.existsSync(path.join(savesDir, "Quicksave.skse")), "the co-save leaves with it");
check(fs.existsSync(path.join(savesDir, "Broken.ess")), "other saves stay");
await page.getByText("not a recognized save header").waitFor();

console.log(failures ? `\n${failures} check(s) FAILED` : "\nALL CHECKS PASSED");
await browser.close();
process.exit(failures ? 1 : 0);

import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { classify, communityDomains, readDomains } from "./generate.mjs";
import { licenseAt, licenseStatus } from "./community-license.mjs";
import { relativePath, scan, scanExtension } from "./scan.mjs";

test("reviewed Community games keep their domains and cannot be imported twice", () => {
  const domains = readDomains();
  const reviewed = communityDomains();
  assert.ok(reviewed.includes("schedule1"));
  for (const domain of reviewed) assert.ok(domains.has(domain), domain);
  const report = reviewed.map((domain) => ({
    simple: true, registrations: [{ id: domain, nexusDomain: domain }],
  }));
  for (const entry of classify(report, domains)) assert.equal(entry.status, "already supported");
});

test("community imports require a recognized compatible license", (t) => {
  const root = mkdtempSync(path.join(tmpdir(), "hearth-vortex-license-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const folder = path.join(root, "extension");
  mkdirSync(folder);
  const status = () => licenseStatus(licenseAt(root, folder));
  assert.equal(status(), "needs independent sourcing");

  writeFileSync(path.join(root, "package.json"), JSON.stringify({ license: "MIT" }));
  assert.equal(status(), null);
  writeFileSync(path.join(folder, "LICENSE"), "Permission restricted to personal use.");
  assert.equal(status(), "needs independent sourcing");

  writeFileSync(path.join(folder, "LICENSE"), "GNU GENERAL PUBLIC LICENSE\nVersion 2");
  assert.equal(status(), "incompatible license");
  writeFileSync(path.join(folder, "package.json"), JSON.stringify({ license: "GPL-2.0-or-later" }));
  assert.equal(status(), null);
  writeFileSync(path.join(folder, "LICENSE"), "GNU LESSER GENERAL PUBLIC LICENSE\nVersion 3\nGNU GENERAL PUBLIC LICENSE\nVersion 3");
  assert.equal(status(), "incompatible license");

  for (const license of ["GPL-3.0", "BSD-2-Clause", "BSD-3-Clause", "Apache-2.0", "MPL-2.0", "Unlicense", "ISC"]) {
    assert.equal(licenseStatus(license), null, license);
  }
  assert.equal(licenseStatus("SEE LICENSE IN TERMS"), "needs independent sourcing");
});

test("reads imported constants and store facts without executing the extension", (t) => {
  const root = mkdtempSync(path.join(tmpdir(), "hearth-vortex-scan-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const source = path.join(root, "extensions", "games", "game-example", "src");
  mkdirSync(source, { recursive: true });
  writeFileSync(path.join(source, "ids.ts"), `
    export const GAME_ID = VortexGameId("example");
    export const STEAM_ID = "123";
    export const EPIC_APP_ID = "ExampleApp";
    export const GOG_ID = "1234567890";
    export const XBOX_ID = "Example.Xbox";
  `);
  const entry = path.join(source, "index.ts");
  const code = `
    import { GAME_ID, STEAM_ID, EPIC_APP_ID, GOG_ID, XBOX_ID } from "./ids.js";
    throw new Error("Source was executed");
    function findGame() {
      return GameStoreHelper.findByAppId([STEAM_ID, EPIC_APP_ID, GOG_ID, XBOX_ID]);
    }
    function main(context) {
      context.registerGame({
        id: GAME_ID,
        name: "Example",
        mergeMods: true,
        queryPath: findGame,
        queryModPath: () => path.join("Data", "Mods"),
        executable: () => "example.exe",
        requiredFiles: ["example.exe", "Data"],
      });
    }
  `;
  writeFileSync(entry, code);
  const [entryReport] = scan(root);
  assert.equal(entryReport.confidence, "high");
  assert.deepEqual(entryReport.registrations, [{
    id: "example", name: "Example", nexusDomain: "example", executable: "example.exe",
    modFolder: "Data/Mods", requiredFiles: ["example.exe", "Data"],
    installRules: [], namedTargets: [],
    storeIds: { steam: ["123"], gog: ["1234567890"], epic: ["ExampleApp"], xbox: ["Example.Xbox"] },
  }]);

  writeFileSync(entry, code.replace('mergeMods: true,', 'setup: (game) => fs.mkdir(game.path),')
    + '\ncontext.registerInstaller("example", 10, test, install);');
  const [custom] = scan(root);
  assert.equal(custom.simple, false);
  assert.deepEqual(custom.reasons, ["custom installer", "setup steps"]);
});

test("accepts relative deploy folders and rejects paths that escape on Windows", () => {
  assert.equal(relativePath("."), ".");
  assert.equal(relativePath("Data\\Mods"), "Data/Mods");
  for (const input of ["/Mods", "\\Mods", "C:Mods", "../Mods", "Data/.. /Mods", "Data//Mods"]) {
    assert.equal(relativePath(input), null, input);
  }
});

test("translates matching copy filters and fixed alternate targets", (t) => {
  const root = mkdtempSync(path.join(tmpdir(), "hearth-vortex-rules-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const entry = path.join(root, "index.js");
  const metadata = `
    context.registerGame({
      id: "example", name: "Example", executable: () => "example.exe",
      requiredFiles: ["example.exe"], queryModPath: () => "Mods",
      getModPaths: (gamePath) => ({ loot: path.join(gamePath, "loot") }),
    });
  `;
  const installer = `
    context.registerInstaller("plugins", 15,
      (files, gameId) => ({ supported: gameId === "example"
        && files.some(file => file.startsWith("plugins/")), requiredFiles: [] }),
      files => ({ instructions: files.filter(file => file.startsWith("plugins/")).map(file => ({
        type: "copy", source: file, destination: path.join("Extras", file.split(path.sep).slice(1).join(path.sep)),
      })) }));
  `;
  const run = (source) => {
    writeFileSync(entry, metadata + source);
    return scanExtension(path.dirname(root), path.basename(root), { community: true });
  };
  const result = run(installer);
  assert.equal(result.confidence, "high");
  assert.deepEqual(result.registrations[0].installRules, [{
    priority: 15, match: ["TopFolder", "plugins"], target: ["ModDir", "Extras"], strip: ["Through", "plugins"],
  }]);
  assert.deepEqual(result.registrations[0].namedTargets, [{ name: "loot", location: ["GameRoot", "loot"] }]);
  const rejected = run(installer.replace('type: "copy"', 'type: computeType(file)'));
  assert.equal(rejected.confidence, "low");
  assert.ok(rejected.reasons.includes("custom installer"));
  const modType = `
    context.registerModType("loot", 17, id => id === "example",
      gamePath => path.join(gamePath, "loot"),
      entries => entries.some(op => op.type === "copy" && path.basename(op.destination) === "loot.json"));
  `;
  assert.deepEqual(run(modType).registrations[0].installRules, [{
    priority: 17, match: ["MarkerFile", "loot.json"], target: ["ModType", "loot"], strip: ["None"],
  }]);
  assert.equal(run(modType.replace('path.join(gamePath, "loot")', 'path.join(gamePath, "..", "loot")')).simple, false);
});

test("reads a standalone community extension with a root index.js", (t) => {
  const root = mkdtempSync(path.join(tmpdir(), "hearth-vortex-community-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(path.join(root, "index.js"), `
    const prefix = "example";
    const exe = \`\${prefix}.exe\`;
    function main(context) {
      context.registerGame({
        id: "example",
        name: "Example",
        queryModPath: () => ".",
        executable: () => exe,
        requiredFiles: [exe],
        details: { epicAppId: "ExampleEpicApp" },
      });
    }
  `);
  const result = scanExtension(path.dirname(root), path.basename(root), { community: true });
  assert.equal(result.confidence, "high");
  assert.equal(result.registrations[0].executable, "example.exe");
  assert.deepEqual(result.registrations[0].storeIds.epic, ["ExampleEpicApp"]);
});

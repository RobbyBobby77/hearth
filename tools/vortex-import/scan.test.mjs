import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { relativePath, scan, scanExtension } from "./scan.mjs";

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

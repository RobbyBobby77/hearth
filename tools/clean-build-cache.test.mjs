// node --test tools/clean-build-cache.test.mjs
// Runs the cleanup script on a sandbox of fake build folders and a throwaway
// git repository with linked worktrees. Nothing outside the sandbox is used.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  existsSync, lutimesSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("./clean-build-cache.ps1", import.meta.url));
const TAG = "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo.\n";
const TEN_DAYS_AGO = new Date(Date.now() - 10 * 24 * 60 * 60 * 1000);
const notWindows = process.platform !== "win32" && "the cleanup script is for Windows";

function filled(dir, files = {}) {
  for (const [name, text] of Object.entries({ "debug/deps/hearth_core.rlib": "x", ...files })) {
    mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
    writeFileSync(path.join(dir, name), text);
  }
  return dir;
}
const cargo = (dir, tag = TAG) => filled(dir, { "CACHEDIR.TAG": tag });

// Every entry last written ten days ago.
function makeOld(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) makeOld(full);
    else utimesSync(full, TEN_DAYS_AGO, TEN_DAYS_AGO);
  }
  utimesSync(dir, TEN_DAYS_AGO, TEN_DAYS_AGO);
  return dir;
}

function sandbox(t) {
  // The long name: Windows temp can be an 8.3 short path, which the script would print differently.
  const root = realpathSync.native(mkdtempSync(path.join(tmpdir(), "hearth-clean-test-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^GIT_/i.test(name)));
  writeFileSync(path.join(root, "gitconfig"), "");
  Object.assign(env, {
    GIT_CONFIG_GLOBAL: path.join(root, "gitconfig"),
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CEILING_DIRECTORIES: root,
    GIT_AUTHOR_NAME: "Casey Quinn",
    GIT_AUTHOR_EMAIL: "casey@example.com",
    GIT_COMMITTER_NAME: "Casey Quinn",
    GIT_COMMITTER_EMAIL: "casey@example.com",
  });
  // Real checkouts have spaces in their paths, as in "New mod manager".
  const folders = { local: path.join(root, "local"), temp: path.join(root, "temp"), repo: path.join(root, "my project") };
  for (const dir of Object.values(folders)) mkdirSync(dir);
  return { root, env, folders, build: path.join(folders.local, "hearth-build") };
}

function git(env, ...args) {
  const result = spawnSync("git", args, { env, encoding: "utf8" });
  assert.equal(result.status, 0, `git ${args.join(" ")}: ${result.stderr}`);
}

function clean({ env, folders }, ...extra) {
  const result = spawnSync("powershell.exe", [
    "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", SCRIPT,
    "-LocalAppData", folders.local, "-TempPath", folders.temp, "-Repo", folders.repo, ...extra,
  ], { env, encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stderr, "");
  return result.stdout;
}

const key = (dir) => path.resolve(dir).toLowerCase();
const listed = (output) => [...output.matchAll(/^would remove (.+?)  \(last used /gm)].map((m) => key(m[1])).sort();

test("removes stale Cargo build folders and test leftovers, and nothing else", { skip: notWindows }, (t) => {
  const box = sandbox(t);
  const { env, folders, build } = box;
  const worktrees = path.join(box.root, "t3 worktrees");
  mkdirSync(build, { recursive: true });
  mkdirSync(worktrees);
  git(env, "-C", folders.repo, "init", "-q");
  git(env, "-C", folders.repo, "commit", "-q", "--allow-empty", "-m", "start");
  const checkouts = [path.join(build, "release-worktree"), ...["t3-old", "t3-busy", "t3-untagged"].map((name) => path.join(worktrees, name))];
  for (const checkout of checkouts) git(env, "-C", folders.repo, "worktree", "add", "-q", "--detach", checkout);

  const removed = [
    makeOld(cargo(path.join(build, "gx-themes-target"))),
    // Found through hearth-build and through git, listed once.
    makeOld(cargo(path.join(build, "release-worktree", "target"))),
    makeOld(cargo(path.join(worktrees, "t3-old", "target"))),
    makeOld(filled(path.join(build, "e2e-sandbox-4242"))),
    makeOld(filled(path.join(folders.local, "app.hearth.modmanager.e2e-4242"))),
    makeOld(filled(path.join(folders.temp, "hearth-7zip-0123456789abcdef0123456789abcdef"))),
  ];
  const outside = makeOld(cargo(path.join(box.root, "elsewhere-target")));
  const link = path.join(build, "linked-target");
  symlinkSync(outside, link, "junction");
  lutimesSync(link, TEN_DAYS_AGO, TEN_DAYS_AGO);
  const kept = [
    makeOld(cargo(path.join(build, "target"))), // the project folder's shared build folder
    makeOld(cargo(path.join(folders.repo, "target"))), // the project folder's own
    cargo(path.join(build, "busy-target")), // written just now
    cargo(path.join(worktrees, "t3-busy", "target")),
    makeOld(filled(path.join(worktrees, "t3-untagged", "target"))),
    makeOld(cargo(path.join(build, "notes-target"), "Notes, not a cache\n")),
    makeOld(cargo(path.join(build, "linux-test", "target"))),
    makeOld(cargo(path.join(build, "releases", "target"))),
    link,
    outside,
  ];

  const preview = clean(box, "-WhatIf");
  assert.deepEqual(listed(preview), removed.map(key).sort());
  assert.match(preview, new RegExp(`^${removed.length} folder\\(s\\) would be removed\\.`, "m"));
  for (const dir of [...removed, ...kept]) assert.ok(existsSync(dir), `-WhatIf removed ${dir}`);

  const run = clean(box);
  assert.match(run, new RegExp(`^Removed ${removed.length} folder\\(s\\)`, "m"));
  for (const dir of removed) assert.equal(existsSync(dir), false, `${dir} should be gone`);
  for (const dir of kept) assert.ok(existsSync(dir), `${dir} should be kept`);
  for (const checkout of [folders.repo, ...checkouts]) assert.ok(existsSync(path.join(checkout, ".git")), `${checkout} should be kept`);
  assert.ok(existsSync(path.join(outside, "debug", "deps", "hearth_core.rlib")), "the junction's target should be untouched");
});

test("still cleans hearth-build when the project folder isn't a git checkout", { skip: notWindows }, (t) => {
  const box = sandbox(t);
  const stale = makeOld(cargo(path.join(box.build, "gx-old-target")));
  assert.deepEqual(listed(clean(box, "-WhatIf")), [key(stale)]);
});

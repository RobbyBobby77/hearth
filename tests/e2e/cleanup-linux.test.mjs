import assert from "node:assert/strict";
import { access, mkdir, mkdtemp, rm, rmdir, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { cleanupLinuxFixture } from "./cleanup-linux.mjs";

async function sandbox(t) {
  const root = await mkdtemp(join(tmpdir(), "hearth-portal-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, "runtime", "doc"), { recursive: true });
  return root;
}

const busy = () => Object.assign(new Error("mounted"), { code: "EBUSY" });

test("cleanup waits for the portal before removing the sandbox", async t => {
  const root = await sandbox(t);
  let attempts = 0;
  await cleanupLinuxFixture(root, async path => {
    assert.equal(path, join(root, "runtime", "doc"));
    if (++attempts === 1) throw busy();
    await rmdir(path);
  }, () => access(root));
  assert.equal(attempts, 2);
  await assert.rejects(access(root), { code: "ENOENT" });
});

test("a persistent mount or unexpected directory contents stop cleanup", async t => {
  const root = await sandbox(t);
  const file = join(root, "runtime", "doc", "untouched");
  await writeFile(file, "fixture");
  await assert.rejects(cleanupLinuxFixture(root, () => { throw busy(); }, async () => {}), { code: "EBUSY" });
  await assert.rejects(cleanupLinuxFixture(root), { code: "ENOTEMPTY" });
  await access(file);
});

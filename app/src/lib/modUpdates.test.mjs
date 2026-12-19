import assert from "node:assert/strict";
import test from "node:test";
import { earlierUpdateAttempts, updateDetail, updateProgress, updateSummary } from "./modUpdates.ts";

const updated = {
  status: "updated", previousVersion: "1.0", version: "1.1", previousFileId: 41, fileId: 42, enabled: true,
};

test("a bulk summary accounts for every outcome without calling failures updated", () => {
  const items = [updated, { status: "downloadFailed" }, { status: "installFailed" }, { status: "cancelled" }, { status: "skipped" }];
  assert.deepEqual(updateSummary({ items }), { kind: "error", text: "1 mod updated · 2 failed · 1 cancelled · 1 skipped" });
  assert.deepEqual(updateSummary({ items: [updated, updated] }), { kind: "ok", text: "2 mods updated" });
  assert.deepEqual(updateSummary({ items: [{ status: "cancelled" }] }), { kind: "info", text: "1 cancelled" });
});

test("only installed updates show a version change and disabled mods stay labelled", () => {
  assert.equal(updateDetail(updated), "1.0 → 1.1");
  assert.equal(updateDetail({ ...updated, enabled: false }), "1.0 → 1.1 · Kept disabled");
  for (const status of ["cancelled", "skipped", "downloadFailed", "installFailed"]) {
    assert.doesNotMatch(updateDetail({ ...updated, status }), /→|1\.1/);
  }
});

test("file numbers explain updates when the author reuses or omits version labels", () => {
  assert.equal(updateDetail({ ...updated, version: " 1.0 " }), "Version 1.0 · Nexus file 41 → 42");
  assert.equal(updateDetail({ ...updated, version: null }), "Nexus file 41 → 42");
  assert.equal(updateDetail({ ...updated, previousVersion: "" }), "Version 1.1 · Nexus file 41 → 42");
});

test("a specific failure replaces generic advice in the current session", () => {
  const item = { status: "installFailed" };
  assert.equal(updateDetail(item, "The archive is empty."), "Installation failed. The archive is empty.");
  assert.match(updateDetail(item), /Review the mod/);
});

test("a later successful transfer clears only earlier attempts at the same update for the same game", () => {
  const attempt = {
    state: "failed", modUpdate: true, installed: false, game: "Skyrim Special Edition",
    nexus: { domain: "skyrimspecialedition", modId: 4444, fileId: 42 },
  };
  const rows = [
    { ...attempt, id: 9, state: "completed", installed: true },
    { ...attempt, id: 10 },
    { ...attempt, id: 1 },
    { ...attempt, id: 2, state: "completed" },
    { ...attempt, id: 3, game: "Skyrim VR" },
    { ...attempt, id: 4, nexus: { ...attempt.nexus, fileId: 43 } },
    { ...attempt, id: 5, state: "paused" },
    { ...attempt, id: 6, modUpdate: false },
    { ...attempt, id: 7, state: "cancelled" },
    { ...attempt, id: 8, nexus: null },
  ];
  assert.deepEqual(earlierUpdateAttempts(rows), new Set([1, 2]));
  assert.equal(earlierUpdateAttempts(rows.slice(1)).size, 0);
});

test("progress distinguishes browser and installer choices from a running install", () => {
  const stage = (stage) => updateProgress({ index: 2, count: 4, stage });
  assert.equal(stage("waiting"), "Waiting for a Nexus download · 2 of 4");
  assert.equal(updateProgress({ index: 2, count: 4, stage: "downloading" }, true), "Download paused · 2 of 4");
  assert.equal(stage("installing"), "Installing · 2 of 4");
  assert.equal(stage("choosing"), "Waiting for installer choices · 2 of 4");
  assert.equal(stage("limited"), "Waiting for the Nexus Mods request limit · 2 of 4");
});

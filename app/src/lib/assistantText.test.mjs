import assert from "node:assert/strict";
import test from "node:test";
import { draftText, nexusSearch, spans, textBlocks } from "./assistantText.ts";

const text = (value, extra = {}) => ({ kind: "text", text: value, ...extra });

test("buttons keep their names, even when a warning id holds a bar", () => {
  assert.deepEqual(spans("Open [[mod:3|SkyUI]] and read [[issue:missing-master|3|SkyUI.esp|Missing master]]."), [
    text("Open "),
    { kind: "mod", id: 3, label: "SkyUI" },
    text(" and read "),
    { kind: "issue", id: "missing-master|3|SkyUI.esp", label: "Missing master" },
    text("."),
  ]);
  assert.deepEqual(spans("[[search:address library|Find Address Library]]"), [
    { kind: "search", words: "address library", label: "Find Address Library" },
  ]);
});

test("anything that isn't a button stays readable text", () => {
  for (const odd of ["[[mod:x|Bad]]", "[[mod:3]]", "[[mod:3|]]", "[[run:calc|Go]]", "[[mod:-1|No]]", "[[issue:|x]]", "a [[b", "[[]]"]) {
    assert.deepEqual(spans(odd), [text(odd)], odd);
  }
});

test("bold and code work around buttons, and stray marks are left alone", () => {
  assert.deepEqual(spans("**Start with [[mod:3|SkyUI]] first**, then `Data`."), [
    text("Start with ", { bold: true }),
    { kind: "mod", id: 3, label: "SkyUI" },
    text(" first", { bold: true }),
    text(", then "),
    text("Data", { code: true }),
    text("."),
  ]);
  assert.deepEqual(spans("2 ** 3 and a ` tick"), [text("2 ** 3 and a ` tick")]);
  assert.deepEqual(spans("<img src=x onerror=alert(1)>"), [text("<img src=x onerror=alert(1)>")]);
});

test("steps become one list, even with blank lines or notes between them", () => {
  assert.deepEqual(textBlocks("Try this:\n\n1. Open it.\n   It takes a moment.\n\n2. Press **Play**.\n\nThen tell me."), [
    { kind: "paragraph", spans: [text("Try this:")] },
    {
      kind: "list", ordered: true, start: 1,
      items: [[text("Open it.\nIt takes a moment.")], [text("Press "), text("Play", { bold: true }), text(".")]],
    },
    { kind: "paragraph", spans: [text("Then tell me.")] },
  ]);
});

test("numbering goes on after a list inside it", () => {
  const blocks = textBlocks("1. First\n   - a detail\n2. Second");
  assert.deepEqual(blocks.map((block) => [block.ordered, block.start, block.items.length]), [[true, 1, 1], [false, 1, 1], [true, 2, 1]]);
});

test("headings, code and Windows line endings are understood", () => {
  assert.deepEqual(textBlocks("## Why\r\nBecause.\r\n```\nMods/\n  a.dll\n```"), [
    { kind: "heading", spans: [text("Why")] },
    { kind: "paragraph", spans: [text("Because.")] },
    { kind: "code", text: "Mods/\n  a.dll" },
  ]);
  assert.deepEqual(textBlocks("```\nstill coming"), [{ kind: "code", text: "still coming" }]);
  assert.deepEqual(textBlocks(""), []);
});

test("half a button never shows while an answer comes in", () => {
  assert.equal(draftText("Open [[mod:3|Sky"), "Open ");
  assert.equal(draftText("Open ["), "Open ");
  assert.equal(draftText("Open [[mod:3|SkyUI]] now"), "Open [[mod:3|SkyUI]] now");
});

test("a search only ever opens Nexus Mods", () => {
  assert.equal(nexusSearch("ui & maps?x=1"), "https://www.nexusmods.com/search?keyword=ui%20%26%20maps%3Fx%3D1");
});

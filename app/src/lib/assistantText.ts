// Turns what the assistant writes into pieces the chat can draw. A model wrote
// this text, so nothing in it ever becomes HTML or a web link.

export type Span =
  | { kind: "text"; text: string; bold?: boolean; code?: boolean }
  | { kind: "mod"; id: number; label: string }
  | { kind: "issue"; id: string; label: string }
  | { kind: "search"; words: string; label: string };

export type TextBlock =
  | { kind: "paragraph"; spans: Span[] }
  | { kind: "heading"; spans: Span[] }
  | { kind: "code"; text: string }
  | { kind: "list"; ordered: boolean; start: number; items: Span[][] };

/** Paragraphs, headings, lists and code. Anything else stays plain text. */
export function textBlocks(text: string): TextBlock[] {
  const blocks: TextBlock[] = [];
  let paragraph: string[] = [];
  let list = null as { ordered: boolean; start: number; items: string[] } | null;
  let code = null as string[] | null;
  const endParagraph = () => {
    if (paragraph.length) blocks.push({ kind: "paragraph", spans: spans(paragraph.join("\n")) });
    paragraph = [];
  };
  const endList = () => {
    if (list) blocks.push({ kind: "list", ordered: list.ordered, start: list.start, items: list.items.map(spans) });
    list = null;
  };
  const endCode = () => {
    if (code?.length) blocks.push({ kind: "code", text: code.join("\n") });
    code = null;
  };
  for (const line of text.replace(/\r\n?/g, "\n").split("\n")) {
    if (/^\s*```/.test(line)) {
      if (code) endCode();
      else {
        endParagraph();
        endList();
        code = [];
      }
      continue;
    }
    if (code) {
      code.push(line);
      continue;
    }
    if (!line.trim()) {
      endParagraph();
      continue;
    }
    const heading = /^#{1,6}\s+(.+)$/.exec(line);
    if (heading) {
      endParagraph();
      endList();
      blocks.push({ kind: "heading", spans: spans(heading[1]) });
      continue;
    }
    const item = /^\s*(?:[-*•]|(\d{1,3})[.)])\s+(.+)$/.exec(line);
    if (item) {
      endParagraph();
      const ordered = item[1] !== undefined;
      if (list?.ordered !== ordered) endList();
      list ??= { ordered, start: Number(item[1] ?? 1), items: [] };
      list.items.push(item[2]);
      continue;
    }
    // An indented line belongs to the list item above it.
    if (list && !paragraph.length && /^\s{2,}/.test(line)) {
      list.items[list.items.length - 1] += `\n${line.trim()}`;
      continue;
    }
    endList();
    paragraph.push(line);
  }
  endCode();
  endParagraph();
  endList();
  return blocks;
}

/** Splits a line into words and the buttons Hearth knows how to draw. */
export function spans(text: string): Span[] {
  const out: Span[] = [];
  let plain = "";
  let bold = false;
  const flush = () => {
    if (plain) out.push(bold ? { kind: "text", text: plain, bold } : { kind: "text", text: plain });
    plain = "";
  };
  let at = 0;
  while (at < text.length) {
    if (text.startsWith("[[", at)) {
      const end = text.indexOf("]]", at + 2);
      const button = end < 0 ? null : parseButton(text.slice(at + 2, end));
      if (button) {
        flush();
        out.push(button);
        at = end + 2;
        continue;
      }
    } else if (text.startsWith("**", at) && (bold || text.indexOf("**", at + 2) > at + 2)) {
      flush();
      bold = !bold;
      at += 2;
      continue;
    } else if (text[at] === "`") {
      const end = text.indexOf("`", at + 1);
      if (end > at + 1) {
        flush();
        out.push({ kind: "text", text: text.slice(at + 1, end), code: true });
        at = end + 1;
        continue;
      }
    }
    plain += text[at++];
  }
  flush();
  return out;
}

/** `mod:3|SkyUI`. Warning ids can hold `|` themselves, so the label is after the last one. */
function parseButton(body: string): Span | null {
  const colon = body.indexOf(":");
  const bar = body.lastIndexOf("|");
  if (colon < 1 || bar <= colon + 1) return null;
  const kind = body.slice(0, colon);
  const value = body.slice(colon + 1, bar);
  const label = body.slice(bar + 1).trim();
  if (!label) return null;
  if (kind === "mod") {
    const id = Number(value);
    return Number.isInteger(id) && id > 0 ? { kind: "mod", id, label } : null;
  }
  if (kind === "issue") return { kind: "issue", id: value, label };
  if (kind === "search" && value.trim()) return { kind: "search", words: value.trim(), label };
  return null;
}

/** Hides a button that's still being written, so half of it never flashes by. */
export function draftText(text: string): string {
  const open = text.lastIndexOf("[[");
  return open > text.lastIndexOf("]]") ? text.slice(0, open) : text.endsWith("[") ? text.slice(0, -1) : text;
}

/** Nexus Mods' own search page for a few words. */
export function nexusSearch(words: string): string {
  return `https://www.nexusmods.com/search?keyword=${encodeURIComponent(words)}`;
}

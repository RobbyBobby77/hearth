import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { classify, readDomains, vortexRevision } from "./generate.mjs";
import { scan } from "./scan.mjs";

const [, , vortexRoot] = process.argv;
if (!vortexRoot) throw new Error("Usage: node tools/vortex-import/report.mjs <Vortex checkout>");
const report = classify(scan(vortexRoot), readDomains());
const revision = vortexRevision(vortexRoot);
const base = `https://github.com/Nexus-Mods/Vortex/tree/${revision}/extensions/games`;
const imported = report.filter(({ status }) => status === "imported");
const supported = report.filter(({ status }) => status === "already supported");
const pending = report.filter(({ status }) => status !== "imported" && status !== "already supported");

function list(entries, describe) {
  return entries.map((entry) => `- [${entry.extension}](${base}/${entry.extension}) — ${describe(entry)}`).join("\n");
}

const explain = ({ reasons, status }) => (status === "needs review" ? reasons : [status]).join(", ");
const groups = [
  ["Metadata, discovery or setup review", (entry) => entry.status !== "needs review" || entry.confidence === "medium"],
  ["Game-specific integration", (entry) => entry.confidence === "low" && !entry.reasons.includes("external extension stub")],
  ["External extension review", (entry) => entry.reasons.includes("external extension stub")],
];

const markdown = `# Vortex game import

Scanned ${report.length} bundled Vortex extensions at \`${revision}\`
under [GPL-3.0](https://github.com/Nexus-Mods/Vortex/blob/${revision}/LICENSE.md).
Imported ${imported.length} as Basic. Hearth already supports ${supported.length} of
the extensions' games. The remaining ${pending.length} extensions need the work
listed below. The discovery and setup group includes facts that need manual
confirmation. External stubs need review of the separate extension they point to.

Regenerate from the repository root with
\`node tools/vortex-import/report.mjs <Vortex-checkout>\`.

## Imported as Basic (${imported.length})

${list(imported, ({ registrations, reasons }) => `${registrations[0].name} (${reasons.join(", ")})`)}

## Already supported (${supported.length})

${list(supported, ({ registrations }) => registrations.map(({ name, id }) => name ?? id).join(", "))}

${groups.map(([heading, matches]) => {
  const entries = pending.filter(matches);
  return `## ${heading} (${entries.length})\n\n${list(entries, explain)}`;
}).join("\n\n")}
`;
const output = new URL("../../docs/vortex-import-report.md", import.meta.url);
const previous = existsSync(output) ? readFileSync(output, "utf8").replaceAll("\r\n", "\n") : "";
const community = previous.indexOf("\n## Community extensions\n");
writeFileSync(output, community < 0 ? markdown : markdown + previous.slice(community));

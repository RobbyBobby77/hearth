// All inputs are cached public metadata or public GitHub source checkouts.
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import path from "node:path";
import { licenseAt, licenseStatus } from "./community-license.mjs";
import { writeCredits } from "./credits.mjs";
import { communityDomains, renderRust, readDomains } from "./generate.mjs";
import { scanExtension } from "./scan.mjs";

const [, , cache, gamesFile, downloadsFile] = process.argv;
if (!cache || !gamesFile || process.argv.length > 5) {
  throw new Error("Usage: node tools/vortex-import/community.mjs <community-cache> <cached-games.json> [download-counts.json]");
}
const repoFile = (name) => new URL(`../../${name}`, import.meta.url);
const read = (file) => existsSync(file) ? readFileSync(file, "utf8").replace(/^\uFEFF/, "") : "";
const json = (file) => JSON.parse(read(file));
const catalog = json(gamesFile);
const games = new Map(catalog.map((game) => [String(game.id), game]));
const legacy = json(path.join(cache, "manifest.json")).extensions.filter((entry) => entry.type === "game");
const legacyIds = new Map(legacy.filter((entry) => entry.modId).map((entry) => [String(entry.modId), entry]));
const entries = json(path.join(cache, "v3.json")).data.extensions
  .filter((entry) => entry.type === "game")
  .sort((left, right) => Number(left.mod_id) - Number(right.mod_id));
const nexusPage = (entry) => `https://www.nexusmods.com/site/mods/${entry.mod_id}`;
const catalogNotes = new Map([
  ["2648", "A public Obenseuer project has a custom installer, launcher, and BepInEx setup, and its link to this catalog entry could not be verified"],
]);
const excludedCoralIslandExtension = "1120";
const excludedCoralIslandRepository = "rakibei/coral-island-vortexextension";
const independent = [{
  status: "independently sourced",
  description: "Carrier Command 2 retains Basic support for legacy loose-file overrides under `rom_0`. Steam Workshop and the game's current mod loader use a separate workflow.",
  notes: "See also the [CC2 Community Wiki](https://wiki.cc2-home.net/modding) for the current workflow.",
  evidence: [
    { label: "Steam configuration (app ID and Windows executable)", url: "https://steamdb.info/app/1489630/config/" },
    { label: "CC2 Mod Development Wiki (install layout and rom_0)", url: "https://github.com/cc2modteam/knowledgebase/wiki/Lua-Script-Debugging" },
    { label: "Legacy mod author's install instructions (loose-file overrides)", url: "https://www.nexusmods.com/carriercommand2/mods/3" },
    { label: "Nexus Mods game page (domain)", url: "https://www.nexusmods.com/games/carriercommand2" },
  ],
  registrations: [{
    id: "carriercommand2", nexusDomain: "carriercommand2", name: "Carrier Command 2",
    executable: "carrier_command.exe", requiredFiles: ["carrier_command.exe"], modFolder: "rom_0",
    storeIds: { steam: [1489630], gog: [], epic: [], xbox: [] }, installRules: [], namedTargets: [],
  }],
}, {
  status: "independently sourced",
  description: "Coral Island has Basic support for Steam on Windows. Hearth deploys pak mods to `ProjectCoral/Content/Paks/mods` and launches the game with `-fileopenlog`. Set the same launch option when starting the game from Steam.",
  evidence: [
    { label: "Steam configuration (app ID and Windows executable)", url: "https://steamdb.info/app/1158160/config/" },
    { label: "Steam Windows depot (shipping executable)", url: "https://steamdb.info/depot/1158161/" },
    { label: "Nick's 100 Percent Chance Skills (pak mod directory)", url: "https://www.nexusmods.com/coralisland/mods/119?category=archived&tab=files" },
    { label: "Edit Character (Nexus domain and launch option)", url: "https://www.nexusmods.com/coralisland/mods/12" },
  ],
  notes: "Xbox PC uses the package identity `HumbleBundle.CoralIsland` (store product `9N1T1MQ92PVS`) and a separate `ProjectCoralGDK` layout. This Basic definition covers the Steam layout. The GOG listing is a Dreamlist request. The store search yielded no Epic Games Store ID. [Microsoft catalog](https://displaycatalog.mp.microsoft.com/v7.0/products?bigIds=9N1T1MQ92PVS&market=US&languages=en-US), [Xbox installation layout](https://sinnerclownceviri.net/konu/coral-island-tuerkce-yama-guencel-ock-cikti.15093/), [GOG Dreamlist](https://www.gog.com/dreamlist/game/coral-island-2023).",
  registrations: [{
    id: "coralisland", nexusDomain: "coralisland", name: "Coral Island",
    executable: "ProjectCoral.exe", requiredFiles: ["ProjectCoral/Binaries/Win64/ProjectCoral-Win64-Shipping.exe"],
    modFolder: "ProjectCoral/Content/Paks/mods",
    storeIds: { steam: [1158160], gog: [], epic: [], xbox: [] }, installRules: [], namedTargets: [],
  }],
}];
const existingCommunityCredits = [
  { author: "E1337Kat and contributors", name: "Cyberpunk 2077", license: "GPL-3.0",
    nexusPage: "https://www.nexusmods.com/site/mods/196",
    source: "https://github.com/E1337Kat/cyberpunk2077_ext_redux/blob/50ffd727fb713a12ebc446fe93c80ab410663324/src/index.metadata.ts" },
  { author: "ChemBoy1", name: "Kingdom Come: Deliverance II", license: "GPL-3.0",
    nexusPage: "https://www.nexusmods.com/site/mods/1146",
    source: "https://github.com/ChemGuy1611/ChemBoy1-Vortex-Games/blob/d5490857818bcc4516ca07e4e88ee7e6ebae9e72/game-kingdomcomedeliverance2/index.js" },
  { author: "ChemBoy1", name: "Monster Hunter Wilds", license: "GPL-3.0",
    nexusPage: "https://www.nexusmods.com/site/mods/1149",
    source: "https://github.com/ChemGuy1611/ChemBoy1-Vortex-Games/tree/d5490857818bcc4516ca07e4e88ee7e6ebae9e72/game-monsterhunterwilds" },
  { author: "Senjay", name: "Elden Ring", license: "GPL-3.0",
    nexusPage: "https://www.nexusmods.com/site/mods/370",
    source: "https://github.com/Senjay-id/eldenring-vortex-extension/tree/47631fca282607fc6c7eaa834d2dbae36e985179" },
  { author: "Nexus Mods", name: "Hogwarts Legacy", license: "GPL-3.0",
    nexusPage: "https://www.nexusmods.com/site/mods/520",
    source: "https://github.com/Nexus-Mods/game-hogwartslegacy" },
];
const slug = (value) => String(value ?? "").toLowerCase().replace(/[^a-z0-9]/g, "");
const git = (root, ...args) => execFileSync("git", ["-C", root, ...args], { encoding: "utf8" }).trim();
const repoUrl = (value) => value?.match(/^(?:https:\/\/github\.com\/|git@github\.com:)([\w.-]+\/[\w.-]+?)(?:\.git)?$/i)?.[1];

function directories(root) {
  return existsSync(root) ? readdirSync(root, { withFileTypes: true })
    .filter((dir) => dir.isDirectory() && !/^(\.|node_modules$|dist$|build$|tests?$|fixtures$)/i.test(dir.name))
    .map((dir) => path.join(root, dir.name)) : [];
}

function packageDirs(root, levels) {
  const packageFile = ["info.json", "game.yaml", "game.yml", "index.js", "index.ts", "src/index.ts",
    "src/index.js", "src/index.tsx"].some((file) => existsSync(path.join(root, file)));
  return [...(packageFile ? [root] : []), ...(levels
    ? directories(root).filter((dir) => !/[/\\](src|lib|docs|tools)$/i.test(dir))
      .flatMap((dir) => packageDirs(dir, levels - 1)) : [])];
}

function packages(checkout) {
  const remote = repoUrl(git(checkout, "remote", "get-url", "origin"));
  if (!remote) throw new Error("Expected a public GitHub checkout");
  // Older caches may still contain this checkout.
  if (remote.toLowerCase() === excludedCoralIslandRepository) return [];
  const revision = git(checkout, "rev-parse", "HEAD");
  const updatedAt = Number(git(checkout, "show", "-s", "--format=%ct", "HEAD"));
  return packageDirs(checkout, 4).map((folder) => {
    const location = path.relative(checkout, folder).split(path.sep).map(encodeURIComponent).join("/");
    const source = `https://github.com/${remote}/tree/${revision}${location ? "/" + location : ""}`;
    const yaml = read(path.join(folder, "game.yaml")) || read(path.join(folder, "game.yml"));
    let info = {};
    try { info = json(path.join(folder, "info.json")); } catch { /* Metadata is optional. */ }
    const localText = ["readme.md", "README.md", "index.js", "index.ts", "src/index.ts", "src/index.js"]
      .map((file) => read(path.join(folder, file))).join("\n");
    const declared = info.modId ?? yaml.match(/^nexus:\s*\r?\n\s+modId:\s*(\d+)/m)?.[1];
    const pageIds = [...localText.matchAll(/https?:\/\/(?:www\.)?nexusmods\.com\/site\/mods\/(\d+)/gi)]
      .map((match) => match[1]);
    const ids = new Set([declared, ...pageIds].filter(Boolean).map(String));
    const scan = yaml ? {
      registrations: [],
      confidence: "low",
      simple: false,
      reasons: [
        "declarative extension needs review",
        ...[["installers", "custom installer"], ["modTypes", "mod types"],
          ["setup", "setup steps"], ["loadOrder", "load order"],
          ["hooks", "custom hooks"]].flatMap(([key, reason]) =>
          new RegExp(`^${key}:`, "m").test(yaml) ? [reason] : []),
      ],
    } : scanExtension(path.dirname(folder), path.basename(folder), { community: true });
    const claimedGame = yaml.match(/^\s+nexusDomain:\s*["']?([\w-]+)/m)?.[1];
    return { ...scan, checkout, folder, source, remote, ids, declared: String(declared ?? ""), claimedGame,
      owner: remote.split("/")[0], info, updatedAt };
  });
}

function scanSources() {
  const checkouts = [
    ...["chemboy", "gdl"].map((dir) => path.join(cache, dir)),
    ...directories(path.join(cache, "repos")).filter((dir) => existsSync(path.join(dir, ".source-ready"))),
  ].filter((dir) => existsSync(path.join(dir, ".git")));
  return checkouts.flatMap(packages);
}
const defs = read(repoFile("crates/hearth-games/src/defs.rs")) + read(repoFile("crates/hearth-games/src/imported.rs"));
const existing = new Set([...defs.matchAll(/\b(?:id|domain|nexus_domain): (?:GameId::new\()?"([^"]+)"/g)].map((match) => match[1]));
for (const domain of communityDomains()) existing.add(domain);
for (const { registrations: [{ id, nexusDomain }] } of independent) {
  existing.add(id);
  existing.add(nexusDomain);
}
const importedDomains = new Set();
const importedIds = new Set();

function domainsOf(source) {
  return [source.info.id, source.claimedGame, ...Object.keys(source.info.contributes?.games ?? {}),
    ...source.registrations.flatMap(({ id, nexusDomain }) => [id, nexusDomain])]
    .filter(Boolean);
}

function matchStrength(source, entry, domain, links) {
  // An explicit mod ID in the extension's own manifest is the strongest match.
  if (source.declared === entry.mod_id) return 3;
  const gameMatches = domainsOf(source).includes(domain)
    || String(source.info.gameId ?? "") === entry.game_id;
  if (gameMatches && source.ids.has(entry.mod_id)) return 2;
  if (!gameMatches || source.declared) return 0;
  const repo = source.remote.toLowerCase();
  const author = slug(entry.author_name);
  const sameAuthor = author && [source.info.author, source.owner].some((name) => slug(name) === author);
  const official = repo.startsWith("nexus-mods/") && ["nexusmods", "nexusmodscaretaker"].includes(author);
  return links.has(repo) || sameAuthor || official ? 1 : 0;
}

const newest = new Map();
for (const entry of entries) {
  const former = newest.get(entry.game_id);
  if (!former || Date.parse(entry.uploaded_at) > Date.parse(former.uploaded_at)) newest.set(entry.game_id, entry);
}

function result(entry, sources) {
  const domain = games.get(String(entry.game_id))?.domain_name;
  if (String(entry.mod_id) === excludedCoralIslandExtension) {
    return {
      name: entry.name, domain, nexusPage: nexusPage(entry), author: entry.author_name,
      modId: excludedCoralIslandExtension, status: "skipped",
      reasons: ["covered by an independently sourced definition"],
    };
  }
  const old = legacyIds.get(entry.mod_id);
  const links = new Set([old?.github, ...[...(old?.description?.long ?? "")
    .matchAll(/https?:\/\/github\.com\/([\w.-]+\/[\w.-]+)/gi)].map((match) => match[1])]
    .filter(Boolean).map((link) => link.toLowerCase().replace(/\.git$/, "")));
  const matches = sources.map((source) => [source, matchStrength(source, entry, domain, links)])
    .filter(([, strength]) => strength)
    .sort(([left, ls], [right, rs]) => rs - ls || Number(right.updatedAt) - Number(left.updatedAt));
  const source = matches[0]?.[0];
  const alternatives = legacy.filter((item) => item.modId && String(item.modId) !== entry.mod_id
    && domain && item.gameId === domain && Date.parse(entry.uploaded_at) > Number(item.timestamp) * 1000);
  const row = { name: entry.name, domain, nexusPage: nexusPage(entry), author: entry.author_name,
    modId: String(entry.mod_id), note: catalogNotes.get(String(entry.mod_id)),
    alternatives: alternatives.map((item) => String(item.modId)), competingSources: matches.length };
  if (!source) {
    const reasons = ["no matching public source located"];
    if (existing.has(domain)) reasons.push("already supported");
    return { ...row, status: "source not public", reasons };
  }
  const { registrations, confidence, simple, reasons } = source;
  const prepared = { ...row, source: source.source, license: licenseAt(source.checkout, source.folder),
    registrations, confidence };
  const status = licenseStatus(prepared.license);
  if (status) return { ...prepared, status, reasons: [prepared.license] };
  if (!domain) return { ...prepared, status: "skipped", reasons: ["game absent from cached Nexus catalog"] };
  if (newest.get(entry.game_id) !== entry) {
    return { ...prepared, status: "skipped",
      reasons: [`superseded by extension #${newest.get(entry.game_id).mod_id}`] };
  }
  if (existing.has(domain)) return { ...prepared, status: "skipped", reasons: ["already supported"] };
  if (!simple || confidence !== "high") return { ...prepared, status: "skipped", reasons };
  const [definition] = registrations;
  if (definition.nexusDomain !== domain) {
    if (!source.declared || definition.nexusDomain !== definition.id
        || catalog.some((game) => game.domain_name === definition.nexusDomain)) {
      return { ...prepared, status: "skipped", reasons: ["source and catalog game domains disagree"] };
    }
    // The extension's Vortex ID is an alias. The same Nexus mod ID identifies
    // its catalog entry, which supplies the verified Nexus domain.
    prepared.registrations = [{ ...definition, nexusDomain: domain }];
  }
  if (importedDomains.has(domain) || importedIds.has(definition.id) || existing.has(definition.id)) {
    return { ...prepared, status: "skipped", reasons: ["game ID or domain already present"] };
  }
  importedDomains.add(domain);
  importedIds.add(definition.id);
  return { ...prepared, status: "imported", reasons };
}

const sources = scanSources();
const rows = entries.map((entry) => result(entry, sources));
const rustFile = repoFile("crates/hearth-games/src/community_imported.rs");
const previouslyImported = new Set([...read(rustFile).matchAll(/nexus_domain: "([^"]+)"/g)]
  .map((match) => match[1]));
const additions = rows.filter((row) => row.status === "imported" && !previouslyImported.has(row.domain));
const cap = 25;
if (additions.length > cap) {
  // The public extension catalog does not currently include download totals.
  // Require a complete snapshot rather than ranking unknown counts as zero.
  const downloads = downloadsFile ? json(downloadsFile) : {};
  if (additions.some(({ modId }) => !Number.isSafeInteger(downloads[modId]) || downloads[modId] < 0)) {
    throw new Error(`Provide public Nexus download totals for mod IDs: ${additions.map(({ modId }) => modId).join(", ")}`);
  }
  additions.sort((left, right) => downloads[right.modId] - downloads[left.modId] || Number(left.modId) - Number(right.modId));
  for (const row of additions.slice(cap)) {
    row.status = "deferred";
    row.reasons = [`qualified beyond the ${cap}-game cap (${downloads[row.modId]} downloads)`];
  }
}
writeFileSync(path.join(cache, "community-report.json"), JSON.stringify({ rows, independent, existingCommunityCredits }, null, 2) + "\n");
const imported = rows.filter((row) => row.status === "imported");
const verified = [...imported, ...independent].map((row) => row.registrations[0].nexusDomain);
const publicDomains = new Set(catalog.map((game) => game.domain_name));
if (verified.some((domain) => !publicDomains.has(domain))) throw new Error("Imported domain is missing from the catalog");
const snapshot = repoFile("docs/vortex-import-report.md");
const bundled = read(snapshot).replaceAll("\r\n", "\n").split("\n## Community extensions\n")[0].trimEnd();
const escape = (value) => String(value ?? "").replace(/[\r\n]+/g, " ").replace(/([\[\]\\])/g, "\\$1");
const reportLines = rows.map((row) => {
  const name = `[${escape(row.name)}](${row.nexusPage})`;
  if (row.modId === excludedCoralIslandExtension) {
    return `- ${name} — **${row.status}** — ${row.reasons[0]}.`;
  }
  const provenance = row.source ? `[source](${row.source}), ${escape(row.license)}, ${row.confidence} confidence`
    : "no public source found, license unavailable";
  const conflicts = row.alternatives.length ? `. Newer catalog entry preferred over ${row.alternatives.map((id) =>
    `[legacy #${id}](https://www.nexusmods.com/site/mods/${id})`).join(", ")}` : "";
  const competing = row.competingSources > 1 ? ". Selected the strongest source match, preferring the newest checkout on ties" : "";
  return `- ${name} (${escape(row.author)}) — ${provenance}. **${row.status}** — ${row.reasons.map(escape).join(", ")}${conflicts}${competing}.${row.note ? ` ${row.note}.` : ""}`;
});
const publicCount = rows.filter((row) => row.source).length;
const pending = new Map();
for (const row of rows.filter(({ status }) => status !== "imported")) {
  for (const reason of row.reasons) {
    const group = ["needs independent sourcing", "incompatible license", "deferred"].includes(row.status)
      ? row.status : reason.startsWith("superseded by extension") ? "superseded catalog entry" : reason;
    pending.set(group, (pending.get(group) ?? 0) + 1);
  }
}
const reasons = [...pending].sort(([left, countLeft], [right, countRight]) =>
  countRight - countLeft || left.localeCompare(right));
const report = `## Community extensions

Reviewed ${rows.length} of ${entries.length} game entries in the
[current Vortex catalog](https://api.nexusmods.com/v3/vortex/extensions).
Found ${publicCount} matching public sources and imported ${imported.length} as Basic.
Added ${additions.filter(({ status }) => status === "imported").length} new community definitions in this pass.
The [legacy catalog](https://github.com/Nexus-Mods/Vortex-Backend/blob/main/out/extensions-manifest.json)
supplies historical source links. Only current game entries are counted.
“Source not public” means no matching public source could be confirmed.

### Sources for existing Full support

${existingCommunityCredits.map(({ author, name, license, nexusPage, source }) =>
  `- [${name} extension](${nexusPage}) (${author}) — [game metadata source](${source}), ${license}.`).join("\n")}

### Independent sourcing

${independent.map(({ description, evidence, notes }) => `${description}
${evidence.map(({ label, url }) => `[${label}](${url})`).join(", ")}.

${notes}`).join("\n\n")}

### Reasons entries were skipped

An entry can have several reasons.

${reasons.map(([reason, count]) => `- ${count} — ${reason}`).join("\n")}

### Catalog entries

${reportLines.join("\n")}
`;

writeFileSync(snapshot, `${bundled}\n\n${report}`);
writeFileSync(rustFile, renderRust([...independent, ...rows], null, true));
writeCredits([...existingCommunityCredits, ...imported.map((row) => ({ ...row, name: row.registrations[0].name }))]);
const fixture = repoFile("tools/vortex-import/nexus-domains.json");
const gamesFixture = json(fixture);
gamesFixture.domains = [...new Set([...readDomains(), ...verified])].sort();
writeFileSync(fixture, JSON.stringify(gamesFixture, null, 2) + "\n");
console.log(`Reviewed ${rows.length}/${entries.length}, ${publicCount} public, ${imported.length} Basic`);
console.log(imported.map((row) => row.registrations[0].name).join(", "));

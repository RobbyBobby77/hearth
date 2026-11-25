// All inputs are cached public metadata or public GitHub source checkouts.
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import path from "node:path";
import { renderRust, readDomains } from "./generate.mjs";
import { scanExtension } from "./scan.mjs";

const [, , cache, gamesFile, limit, reuse] = process.argv;
if (!cache || !gamesFile || (limit && !/^[1-9]\d*$/.test(limit)) || (reuse && reuse !== "--cached")) {
  throw new Error("Usage: node tools/vortex-import/community.mjs <community-cache> <cached-games.json> [entry-limit] [--cached]");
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

function licenseAt(checkout, folder) {
  for (let current = folder; ; current = path.dirname(current)) {
    const license = readdirSync(current, { withFileTypes: true })
      .find((file) => file.isFile() && /^(?:license|copying)(?:\.(?:md|txt))?$/i.test(file.name));
    if (license) {
      const text = read(path.join(current, license.name));
      if (/GNU GENERAL PUBLIC LICENSE\s+Version 3/i.test(text)) return "GPL-3.0";
      if (/GNU GENERAL PUBLIC LICENSE\s+Version 2/i.test(text)) return "GPL-2.0";
      if (/GNU (?:LESSER|AFFERO) GENERAL PUBLIC LICENSE/i.test(text)) {
        return /AFFERO/i.test(text.split("\n")[0]) ? "AGPL" : "LGPL";
      }
      if (/Permission is hereby granted, free of charge, to any person obtaining a copy/i.test(text)) return "MIT";
      if (/Apache License\s+Version 2\.0/i.test(text)) return "Apache-2.0";
      if (/Mozilla Public License Version 2\.0/i.test(text)) return "MPL-2.0";
      if (/Redistribution and use in source and binary forms/i.test(text)) {
        return /Neither the name|may be used to endorse/i.test(text) ? "BSD-3-Clause" : "BSD-2-Clause";
      }
      if (/Creative Commons Zero|CC0 1\.0 Universal/i.test(text)) return "CC0-1.0";
      if (/This is free and unencumbered software released into the public domain/i.test(text)) return "Unlicense";
      return "license file, SPDX identifier undetermined";
    }
    try {
      const value = json(path.join(current, "package.json")).license;
      if (typeof value === "string" && value !== "UNLICENSED") return value;
    } catch { /* An unpublished or missing package file carries no license. */ }
    if (current === checkout) return "no license found";
  }
}

function packages(checkout) {
  const remote = repoUrl(git(checkout, "remote", "get-url", "origin"));
  if (!remote) throw new Error("Expected a public GitHub checkout");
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
    alternatives: alternatives.map((item) => String(item.modId)), competingSources: matches.length };
  if (!source) {
    const reasons = ["no matching public source located"];
    if (existing.has(domain)) reasons.push("already supported");
    return { ...row, status: "source not public", reasons };
  }
  const { registrations, confidence, simple, reasons } = source;
  const prepared = { ...row, source: source.source, license: licenseAt(source.checkout, source.folder),
    registrations, confidence };
  if (!domain) return { ...prepared, status: "skipped", reasons: ["game absent from cached Nexus catalog"] };
  if (newest.get(entry.game_id) !== entry) {
    return { ...prepared, status: "skipped",
      reasons: [`superseded by extension #${newest.get(entry.game_id).mod_id}`] };
  }
  if (existing.has(domain)) return { ...prepared, status: "skipped", reasons: ["already supported"] };
  if (!simple) return { ...prepared, status: "skipped", reasons };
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

const analysis = path.join(cache, "community-report.json");
let all;
if (reuse) {
  all = json(analysis);
  if (entries.length !== all.length || entries.some((entry, index) => nexusPage(entry) !== all[index].nexusPage)) {
    throw new Error("Cached analysis does not match the current manifest");
  }
} else {
  const sources = scanSources();
  all = entries.map((entry) => result(entry, sources));
  writeFileSync(analysis, JSON.stringify(all, null, 2) + "\n");
}
const rows = all.slice(0, limit ? Number(limit) : all.length);
const imported = rows.filter((row) => row.status === "imported");
const verified = imported.map((row) => row.registrations[0].nexusDomain);
const publicDomains = new Set(catalog.map((game) => game.domain_name));
if (verified.some((domain) => !publicDomains.has(domain))) throw new Error("Imported domain is missing from the catalog");
const snapshot = repoFile("docs/vortex-import-report.md");
const bundled = read(snapshot).replaceAll("\r\n", "\n").split("\n## Community extensions\n")[0].trimEnd();
const escape = (value) => String(value ?? "").replace(/[\r\n]+/g, " ").replace(/([\[\]\\])/g, "\\$1");
const reportLines = rows.map((row) => {
  const name = `[${escape(row.name)}](${row.nexusPage})`;
  const provenance = row.source ? `[source](${row.source}), ${escape(row.license)}, ${row.confidence} confidence`
    : "no public source found, license unavailable";
  const conflicts = row.alternatives.length ? `. Newer catalog entry preferred over ${row.alternatives.map((id) =>
    `[legacy #${id}](https://www.nexusmods.com/site/mods/${id})`).join(", ")}` : "";
  const competing = row.competingSources > 1 ? ". Selected the strongest source match, preferring the newest checkout on ties" : "";
  return `- ${name} (${escape(row.author)}) — ${provenance}. **${row.status}** — ${row.reasons.join(", ")}${conflicts}${competing}.`;
});
const publicCount = rows.filter((row) => row.source).length;
const pending = new Map();
for (const row of rows.filter(({ status }) => status !== "imported")) {
  for (const reason of row.reasons) {
    const group = reason.startsWith("superseded by extension") ? "superseded catalog entry" : reason;
    pending.set(group, (pending.get(group) ?? 0) + 1);
  }
}
const reasons = [...pending].sort(([left, countLeft], [right, countRight]) =>
  countRight - countLeft || left.localeCompare(right));
const report = `## Community extensions

Reviewed ${rows.length} of ${entries.length} game entries in the
[current Vortex catalog](https://api.nexusmods.com/v3/vortex/extensions).
Found ${publicCount} matching public sources and imported ${imported.length} as Basic.
The [legacy catalog](https://github.com/Nexus-Mods/Vortex-Backend/blob/main/out/extensions-manifest.json)
supplies historical source links. Only current game entries are counted.
“Source not public” means no matching public source could be confirmed.

### Reasons entries were skipped

An entry can have several reasons.

${reasons.map(([reason, count]) => `- ${count} — ${reason}`).join("\n")}

### Catalog entries

${reportLines.join("\n")}
`;

writeFileSync(snapshot, `${bundled}\n\n${report}`);
writeFileSync(repoFile("crates/hearth-games/src/community_imported.rs"), renderRust(rows, null, true));
const fixture = repoFile("tools/vortex-import/nexus-domains.json");
const gamesFixture = json(fixture);
gamesFixture.domains = [...new Set([...readDomains(), ...verified])].sort();
writeFileSync(fixture, JSON.stringify(gamesFixture, null, 2) + "\n");
console.log(`Reviewed ${rows.length}/${entries.length}, ${publicCount} public, ${imported.length} Basic`);
console.log(imported.map((row) => row.registrations[0].name).join(", "));

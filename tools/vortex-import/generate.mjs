import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";
import { scan } from "./scan.mjs";

const repoFile = (name) => fileURLToPath(new URL(`../../${name}`, import.meta.url));
const fixture = new URL("./nexus-domains.json", import.meta.url);

// The reviewed presets share the same ID and Nexus domain.
export function communityDomains() {
  const catalog = JSON.parse(readFileSync(repoFile("crates/hearth-games/src/community.json"), "utf8"));
  return catalog.map((game) => game.domain);
}

export function classify(report, domains) {
  const defs = readFileSync(repoFile("crates/hearth-games/src/defs.rs"), "utf8");
  const existingIds = new Set([...defs.matchAll(/\bid: (?:GameId::new\()?"([^"]+)"/g)].map((m) => m[1]));
  const existingDomains = new Set([...defs.matchAll(/\b(?:domain|nexus_domain): "([^"]+)"/g)].map((m) => m[1]));
  for (const domain of communityDomains()) {
    existingIds.add(domain);
    existingDomains.add(domain);
  }
  const seenIds = new Set();
  const seenDomains = new Set();
  return report.map((entry) => {
    const games = entry.registrations;
    let status;
    if (games.length && games.every(({ id, nexusDomain }) => existingIds.has(id)
        || existingDomains.has(nexusDomain))) {
      status = "already supported";
    } else if (!entry.simple) {
      status = "needs review";
    } else {
      const [{ id, nexusDomain }] = games;
      if (!domains.has(nexusDomain)) status = "domain unverified";
      else if (seenIds.has(id) || seenDomains.has(nexusDomain)) status = "duplicate";
      else {
        seenIds.add(id);
        seenDomains.add(nexusDomain);
        status = "imported";
      }
    }
    return { ...entry, status };
  });
}

function rustString(value) {
  return '"' + value.replace(/["\\\x00-\x1f]/g, (char) =>
    char === '"' || char === "\\" ? "\\" + char : `\\u{${char.charCodeAt(0).toString(16)}}`) + '"';
}

function vector(values, format) {
  return `vec![${values.map(format).join(", ")}]`;
}

function rustRules({ installRules, namedTargets }) {
  if (!installRules.length && !namedTargets.length) return "Default::default()";
  const string = (value) => `${rustString(value)}.into()`;
  const location = ([base, folder], indent = "") => `InstallLocation {
${indent}    base: DeployTarget::${base},
${indent}    path: ${string(folder)},
${indent}}`;
  const variant = (type, [kind, value]) => `${type}::${kind}${value === undefined ? "" : `(${string(value)})`}`;
  const rules = installRules.map(({ priority, match, target, strip, framework }) => {
    const to = target[0] === "ModType" ? variant("RuleTarget", target)
      : `RuleTarget::Fixed(${location(target, "                        ")})`;
    return `                    InstallRule {
                        priority: ${priority},
                        matcher: ${variant("RuleMatch", match)},
                        target: ${to},
                        strip: ${variant("StripFolders", strip)},
                        framework: ${framework ? `Some(Framework::${framework})` : "None"},
                    },`;
  });
  const types = namedTargets.map(({ name, location: to }) =>
    `                    ModTypeTarget {
                        name: ${string(name)},
                        location: ${location(to, "                        ")},
                    },`);
  const format = (entries) => entries.length ? `vec![\n${entries.join("\n")}\n                ]` : "vec![]";
  return `InstallRules {
                rules: ${format(rules)},
                mod_types: ${format(types)},
            }`;
}

export function renderRust(report, revision, community = false) {
  const string = (value) => `${rustString(value)}.into()`;
  const imports = new Set();
  const definitions = report.filter(({ status }) => ["imported", "independently sourced"].includes(status)).map((entry) => {
    const [game] = entry.registrations;
    const { id, name, nexusDomain, storeIds, executable, modFolder, requiredFiles } = game;
    const credit = entry.evidence
      ? ["// Independently sourced game metadata.",
        ...entry.evidence.map(({ url, label }) => `// ${label}: ${url}`)].join("\n        ")
      : community
      ? `// ${entry.author.replace(/[\r\n]/g, " ")}: ${entry.nexusPage}\n        // Source: ${entry.source} (${entry.license})`
      : `// ${entry.author || "Nexus Mods Vortex contributors"}: https://github.com/Nexus-Mods/Vortex/tree/${revision}/extensions/games/${entry.extension} (GPL-3.0)`;
    const routing = rustRules(game);
    for (const type of ["Framework", "InstallLocation", "InstallRule", "InstallRules", "ModTypeTarget", "RuleMatch", "RuleTarget", "StripFolders"]) {
      if (new RegExp(`\\b${type}\\b`).test(routing)) imports.add(type);
    }
    return `        ${credit}
        GameDef {
            id: GameId::new(${rustString(id)}),
            name: ${string(name)},
            nexus_domain: ${string(nexusDomain)},
            family: GameFamily::Generic,
            support: GameSupport::Basic,
            store_ids: StoreIds {
                steam: ${vector(storeIds.steam, Number)},
                gog: ${vector(storeIds.gog, string)},
                epic: ${vector(storeIds.epic, string)},
                xbox: ${vector(storeIds.xbox, string)},
            },
            executable: ${string(executable)},
            required_files: ${vector(requiredFiles, string)},
            mod_dir: ${string(modFolder)},
            install_rules: ${routing},
            script_extender: None,
            local_app_data_dir: None,
            my_games_dir: None,
        },`;
  });
  const command = community ? "community.mjs <community-cache> <cached-games.json>"
    : "generate.mjs <Vortex-checkout>";
  const routingImports = imports.size ? `\nuse hearth_core::install_rules::{${[...imports].sort().join(", ")}};` : "";
  const base = [...imports].some((name) => name === "InstallLocation") ? "DeployTarget, " : "";
  const body = definitions.length ? `vec![
${definitions.join("\n")}
    ]` : "Vec::new()";
  return `//! Generated by \`node tools/vortex-import/${command}\`.
//! Game facts with source links below. Do not edit by hand.

use hearth_core::${definitions.length ? `{${base}GameDef, GameFamily, GameId, GameSupport, StoreIds}` : "GameDef"};${routingImports}

pub(crate) fn games() -> Vec<GameDef> {
    ${body}
}
`;
}

export function readDomains() {
  return new Set(JSON.parse(readFileSync(fixture, "utf8")).domains);
}

export function vortexRevision(vortexRoot) {
  return execFileSync("git", ["-C", vortexRoot, "rev-parse", "HEAD"], { encoding: "utf8" }).trim();
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const [, , vortexRoot, publicCatalog] = process.argv;
  if (!vortexRoot || process.argv.length > 4) {
    throw new Error("Usage: node tools/vortex-import/generate.mjs <Vortex checkout> [cached public games.json]");
  }
  const report = scan(vortexRoot);
  if (publicCatalog) {
    const candidateDomains = new Set(report.flatMap(({ registrations }) => registrations.map((game) => game.nexusDomain)));
    for (const domain of communityDomains()) candidateDomains.add(domain);
    const community = repoFile("crates/hearth-games/src/community_imported.rs");
    if (existsSync(community)) {
      for (const [, domain] of readFileSync(community, "utf8").matchAll(/\bnexus_domain: "([^"]+)"/g)) {
        candidateDomains.add(domain);
      }
    }
    const catalog = JSON.parse(readFileSync(publicCatalog, "utf8"));
    const matchingDomains = catalog.map((game) => game.domain_name)
      .filter((domain) => candidateDomains.has(domain));
    if (!matchingDomains.length) throw new Error("The Nexus catalog did not contain any candidate domains");
    writeFileSync(fixture, JSON.stringify({
      source: "https://data.nexusmods.com/file/nexus-data/games.json",
      domains: [...new Set(matchingDomains)].sort(),
    }, null, 2) + "\n");
  }
  const classified = classify(report, readDomains());
  writeFileSync(repoFile("crates/hearth-games/src/imported.rs"), renderRust(classified, vortexRevision(vortexRoot)));
}

import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = new URL("../../", import.meta.url);
const escape = (value) => value.replace(/[&<>"]/g, (char) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[char]);
const readJson = (file) => JSON.parse(readFileSync(new URL(file, root), "utf8"));

function rustCredits() {
  const { packages } = JSON.parse(execFileSync("cargo", [
    "metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-pc-windows-msvc",
  ], { cwd: fileURLToPath(root), encoding: "utf8", maxBuffer: 16 * 1024 * 1024 }));
  return (name) => {
    const crates = packages.filter((pkg) => pkg.name === name);
    if (!crates.length || crates.some((pkg) => !pkg.license || !pkg.repository)) {
      throw new Error(`Missing Rust license metadata for ${name}`);
    }
    const license = [...new Set(crates.map((pkg) => pkg.license))].join("; ");
    return { name, license, url: crates[0].repository.replace(/\.git$/, "") };
  };
}

function npmCredits() {
  return ["svelte", "vite", "tailwindcss", "@lucide/svelte", ...Object.keys(readJson("app/package.json").dependencies)
    .filter((name) => name.startsWith("@tauri-apps/"))].map((name) => {
    const { license } = readJson(`app/node_modules/${name}/package.json`);
    if (!license) throw new Error(`Missing npm license metadata for ${name}`);
    return { name, license, url: `https://www.npmjs.com/package/${name}` };
  });
}

export function writeCredits(extensions) {
  const rustCredit = rustCredits();
  const groups = [
    { title: "Bundled Vortex game data", entries: [
      { name: "Vortex (Nexus Mods)", license: "GPL-3.0", url: "https://github.com/Nexus-Mods/Vortex" },
    ] },
    { title: "Community extensions", entries: extensions.map((row) => ({
      name: `${row.author} — ${row.name}`, license: row.license, url: row.nexusPage,
    })) },
    { title: "Load order and plugin tools", entries: [
      { name: "LOOT", license: "GPL-3.0", url: "https://github.com/loot/loot" },
      { name: "LOOT masterlists", license: "CC0-1.0", url: "https://github.com/loot" },
      ...["libloot", "libloadorder", "esplugin"].map(rustCredit),
    ] },
    { title: "Selected Rust and npm dependencies", entries: [
      ...["tauri", "tokio", "reqwest", "rusqlite", "serde"].map(rustCredit),
      ...npmCredits(),
    ] },
  ].filter(({ entries }) => entries.length);

  const site = new URL("docs/credits.html", root);
  const page = readFileSync(site, "utf8");
  const marker = /(    <!-- credits:start -->\r?\n)[\s\S]*?(    <!-- credits:end -->)/;
  if (!marker.test(page)) throw new Error("Missing credits markers in docs/credits.html");
  const content = groups.map(({ title, entries }) =>
    `      <h2>${escape(title)}</h2>\n      <ul>\n${entries.map(({ name, license, url }) =>
      `        <li><a href="${escape(url)}">${escape(name)}</a> · ${escape(license)}</li>`).join("\n")}\n      </ul>`
  ).join("\n");
  writeFileSync(site, page.replace(marker, (_, start, end) => `${start}${content}\n${end}`));
  writeFileSync(new URL("app/src/lib/credits.generated.json", root), JSON.stringify(groups, null, 2) + "\n");
}

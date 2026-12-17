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
    { title: "Archive tools", entries: [
      rustCredit("sevenz-rust2"),
      { name: "libarchive 3.8.11 (RAR readers)", license: "BSD-2-Clause", url: "https://github.com/libarchive/libarchive/blob/v3.8.11/COPYING" },
      { name: "PPMd variant H (libarchive)", license: "Public domain", url: "https://github.com/libarchive/libarchive/blob/v3.8.11/libarchive/archive_ppmd7.c" },
      { name: "BLAKE2 (libarchive)", license: "CC0-1.0", url: "https://github.com/libarchive/libarchive/blob/v3.8.11/libarchive/archive_blake2sp_ref.c" },
      { name: "7-Zip, www.7-zip.org (26.06, separate console program)", license: "LGPL-2.1-or-later, BSD-2-Clause, BSD-3-Clause, and the unRAR restriction for RAR code", url: "https://www.7-zip.org/" },
      { name: "rars repository (solid RAR4 test fixture only)", license: "Apache-2.0", url: "https://github.com/bitplane/rars/blob/v0.13.1/crates/rars/tests/fixtures/rar15_40/rar300/solid_simple_rar300.rar" },
    ] },
    { title: "Color themes", entries: [
      { name: "Omarchy (the 24 theme palettes)", license: "MIT", url: "https://github.com/basecamp/omarchy" },
      { name: "Tokyo Night", license: "Apache-2.0", url: "https://github.com/folke/tokyonight.nvim" },
      { name: "Catppuccin", license: "MIT", url: "https://github.com/catppuccin/catppuccin" },
      { name: "Everforest", license: "MIT", url: "https://github.com/sainnhe/everforest" },
      { name: "Gruvbox Material", license: "MIT", url: "https://github.com/sainnhe/gruvbox-material" },
      { name: "Kanagawa", license: "MIT", url: "https://github.com/rebelot/kanagawa.nvim" },
      { name: "Miasma", license: "CC0-1.0", url: "https://github.com/xero/miasma.nvim" },
      { name: "Nord", license: "MIT", url: "https://github.com/nordtheme/nord" },
      { name: "Rosé Pine", license: "MIT", url: "https://github.com/rose-pine/rose-pine-theme" },
      { name: "Flexoki", license: "MIT", url: "https://github.com/kepano/flexoki" },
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

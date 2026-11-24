# Hearth

A fast, friendly mod manager for Nexus Mods games on Windows. Rust + Tauri 2 +
Svelte 5. Free software under the GNU GPL v3. Not affiliated with Nexus Mods.

**Games:** Skyrim Special Edition, Skyrim VR, Skyrim Classic / Legendary
Edition, Enderal Special Edition, Oblivion (classic), Fallout 3 (including
Game of the Year Edition), Fallout 4, Fallout 4 VR, Fallout: New Vegas,
Starfield, Baldur’s Gate 3, and Cyberpunk 2077.

## What it does

- **Install anything you drop on it**: zip, 7z and rar archives, FOMOD
  installers (with a clean wizard), wrapped or oddly packaged mods, and every
  common Cyberpunk mod type (archives, CET, redscript, RED4ext, TweakXL, ASI).
- **One-click collections**: preview what's inside, pick optional mods, install.
  Premium accounts download unattended; free accounts are walked through each
  download in the built-in browser and Hearth carries on by itself.
- **Browse Nexus Mods inside the app**: "Mod Manager Download" and collection
  buttons are caught directly, no other mod manager needed.
- **Hardlink deployment**: mods take no extra disk space, the game folder stays
  clean, and original files are backed up and restored. Redeploys take well
  under a second.
- **Load order** for Bethesda games with LOOT sorting. Older games use the
  correct plugin timestamps, and Starfield shows its small and medium masters.
  Baldur’s Gate 3 has a load order for active PAK mods in the Public profile.
- **Health checks** after every install and deploy, in plain language with
  one-click fixes: missing masters, script extender or Address Library needed,
  Cyberpunk frameworks (CET, redscript, RED4ext, ArchiveXL, TweakXL), corrupted
  downloads, too many plugins, and more.
- **Profiles**, conflict counts per mod, six themes.

## Developing

Requirements: Rust (stable, MSVC), Node 20+, Visual Studio Build Tools (C++).

```powershell
cd app
npm install
npx tauri dev          # run the app
npx tauri build        # installer (NSIS) in the build folder
```

- Rust build output goes outside OneDrive (see `.cargo/config.toml`).
- `cargo test --workspace` runs the crate tests.
- `powershell -File tests/e2e/run.ps1` runs the end-to-end suites against the
  real app with a fake game and a fake Nexus API (`npm install` in
  `tests/e2e` once first).
- `ARCHITECTURE.md` describes the crates, their contracts, and how the app
  wires them together.

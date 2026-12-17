# Capture Hearth’s mock UI

From the repository root, build a single-chunk preview into a fresh temporary
folder. Vite runs the real UI with sample data outside Tauri.

```powershell
$preview = Join-Path $env:TEMP ("hearth-ui-" + [guid]::NewGuid())
Push-Location app
$env:HEARTH_PREVIEW = '1'
npx.cmd vite build --outDir $preview
Pop-Location
node tools/ui-preview/inline.mjs $preview (Join-Path $preview 'mods.html') mods
```

Open the resulting HTML at 1280 × 800. The intro plays for about three
seconds first; take screenshots after it, or open the page with reduced
motion (Playwright's `reducedMotion: "reduce"`), which skips it. Pass
`collections`, `plugins`,
`downloads`, `settings`, or `browse` instead of `mods` to open that view.
For the first-run screen, pass an extra JavaScript argument.

```powershell
node tools/ui-preview/inline.mjs $preview (Join-Path $preview 'welcome.html') mods "window.__HEARTH_FIRST_RUN=true;window.__HEARTH_ONLY=['cyberpunk2077']"
```

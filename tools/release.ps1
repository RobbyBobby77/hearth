# Publishes a Hearth release. Installed copies find it on their own, download
# it in the background and offer "Restart to update".
#
#   1. Set `version = "X.Y.Z"` under [workspace.package] in Cargo.toml and commit.
#   2. powershell -File tools/release.ps1 -Notes "What changed"      (or -NotesFile notes.md)
#      Add -DryRun to build everything without publishing.
#
# The build runs in a clean temporary checkout of -Ref (default HEAD), so
# uncommitted or half-finished work in the project folder never ships. The
# installer, latest.json and a zip of the exact source it was built from go
# to the public RobbyBobby77/hearth-releases repo. The source zip is what the
# GPL asks for (Hearth links GPL libraries such as libloot); the working repo,
# its history and unfinished work stay private.
#
# The signing key lives at %USERPROFILE%\.tauri\hearth-updater.key and must
# never be committed. Back it up: installed copies only accept installers
# signed with it, so losing it means users must reinstall by hand.
param(
  [string]$Ref = "HEAD",
  [string]$Notes = "",
  [string]$NotesFile = "",
  [switch]$SkipChecks,
  [switch]$DryRun,
  [string]$Repo = "RobbyBobby77/hearth-releases",
  [string]$KeyPath = (Join-Path $env:USERPROFILE ".tauri\hearth-updater.key")
)
$ErrorActionPreference = "Stop"
$Source = (Resolve-Path "$PSScriptRoot\..").Path
$Root = Join-Path $env:LOCALAPPDATA "hearth-build\release-worktree"
$App = Join-Path $Root "app"

function Step($text) { Write-Host "`n== $text" -ForegroundColor Cyan }
function Fail($text) { Write-Host $text -ForegroundColor Red; exit 1 }

if (-not (Test-Path $KeyPath)) { Fail "Signing key not found at $KeyPath" }
if ($NotesFile) { $Notes = Get-Content -Raw -Encoding utf8 $NotesFile }
if (-not $Notes.Trim()) { $Notes = "Bug fixes and improvements." }

Step "Clean checkout of $Ref"
Push-Location $Source
$commit = (git rev-parse --verify "$Ref^{commit}").Trim()
if ($LASTEXITCODE) { Pop-Location; Fail "Unknown ref $Ref" }
if (Test-Path $Root) { git worktree remove --force $Root 2>$null }
if (Test-Path $Root) { Remove-Item -Recurse -Force $Root }
git worktree prune
git worktree add --detach $Root $commit 2>&1 | Out-Null
if ($LASTEXITCODE) { Pop-Location; Fail "Couldn't create the release checkout" }
Pop-Location

$section = [regex]::Match([IO.File]::ReadAllText((Join-Path $Root "Cargo.toml")), '(?ms)^\[workspace\.package\].*?(?=^\[|\z)').Value
$Version = [regex]::Match($section, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if (-not $Version) { Fail "No version under [workspace.package] in Cargo.toml" }
Write-Host "Hearth $Version from $($commit.Substring(0, 10))"
if (-not $DryRun) {
  gh release view "v$Version" --repo $Repo *> $null
  if ($LASTEXITCODE -eq 0) { Fail "v$Version is already published. Raise the version in Cargo.toml and commit first." }
}

Push-Location $Root
try {
  Push-Location $App; npm ci --no-audit --no-fund --loglevel=error; $npm = $LASTEXITCODE; Pop-Location
  if ($npm) { Fail "npm ci failed" }

  if (-not $SkipChecks) {
    Step "Checks"
    cargo test -q --workspace; if ($LASTEXITCODE) { Fail "Tests failed" }
    cargo clippy -q --workspace --all-targets; if ($LASTEXITCODE) { Fail "Clippy failed" }
    Push-Location $App; npx svelte-check --threshold error; $sc = $LASTEXITCODE; Pop-Location
    if ($sc) { Fail "svelte-check failed" }
  }

  Step "Building the signed installer"
  $env:TAURI_SIGNING_PRIVATE_KEY = [IO.File]::ReadAllText($KeyPath).Trim()
  $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
  Push-Location $App; npx tauri build; $built = $LASTEXITCODE; Pop-Location
  Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY, Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
  if ($built) { Fail "Build failed" }

  $target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
  $exeName = "Hearth_${Version}_x64-setup.exe"
  $exe = Join-Path $target "release\bundle\nsis\$exeName"
  $sig = "$exe.sig"
  if (-not (Test-Path $exe) -or -not (Test-Path $sig)) { Fail "Expected $exe and its .sig (is createUpdaterArtifacts on?)" }

  Step "Writing latest.json"
  $out = Join-Path $env:LOCALAPPDATA "hearth-build\releases\$Version"
  New-Item -ItemType Directory -Force $out | Out-Null
  Copy-Item $exe, $sig $out -Force
  $url = "https://github.com/$Repo/releases/download/v$Version/$exeName"
  $entry = [ordered]@{ signature = ([IO.File]::ReadAllText($sig)).Trim(); url = $url }
  $latest = [ordered]@{
    version   = $Version
    notes     = $Notes.Trim()
    pub_date  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    platforms = [ordered]@{ "windows-x86_64" = $entry; "windows-x86_64-nsis" = $entry }
  }
  $utf8 = New-Object Text.UTF8Encoding $false
  $latestPath = Join-Path $out "latest.json"
  [IO.File]::WriteAllText($latestPath, ($latest | ConvertTo-Json -Depth 5), $utf8)
  $sourceName = "hearth-$Version-source.zip"
  $sourceZip = Join-Path $out $sourceName
  git -C $Source archive --format=zip --prefix="hearth-$Version/" -o $sourceZip $commit
  if ($LASTEXITCODE) { Fail "Couldn't create the source archive" }
  $notesPath = Join-Path $out "notes.md"
  $body = $Notes.Trim() + "`n`n---`nInstall: download **$exeName** and run it. Hearth updates itself after that.`n`nSource code for this build (GPL-3.0): **$sourceName**."
  [IO.File]::WriteAllText($notesPath, $body, $utf8)

  if ($DryRun) {
    Step "Dry run: nothing published"
    Write-Host "Files ready in $out"
    return
  }

  Step "Publishing v$Version to $Repo"
  gh release create "v$Version" (Join-Path $out $exeName) $latestPath $sourceZip --repo $Repo --title "Hearth $Version" --notes-file $notesPath --latest
  if ($LASTEXITCODE) { Fail "Publishing failed; the files are in $out" }
  git -C $Source tag "v$Version" $commit 2>$null
  git -C $Source push -q origin "v$Version" 2>$null
  Write-Host "`nPublished: https://github.com/$Repo/releases/tag/v$Version" -ForegroundColor Green
  Write-Host "Installed copies will offer this update at their next start, or within a few hours."
} finally {
  Pop-Location
}

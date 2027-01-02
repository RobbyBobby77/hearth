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
# to the releases of RobbyBobby77/hearth, tagged at the commit they came from.
#
# Hearth 0.2.16 and older check RobbyBobby77/hearth-releases for updates. So
# that those copies still find new versions, each release also posts a
# "bridge" entry there that holds only latest.json, which points at the
# installer here. -BridgeRepo "" skips it.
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
  [string]$Repo = "RobbyBobby77/hearth",
  [string]$BridgeRepo = "RobbyBobby77/hearth-releases",
  [string]$KeyPath = (Join-Path $env:USERPROFILE ".tauri\hearth-updater.key")
)
# Native tools (git, cargo, npm) report progress on stderr, which Windows
# PowerShell turns into errors under "Stop"; every step checks its exit code.
$ErrorActionPreference = "Continue"
$Source = (Resolve-Path "$PSScriptRoot\..").Path
$Root = Join-Path $env:LOCALAPPDATA "hearth-build\release-worktree"
$App = Join-Path $Root "app"

function Step($text) { Write-Host "`n== $text" -ForegroundColor Cyan }
function Fail($text) { Write-Host $text -ForegroundColor Red; exit 1 }
function Remove-SigningEnv {
  Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY, Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD, Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
}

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
git worktree add --detach $Root $commit | Out-Null
if ($LASTEXITCODE) { Pop-Location; Fail "Couldn't create the release checkout" }
Pop-Location

$section = [regex]::Match([IO.File]::ReadAllText((Join-Path $Root "Cargo.toml")), '(?ms)^\[workspace\.package\].*?(?=^\[|\z)').Value
$Version = [regex]::Match($section, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if (-not $Version) { Fail "No version under [workspace.package] in Cargo.toml" }
$productName = (Get-Content -Raw -Encoding utf8 (Join-Path $App "src-tauri\tauri.conf.json") | ConvertFrom-Json).productName
if ($productName -notin @("Hearth", "Firefellow")) { Fail "Unexpected Tauri product name" }
Write-Host "$productName $Version from $($commit.Substring(0, 10))"
if (-not $DryRun) {
  foreach ($r in @($Repo, $BridgeRepo) | Where-Object { $_ }) {
    gh release view "v$Version" --repo $r *> $null
    if ($LASTEXITCODE -eq 0) { Fail "v$Version is already published in $r. Raise the version in Cargo.toml and commit first." }
  }
}

$previousSevenZip = $env:HEARTH_7ZIP
Push-Location $Root
try {
  Step "Preparing the pinned 7-Zip resource"
  $env:HEARTH_7ZIP = & (Join-Path $Root "tools\fetch-7zip.ps1")
  Push-Location $App; npm ci --no-audit --no-fund --loglevel=error; $npm = $LASTEXITCODE; Pop-Location
  if ($npm) { Fail "npm ci failed" }

  if (-not $SkipChecks) {
    Step "Checks"
    cargo test -q --workspace; if ($LASTEXITCODE) { Fail "Tests failed" }
    cargo clippy -q --workspace --all-targets -- -D warnings; if ($LASTEXITCODE) { Fail "Clippy failed" }
    Push-Location $App; npx svelte-check --threshold error; $sc = $LASTEXITCODE; Pop-Location
    if ($sc) { Fail "svelte-check failed" }
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Root "tools\check-privacy.ps1")
    if ($LASTEXITCODE) { Fail "Privacy check failed" }
  }

  Step "Building the signed installer"
  $env:TAURI_SIGNING_PRIVATE_KEY = [IO.File]::ReadAllText($KeyPath).Trim()
  $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
  # Rust embeds source paths (for panic messages) in the program. Rewrite the
  # ones that would reveal this PC's user folder: the crate registry, the
  # checkout, and anything else under the profile. Later flags win.
  $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
  $remaps = @(
    "--remap-path-prefix=$($env:USERPROFILE)=/home",
    "--remap-path-prefix=$cargoHome=/cargo",
    "--remap-path-prefix=$Root=/hearth"
  )
  $env:CARGO_ENCODED_RUSTFLAGS = $remaps -join [char]0x1f
  Push-Location $App; npx tauri build --config src-tauri/tauri.rar-tools.windows.json; $built = $LASTEXITCODE; Pop-Location
  # Drop the key as soon as the build is done. The finally block below does
  # it again, so a failure or Ctrl+C during the build can't leave it set.
  Remove-SigningEnv
  if ($built) { Fail "Build failed" }

  $target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
  $exeName = "${productName}_${Version}_x64-setup.exe"
  $exe = Join-Path $target "release\bundle\nsis\$exeName"
  $sig = "$exe.sig"
  if (-not (Test-Path $exe) -or -not (Test-Path $sig)) { Fail "Expected $exe and its .sig (is createUpdaterArtifacts on?)" }

  Step "Privacy check"
  # Nothing that identifies this PC or its user may ship: look for the user
  # name, profile folder and computer name in the program and the installer,
  # as plain and as UTF-16 text.
  $latin1 = [Text.Encoding]::GetEncoding(28591)
  $needles = @($env:USERNAME, $env:USERPROFILE, $env:COMPUTERNAME) | Where-Object { $_ -and $_.Length -ge 4 }
  foreach ($file in @((Join-Path $target "release\hearth-app.exe"), $exe)) {
    $hay = $latin1.GetString([IO.File]::ReadAllBytes($file))
    foreach ($n in $needles) {
      $wide = (($n.ToCharArray() | ForEach-Object { "$_" + [char]0 }) -join "")
      foreach ($form in @($n, $wide)) {
        if ($hay.IndexOf($form, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
          Fail "$(Split-Path $file -Leaf) contains '$n'. Not publishing."
        }
      }
    }
  }
  Write-Host "No user name, profile path or computer name in the program or installer."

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
  Step "Downloading the pinned 7-Zip source archive"
  $sevenZipSourceName = "7z2606-src.tar.xz"
  $sevenZipSource = Join-Path $out $sevenZipSourceName
  $sevenZipSourceHash = "a4e374c8f864f51df48c2cfd0e1413ec3b2ea030deae852d6a655402ebb61ac4"
  curl.exe -fLsS --retry 3 "https://github.com/ip7z/7zip/releases/download/26.06/$sevenZipSourceName" -o $sevenZipSource
  if ($LASTEXITCODE) { Fail "Couldn't download the official 7-Zip source archive" }
  if ((Get-FileHash -Algorithm SHA256 -LiteralPath $sevenZipSource).Hash -ne $sevenZipSourceHash) {
    Fail "The 7-Zip source archive did not match its pinned SHA-256"
  }
  $notesPath = Join-Path $out "notes.md"
  $body = $Notes.Trim() + "`n`n---`nInstall: download **$exeName** and run it.`n`nSource code for this build (GPL-3.0): **$sourceName**."
  $body += "`n`nThe installer includes 7-Zip 26.06 as a separate program. The corresponding upstream source is attached as **$sevenZipSourceName**. The installer includes License.txt and the full LGPL-2.1 text."
  [IO.File]::WriteAllText($notesPath, $body, $utf8)

  if ($DryRun) {
    Step "Dry run: nothing published"
    Write-Host "Files ready in $out"
    return
  }

  Step "Tagging v$Version"
  # The release must sit on the exact commit that was built, so push the tag
  # first and make gh use it instead of tagging the default branch.
  $tagged = git -C $Source rev-parse -q --verify "refs/tags/v$Version^{commit}" 2>$null
  if ($tagged -and $tagged.Trim() -ne $commit) { Fail "Tag v$Version already points at another commit." }
  if (-not $tagged) {
    git -C $Source tag "v$Version" $commit
    if ($LASTEXITCODE) { Fail "Couldn't create the v$Version tag" }
  }
  git -C $Source push -q origin "refs/tags/v$Version"
  if ($LASTEXITCODE) { Fail "Couldn't push the v$Version tag" }

  Step "Publishing v$Version to $Repo"
  gh release create "v$Version" (Join-Path $out $exeName) $latestPath $sourceZip $sevenZipSource --repo $Repo --title "$productName $Version" --notes-file $notesPath --verify-tag --latest
  if ($LASTEXITCODE) { Fail "Publishing failed; the files are in $out" }
  Write-Host "`nPublished: https://github.com/$Repo/releases/tag/v$Version" -ForegroundColor Green

  if ($BridgeRepo) {
    Step "Pointing older copies at v$Version through $BridgeRepo"
    $bridgeNotes = "Hearth has moved to https://github.com/$Repo/releases.`n`nHearth 0.2.16 and older check this page for updates. This entry only holds the update information that leads them to $productName $Version. To download $productName, use the link above."
    gh release create "v$Version" $latestPath --repo $BridgeRepo --title "$productName $Version (moved)" --notes $bridgeNotes --latest
    if ($LASTEXITCODE) {
      Fail "v$Version is published, but the bridge release in $BridgeRepo failed. Older copies won't see it until you run: gh release create v$Version `"$latestPath`" --repo $BridgeRepo --latest"
    }
  }
  Write-Host "Installed copies will offer this update at their next start, or within a few hours."
  Write-Host "`n== Removing stale Hearth build and test outputs (paths listed below)"
  & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "clean-build-cache.ps1")
} finally {
  Remove-SigningEnv
  $env:HEARTH_7ZIP = $previousSevenZip
  Pop-Location
}

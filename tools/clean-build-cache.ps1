# Frees disk space taken by known Hearth build and test outputs.
#
#   powershell -File tools/clean-build-cache.ps1              # remove anything unused for 2+ days
#   powershell -File tools/clean-build-cache.ps1 -Days 0      # everything not in use right now
#   powershell -File tools/clean-build-cache.ps1 -WhatIf      # only list what would go
#
# Removes Cargo build folders in %LOCALAPPDATA%\hearth-build (a checkout's
# target, and <name>-target folders kept beside checkouts), the target folder
# of every other checkout of this repository (T3 Code's worktrees, for
# example), end-to-end test sandboxes and their WebView folders, and temp
# leftovers. A build folder is only removed if Cargo tagged it as a cache.
#
# Never touched: your installed Hearth and its data (%APPDATA%\Hearth and the
# app's WebView folder), the project folder and its shared build folder
# (hearth-build\target), the checkouts themselves (git worktrees, the release
# and merge checkouts), test builds kept for hand testing (linux-test), and
# Cargo's shared download cache.
param(
  [double]$Days = 2,
  [switch]$WhatIf,
  # Tests point these at a sandbox instead of this PC's folders and checkout.
  [string]$LocalAppData = $env:LOCALAPPDATA,
  [string]$TempPath = $env:TEMP,
  [string]$Repo = ""
)
$ErrorActionPreference = "Continue"
$cutoff = (Get-Date).AddDays(-$Days)
# Anything written in the last 30 minutes may belong to a build or test run in progress.
$busy = (Get-Date).AddMinutes(-30)
if ($cutoff -gt $busy) { $cutoff = $busy }
function Get-PlainDirectory([string]$Path) {
  if (-not $Path) { return }
  $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
  if ($item -is [IO.DirectoryInfo] -and -not $item.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
    $item
  }
}

# Cargo marks its build folders with a standard cache tag
# (https://bford.info/cachedir/). Without one, a folder is not ours to remove.
function Test-CacheTag($Dir) {
  if (-not $Dir) { return $false }
  $tag = Join-Path $Dir.FullName 'CACHEDIR.TAG'
  if (-not (Test-Path -LiteralPath $tag -PathType Leaf)) { return $false }
  $first = Get-Content -LiteralPath $tag -TotalCount 1 -ErrorAction SilentlyContinue
  "$first" -like 'Signature: 8a477f597d28d172789f06886806bc55*'
}

# Inspect each level without following junctions or symlinks. Skip a tree
# altogether if any entry is redirected or can't be read.
function Get-CacheUsage([IO.DirectoryInfo]$Dir) {
  $last = $Dir.LastWriteTime
  $bytes = 0L
  $remaining = [Collections.Generic.Stack[IO.DirectoryInfo]]::new()
  $remaining.Push($Dir)
  while ($remaining.Count) {
    $parent = $remaining.Pop()
    try {
      $entries = Get-ChildItem -LiteralPath $parent.FullName -Force -ErrorAction Stop
    } catch {
      return
    }
    foreach ($entry in $entries) {
      if ($entry.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) { return }
      if ($entry.LastWriteTime -gt $last) { $last = $entry.LastWriteTime }
      if ($last -gt $cutoff) { return }
      if ($entry -is [IO.DirectoryInfo]) { $remaining.Push($entry) }
      else { $bytes += $entry.Length }
    }
  }
  @{ Last = $last; Bytes = $bytes }
}

$local = Get-PlainDirectory $LocalAppData
$temp = Get-PlainDirectory $TempPath
$candidates = @()
if ($local) {
  $build = Get-PlainDirectory (Join-Path $local.FullName "hearth-build")
  if ($build) {
    foreach ($entry in Get-ChildItem -LiteralPath $build.FullName -Directory -Force) {
      if ($entry.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) { continue }
      if ($entry.Name -match '^(target-e2e-[0-9a-f]{16}|e2e-sandbox-[0-9]{1,5})$') {
        $candidates += $entry
        continue
      }
      # Release and other checkouts can have a Cargo target. Keep the checkout,
      # saved installers, and builds set aside for manual Linux testing.
      if ($entry.Name -in @('releases', 'hearth-releases-repo', 'linux-test')) { continue }
      # A build folder kept beside its checkout, such as gx-themes-target. The
      # shared "target" doesn't match: it is the project folder's build folder.
      if ($entry.Name -like '?*-target') {
        if (Test-CacheTag $entry) { $candidates += $entry }
        continue
      }
      $target = Get-PlainDirectory (Join-Path $entry.FullName 'target')
      if (Test-CacheTag $target) { $candidates += $target }
    }
  }
  $candidates += Get-ChildItem -LiteralPath $local.FullName -Directory -Force |
    Where-Object { $_.Name -match '^app\.hearth\.modmanager\.e2e(-[0-9]{1,5})?$' }
}
if ($temp) {
  # The 7-Zip fetcher and the UI preview instructions use unique GUIDs.
  $candidates += Get-ChildItem -LiteralPath $temp.FullName -Directory -Force |
    Where-Object { $_.Name -match '^(hearth-7zip-[0-9a-f]{32}|hearth-ui-[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12})$' }
}

# Other checkouts of this repository, such as T3 Code's worktrees, build into
# their own target folder. Git lists the project folder first; it is skipped.
if (-not $Repo) { $Repo = Split-Path -Parent $PSScriptRoot }
if (Get-Command git -ErrorAction SilentlyContinue) {
  $listing = @(git -C $Repo worktree list --porcelain 2>$null)
  if ($LASTEXITCODE -eq 0) {
    $checkouts = @($listing | Where-Object { $_ -like 'worktree *' } | ForEach-Object { $_.Substring(9) })
    foreach ($path in ($checkouts | Select-Object -Skip 1)) {
      $checkout = Get-PlainDirectory $path
      if (-not $checkout) { continue }
      $target = Get-PlainDirectory (Join-Path $checkout.FullName 'target')
      if (Test-CacheTag $target) { $candidates += $target }
    }
  }
}
# A checkout in hearth-build is found both ways.
$candidates = @($candidates | Where-Object { $_ } | Sort-Object -Property FullName -Unique)

$removed = 0
$freedBytes = 0
foreach ($dir in $candidates) {
  $resolved = Resolve-Path -LiteralPath $dir.FullName -ErrorAction SilentlyContinue
  if (-not $resolved -or $resolved.Path -ne $dir.FullName -or
      -not (Get-PlainDirectory $resolved.Path) -or $dir.LastWriteTime -gt $cutoff) { continue }
  $usage = Get-CacheUsage $dir
  if (-not $usage) { continue }
  $label = "{0}  (last used {1:yyyy-MM-dd HH:mm})" -f $dir.FullName, $usage.Last
  if ($WhatIf) { Write-Host "would remove $label"; $removed++; continue }
  try {
    Remove-Item -LiteralPath $resolved.Path -Recurse -Force -ErrorAction Stop
    Write-Host "removed $label"
    $removed++
    $freedBytes += $usage.Bytes
  } catch {
    Write-Host "could not fully remove $label" -ForegroundColor Yellow
  }
}

if ($WhatIf) {
  Write-Host "`n$removed folder(s) would be removed."
} else {
  $freed = $freedBytes / 1GB
  Write-Host ("`nRemoved {0} folder(s), freed about {1:N1} GB." -f $removed, $freed) -ForegroundColor Green
}

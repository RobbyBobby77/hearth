# Frees disk space taken by known Hearth build and test outputs.
#
#   powershell -File tools/clean-build-cache.ps1              # remove anything unused for 2+ days
#   powershell -File tools/clean-build-cache.ps1 -Days 0      # everything not in use right now
#   powershell -File tools/clean-build-cache.ps1 -WhatIf      # only list what would go
#
# Never touched: your installed Hearth and its data (%APPDATA%\Hearth and the
# app's WebView folder), the project folder, git worktrees, the release and
# merge checkouts, test builds kept for hand testing (linux-test), and
# Cargo's shared download cache.
param(
  [double]$Days = 2,
  [switch]$WhatIf
)
$ErrorActionPreference = "Continue"
$cutoff = (Get-Date).AddDays(-$Days)
# Anything written in the last 30 minutes may belong to a build or test run in progress.
$busy = (Get-Date).AddMinutes(-30)
if ($cutoff -gt $busy) { $cutoff = $busy }
function Get-PlainDirectory([string]$Path) {
  $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
  if ($item -is [IO.DirectoryInfo] -and -not $item.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
    $item
  }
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

$local = Get-PlainDirectory $env:LOCALAPPDATA
$temp = Get-PlainDirectory $env:TEMP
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
      $target = Get-PlainDirectory (Join-Path $entry.FullName 'target')
      if ($target -and (Test-Path -LiteralPath (Join-Path $target.FullName 'CACHEDIR.TAG') -PathType Leaf)) {
        $candidates += $target
      }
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

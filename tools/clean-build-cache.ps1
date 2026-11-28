# Frees disk space taken by Hearth development: Rust build folders, e2e test
# sandboxes, preview folders and temp leftovers that haven't been used lately.
# Everything removed here is rebuilt automatically when it's needed again.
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
$build = Join-Path $env:LOCALAPPDATA "hearth-build"

function Get-LastUsed([IO.DirectoryInfo]$Dir) {
  # A folder's time changes when entries are added or renamed in it. Cargo and
  # the test runs create files in folders two levels down (debug\incremental,
  # e2e\hearth-data) on every use, so checking those dates the last real use
  # without walking millions of files.
  $times = @($Dir.LastWriteTime)
  foreach ($child in Get-ChildItem -LiteralPath $Dir.FullName -Directory -Force -ErrorAction SilentlyContinue) {
    $times += $child.LastWriteTime
    $times += Get-ChildItem -LiteralPath $child.FullName -Directory -Force -ErrorAction SilentlyContinue | ForEach-Object LastWriteTime
  }
  ($times | Measure-Object -Maximum).Maximum
}

$candidates = @()
if (Test-Path -LiteralPath $build) {
  $protected = "merge-worktree", "release-worktree", "hearth-releases-repo", "linux-test"
  $candidates += Get-ChildItem -LiteralPath $build -Directory | Where-Object { $protected -notcontains $_.Name }
  # The release checkout keeps its own build folder; it only speeds up the next release.
  $releaseTarget = Join-Path $build "release-worktree\target"
  if (Test-Path -LiteralPath $releaseTarget) { $candidates += Get-Item -LiteralPath $releaseTarget }
}
# e2e builds use their own app identifier per port block; WebView2 may leave a folder for each.
$candidates += Get-ChildItem -LiteralPath $env:LOCALAPPDATA -Directory -Filter "app.hearth.modmanager.e2e*" -ErrorAction SilentlyContinue
$candidates += Get-ChildItem -LiteralPath $env:TEMP -Directory -ErrorAction SilentlyContinue |
  Where-Object { $_.Name -like "hearth-*" -or $_.Name -like "Hearth-*-updater-*" }

$removed = 0
$freedBytes = 0
foreach ($dir in $candidates) {
  $last = Get-LastUsed $dir
  if ($last -gt $cutoff) { continue }
  $label = "{0}  (last used {1:yyyy-MM-dd HH:mm})" -f $dir.FullName, $last
  if ($WhatIf) { Write-Host "would remove $label"; $removed++; continue }
  # Measured before removal: the drive's free space also moves with builds running elsewhere.
  $size = (Get-ChildItem -LiteralPath $dir.FullName -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
  cmd /c "rd /s /q `"$($dir.FullName)`"" 2>$null
  if (Test-Path -LiteralPath $dir.FullName) { Write-Host "skipped (in use) $label" -ForegroundColor Yellow }
  else { Write-Host "removed $label"; $removed++; $freedBytes += $size }
}

if ($WhatIf) {
  Write-Host "`n$removed folder(s) would be removed."
} else {
  $freed = $freedBytes / 1GB
  Write-Host ("`nRemoved {0} folder(s), freed about {1:N1} GB." -f $removed, $freed) -ForegroundColor Green
}

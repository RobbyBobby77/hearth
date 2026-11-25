# Hearth end-to-end tests: drive the real app through its UI state
# over WebView2's debug port, against a fake game install and a fake Nexus API.
# Nothing touches real games, real Nexus accounts, or your Hearth data.
#
#   powershell -File tests/e2e/run.ps1                 # all suites
#   powershell -File tests/e2e/run.ps1 e2e-cyberpunk   # one suite
#   powershell -File tests/e2e/run.ps1 e2e-assistant -Exe path\to\hearth-app.exe
#
# First run: `npm ci` in app and tests/e2e.
param(
  [string[]]$Suites = @("e2e", "e2e-cyberpunk", "e2e-collections", "e2e-assistant", "e2e-oblivion-remastered", "e2e-kcd2", "e2e-monster-hunter-wilds", "e2e-elden-ring", "e2e-hogwarts-legacy", "e2e-oauth"),
  [string]$Exe
)
$ErrorActionPreference = "Stop"
$Here = $PSScriptRoot
$Repo = (Resolve-Path "$Here\..\..").Path
$Root = if ($env:HEARTH_E2E_DIR) { $env:HEARTH_E2E_DIR } else { Join-Path $env:LOCALAPPDATA "hearth-build\e2e-sandbox" }
$Fixture = Join-Path $Root "e2e"
$Shots = Join-Path $Root "shots"
if ($Exe) {
  $Exe = (Resolve-Path -LiteralPath $Exe).Path
  # debug\hearth-app.exe sits two levels under the cargo target directory.
  $Target = Split-Path (Split-Path $Exe -Parent) -Parent
} elseif ($env:CARGO_TARGET_DIR) {
  $Target = $env:CARGO_TARGET_DIR
  $Exe = Join-Path $Target "debug\hearth-app.exe"
} else {
  $Target = Join-Path $env:LOCALAPPDATA "hearth-build\target"
  $Exe = Join-Path $Target "debug\hearth-app.exe"
}
$env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')
New-Item -ItemType Directory -Force $Shots | Out-Null
$Root = (Resolve-Path -LiteralPath $Root).Path

function Assert-PortsFree {
  $ports = @(9333, 9444, 5199)
  if ($Suites -contains "e2e-assistant" -or $Suites -contains "e2e-assistant.mjs") { $ports += 9555 }
  if (Get-NetTCPConnection -State Listen -LocalPort $ports -ErrorAction SilentlyContinue) {
    throw "Hearth e2e needs ports $($ports -join ', ')."
  }
}
Assert-PortsFree

# Keep Vite separate from the desktop app so a suite can stop the desktop
# process and restart it against the same fixtures without restarting Vite.
$previousConfig = $env:TAURI_CONFIG
$previousTarget = $env:CARGO_TARGET_DIR
try {
  $env:TAURI_CONFIG = Get-Content -Raw -LiteralPath (Join-Path $Here "tauri.e2e.conf.json")
  $env:CARGO_TARGET_DIR = $Target
  cargo build --manifest-path (Join-Path $Repo "app\src-tauri\Cargo.toml")
  if ($LASTEXITCODE -ne 0) { throw "Couldn't build Hearth for e2e." }
} finally {
  $env:TAURI_CONFIG = $previousConfig
  $env:CARGO_TARGET_DIR = $previousTarget
}

function Reset-Sandbox {
  if (Test-Path -LiteralPath $Fixture) {
    $resolvedFixture = (Resolve-Path -LiteralPath $Fixture).Path
    if ($resolvedFixture -ne (Join-Path $Root "e2e") -or (Get-Item -LiteralPath $resolvedFixture).Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
      throw "Unexpected fixture directory."
    }
    Remove-Item -Recurse -Force -LiteralPath $resolvedFixture
  }
  New-Item -ItemType Directory -Force $Fixture | Out-Null
  python -I "$Here\make_fixture.py" $Fixture | Out-Null
}

function Start-App([string]$AnthropicBase, [switch]$OAuth) {
  $sandbox = @{
    HEARTH_DATA_DIR = Join-Path $Fixture "hearth-data"
    LOCALAPPDATA = Join-Path $Fixture "localappdata"
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9333"
    HEARTH_NEXUS_API_BASE = "http://127.0.0.1:9444/v1"
    # Other suites must not inherit a client id from the parent shell.
    HEARTH_NEXUS_CLIENT_ID = $null
    HEARTH_NEXUS_OAUTH_ISSUER = $null
    HEARTH_NEXUS_OAUTH_NO_BROWSER = $null
  }
  # Only the assistant suite talks to the fake Claude server. Leaving the
  # variable unset everywhere else keeps the other suites off that port.
  if ($AnthropicBase) {
    $sandbox["HEARTH_ANTHROPIC_API_BASE"] = $AnthropicBase
    $sandbox["HEARTH_CHAT_COMPLETIONS_API_BASE"] = "$AnthropicBase/v1"
  }
  # Only the OAuth suite turns on browser login. The id is a test value, not a
  # client id issued to another app.
  if ($OAuth) {
    $sandbox["HEARTH_NEXUS_CLIENT_ID"] = "hearth-e2e-client"
    $sandbox["HEARTH_NEXUS_OAUTH_ISSUER"] = "http://127.0.0.1:9444"
    $sandbox["HEARTH_NEXUS_OAUTH_NO_BROWSER"] = "1"
  }
  $previous = @{}
  $log = Join-Path $Root "app.log"
  try {
    foreach ($key in $sandbox.Keys) {
      $previous[$key] = [Environment]::GetEnvironmentVariable($key)
      [Environment]::SetEnvironmentVariable($key, $sandbox[$key])
    }
    if (-not $OAuth) {
      foreach ($key in @("HEARTH_NEXUS_CLIENT_ID", "HEARTH_NEXUS_OAUTH_ISSUER", "HEARTH_NEXUS_OAUTH_NO_BROWSER")) {
        if (-not $previous.ContainsKey($key)) { $previous[$key] = [Environment]::GetEnvironmentVariable($key) }
        [Environment]::SetEnvironmentVariable($key, $null)
      }
    }
    Start-Process -FilePath $Exe -RedirectStandardOutput $log -RedirectStandardError "$log.err" -WindowStyle Hidden -PassThru
  } finally {
    foreach ($key in $previous.Keys) { [Environment]::SetEnvironmentVariable($key, $previous[$key]) }
  }
}

function Wait-Debugger {
  $deadline = (Get-Date).AddSeconds(60)
  while ((Get-Date) -lt $deadline) {
    try {
      $targets = Invoke-RestMethod "http://127.0.0.1:9333/json/list" -TimeoutSec 2
      if ($targets | Where-Object { $_.url -like 'http://localhost:5199/*' }) { return }
    } catch {}
    Start-Sleep -Milliseconds 500
  }
  throw "Hearth didn't start (see $Root\app.log)"
}

function Wait-Vite {
  $deadline = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $deadline) {
    try {
      $null = Invoke-WebRequest "http://localhost:5199/" -UseBasicParsing -TimeoutSec 2
      return
    } catch { Start-Sleep -Milliseconds 500 }
  }
  throw "Vite didn't start (see $viteLog)"
}

function Stop-Tree($p) {
  # Best effort: a process may already have exited with its parent.
  $ErrorActionPreference = "Continue"
  if ($p -and -not $p.HasExited) { & taskkill /T /F /PID $p.Id *> $null }
  Start-Sleep 2
}

$failed = 0
Assert-PortsFree
$viteLog = Join-Path $Root "vite.log"
$vite = Start-Process npm.cmd -ArgumentList "run", "dev" -WorkingDirectory (Join-Path $Repo "app") -RedirectStandardOutput $viteLog -RedirectStandardError "$viteLog.err" -WindowStyle Hidden -PassThru
try {
  Wait-Vite
  foreach ($suite in $Suites) {
    $name = $suite -replace '\.mjs$', ''
    Write-Host "===== $name" -ForegroundColor Cyan
    Reset-Sandbox
    $env:HEARTH_KEYRING_SERVICE = "Hearth E2E $name $([guid]::NewGuid())"
    $mock = Start-Process node -ArgumentList "`"$Here\mock-nexus.mjs`"", "`"$Fixture\nexusfiles`"", "9444" -WindowStyle Hidden -PassThru
    $anthropic = $null
    if ($name -eq "e2e-assistant") {
      $anthropic = Start-Process node -ArgumentList "`"$Here\mock-anthropic.mjs`"", "9555" -WindowStyle Hidden -PassThru
    }
    $app = $null
    try {
      if ($name -eq "e2e-assistant") { $app = Start-App "http://127.0.0.1:9555" }
      elseif ($name -eq "e2e-oauth") { $app = Start-App -OAuth }
      else { $app = Start-App }
      Wait-Debugger
      # Node writes progress to stderr. Under Stop, PowerShell 5.1 treats that as terminating.
      $savedPreference = $ErrorActionPreference
      $ErrorActionPreference = "Continue"
      node "$Here\$name.mjs" $Fixture $Shots $Exe $app.Id
      $suiteCode = $LASTEXITCODE
      $ErrorActionPreference = $savedPreference
      if ($suiteCode -ne 0) { $failed++ }
    } finally {
      Stop-Tree $app
      Stop-Tree $mock
      Stop-Tree $anthropic
    }
  }
} finally {
  Stop-Tree $vite
}
Write-Host ""
if ($failed) { Write-Host "$failed suite(s) failed. Screenshots: $Shots" -ForegroundColor Red; exit 1 }
Write-Host "All suites passed. Screenshots: $Shots" -ForegroundColor Green

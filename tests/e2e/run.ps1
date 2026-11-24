# Hearth end-to-end tests: drive the real app (tauri dev) through its UI state
# over WebView2's debug port, against a fake game install and a fake Nexus API.
# Nothing touches real games, real Nexus accounts, or your Hearth data.
#
#   powershell -File tests/e2e/run.ps1                 # all suites
#   powershell -File tests/e2e/run.ps1 e2e-cyberpunk   # one suite
#
# First run: `npm install` in tests/e2e (playwright-core only).
param(
  [string[]]$Suites = @("e2e", "e2e-cyberpunk", "e2e-collections", "e2e-assistant"),
  [string]$Exe = ""
)
$ErrorActionPreference = "Stop"
$Here = $PSScriptRoot
$Repo = (Resolve-Path "$Here\..\..").Path
$Root = if ($env:HEARTH_E2E_DIR) { $env:HEARTH_E2E_DIR } else { Join-Path $env:LOCALAPPDATA "hearth-build\e2e-sandbox" }
$Fixture = Join-Path $Root "e2e"
$Shots = Join-Path $Root "shots"
if (-not $Exe) { $Exe = Join-Path $env:LOCALAPPDATA "hearth-build\target\debug\hearth-app.exe" }
$CargoTarget = Split-Path (Split-Path $Exe)
$env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')
New-Item -ItemType Directory -Force $Shots | Out-Null

function Reset-Sandbox {
  if (Test-Path $Fixture) { Remove-Item -Recurse -Force $Fixture }
  New-Item -ItemType Directory -Force $Fixture | Out-Null
  python -I "$Here\make_fixture.py" $Fixture | Out-Null
}

function Start-App([string]$AnthropicBase) {
  # Forward slashes: a backslash-t in the path was read as a tab on the way to the CLI.
  $ConfigPath = (Join-Path $Here "tauri.e2e.conf.json") -replace "\\", "/"
  $AnthropicLine = if ($AnthropicBase) { "`$env:HEARTH_ANTHROPIC_API_BASE = '$AnthropicBase'" } else { "" }
  # Child process gets the sandbox environment; this script's stays untouched.
  $cmd = @"
`$env:HEARTH_DATA_DIR = '$Fixture\hearth-data'
`$env:LOCALAPPDATA = '$Fixture\localappdata'
`$env:CARGO_TARGET_DIR = '$CargoTarget'
`$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9333'
`$env:HEARTH_NEXUS_API_BASE = 'http://127.0.0.1:9444/v1'
`$env:HEARTH_KEYRING_SERVICE = 'Hearth E2E Test'
$AnthropicLine
Set-Location '$Repo\app'
# Own identifier: the test build never hands its links to (or shares the
# single-instance lock with) a Hearth the user has open.
npx tauri dev --no-watch --config '$ConfigPath'
"@
  $log = Join-Path $Root "app.log"
  Start-Process powershell -ArgumentList "-NoProfile", "-Command", $cmd -RedirectStandardOutput $log -RedirectStandardError "$log.err" -WindowStyle Hidden -PassThru
}

function Wait-Debugger {
  $deadline = (Get-Date).AddMinutes(20)  # first run compiles the app
  while ((Get-Date) -lt $deadline) {
    try { $null = Invoke-RestMethod "http://127.0.0.1:9333/json/version" -TimeoutSec 2; Start-Sleep 5; return } catch { Start-Sleep -Milliseconds 700 }
  }
  throw "Hearth didn't start (see $Root\app.log)"
}

function Stop-Tree($p) {
  # Best effort: a process may already have exited with its parent.
  $ErrorActionPreference = "Continue"
  if ($p -and -not $p.HasExited) { & taskkill /T /F /PID $p.Id *> $null }
  # Only the test build: never the user's own Hearth.
  Get-Process hearth-app -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and ([IO.Path]::GetFullPath($_.Path) -eq [IO.Path]::GetFullPath($Exe)) } |
    Stop-Process -Force -ErrorAction SilentlyContinue
  Start-Sleep 2
}

function Test-PortBusy([int]$Port) {
  $client = New-Object System.Net.Sockets.TcpClient
  try {
    $client.Connect("127.0.0.1", $Port)
    return $true
  } catch {
    return $false
  } finally {
    $client.Close()
  }
}

$ports = @(9333, 9444)
if ($Suites -match "e2e-assistant") { $ports += 9555 }
foreach ($port in $ports) {
  if (Test-PortBusy $port) { throw "Port $port is already in use. Not starting e2e." }
}

$failed = 0
foreach ($suite in $Suites) {
  $name = $suite -replace '\.mjs$', ''
  Write-Host "===== $name" -ForegroundColor Cyan
  Reset-Sandbox
  $mock = Start-Process node -ArgumentList "`"$Here\mock-nexus.mjs`"", "`"$Fixture\nexusfiles`"", "9444" -WindowStyle Hidden -PassThru
  $anthropic = $null
  $anthropicBase = ""
  if ($name -eq "e2e-assistant") {
    $anthropic = Start-Process node -ArgumentList "`"$Here\mock-anthropic.mjs`"", "9555" -WindowStyle Hidden -PassThru
    $anthropicBase = "http://127.0.0.1:9555"
  }
  $app = Start-App $anthropicBase
  try {
    Wait-Debugger
    $suiteLog = Join-Path $Root "$name.log"
    # cmd keeps Node's stderr in the log. PowerShell would otherwise stop on it.
    $argLine = 'node "{0}" "{1}" "{2}" "{3}" > "{4}" 2>&1' -f "$Here\$name.mjs", $Fixture, $Shots, $Exe, $suiteLog
    cmd /c $argLine
    $suiteExit = $LASTEXITCODE
    if (Test-Path $suiteLog) {
      Get-Content $suiteLog | Where-Object { $_ -notmatch '^\s+at ' } | ForEach-Object { Write-Host $_ }
    }
    if ($suiteExit -ne 0) { $failed++ }
  } finally {
    Stop-Tree $app
    Stop-Tree $mock
    if ($anthropic) { Stop-Tree $anthropic }
  }
}
Write-Host ""
if ($failed) { Write-Host "$failed suite(s) failed. Screenshots: $Shots" -ForegroundColor Red; exit 1 }
Write-Host "All suites passed. Screenshots: $Shots" -ForegroundColor Green

# Hearth end-to-end tests: drive the real app through its UI state
# over WebView2's debug port, against a fake game install, a fake Nexus API and
# fake AI services. Nothing touches real games, real accounts, or your Hearth data.
#
#   powershell -File tests/e2e/run.ps1                 # all suites
#   powershell -File tests/e2e/run.ps1 e2e-cyberpunk   # one suite
#   powershell -File tests/e2e/run.ps1 e2e-cyberpunk -Exe path\to\target\debug\hearth-app.exe
#
# -Exe does not skip the build. It must name debug\hearth-app.exe and only picks
# the cargo target directory (two levels above the exe). The script rebuilds and
# launches debug\hearth-app.exe there, because each run bakes its own devUrl
# and app identifier in per port base, and only debug builds honour the fixture.
#
# The runner deletes and recreates <sandbox>\e2e before each suite. It deletes
# only a folder that holds its .hearth-e2e-sandbox marker.
#
# First run: `npm ci` in app and tests/e2e.
param(
  [string[]]$Suites = @("e2e", "e2e-mod-updates", "e2e-cyberpunk", "e2e-collections", "e2e-authoring", "e2e-oblivion-remastered", "e2e-kcd2", "e2e-monster-hunter-wilds", "e2e-game-packages", "e2e-elden-ring", "e2e-hogwarts-legacy", "e2e-basic", "e2e-oauth", "e2e-saves", "e2e-assistant"),
  [string]$Exe
)
$ErrorActionPreference = "Stop"
$Here = $PSScriptRoot
$Repo = (Resolve-Path "$Here\..\..").Path

function Test-PortFree([int]$Port) {
  $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::IPv6Any, $Port)
  try {
    $listener.Server.DualMode = $true
    $listener.ExclusiveAddressUse = $true
    $listener.Start()
    return $true
  } catch [Net.Sockets.SocketException] {
    return $false
  } finally {
    $listener.Stop()
  }
}

function Reserve-PortBlock([int]$Base) {
  $reservations = @()
  $reserved = $false
  try {
    foreach ($port in $Base..($Base + 2)) {
      # Keep other harnesses off these ports while Cargo builds and between suites.
      $created = $false
      $reservations += [Threading.Mutex]::new($false, "Hearth-E2E-Port-$port", [ref]$created)
      if (-not $created -or -not (Test-PortFree $port)) { return }
    }
    $reserved = $true
    return @{ Base = $Base; Reservations = $reservations }
  } finally {
    if (-not $reserved) { $reservations | ForEach-Object { $_.Dispose() } }
  }
}

function Select-PortBlock([uint32]$CheckoutHash) {
  if ($env:HEARTH_E2E_PORT_BASE) {
    $base = 0
    if (-not [int]::TryParse($env:HEARTH_E2E_PORT_BASE, [ref]$base) -or $base -lt 1 -or $base -gt 65533) {
      throw "HEARTH_E2E_PORT_BASE must be an integer from 1 to 65533."
    }
    $block = Reserve-PortBlock $base
    if ($block) { return $block }
    throw "Hearth e2e cannot use ports $base-$($base + 2). Choose a different HEARTH_E2E_PORT_BASE."
  }

  $slot = $CheckoutHash % 400
  for ($offset = 0; $offset -lt 10; $offset++) {
    $base = 20000 + (($slot + $offset) % 400) * 10
    $block = Reserve-PortBlock $base
    if ($block) { return $block }
  }
  throw "Hearth e2e found no free port block after 10 attempts starting at $($slot * 10 + 20000). Set HEARTH_E2E_PORT_BASE to three free consecutive ports."
}

function Build-App {
  $previousConfig = $env:TAURI_CONFIG
  $previousTarget = $env:CARGO_TARGET_DIR
  try {
    $config = Get-Content -Raw -LiteralPath (Join-Path $Here "tauri.e2e.conf.json") | ConvertFrom-Json
    # Tauri embeds devUrl and uses the identifier to route second launches.
    $config.identifier += "-$Base"
    if (-not $config.build) { $config | Add-Member -NotePropertyName build -NotePropertyValue ([pscustomobject]@{}) }
    $config.build | Add-Member -NotePropertyName devUrl -NotePropertyValue $ViteUrl -Force
    $env:TAURI_CONFIG = $config | ConvertTo-Json -Depth 32 -Compress
    $env:CARGO_TARGET_DIR = $Target
    cargo build --manifest-path (Join-Path $Repo "app\src-tauri\Cargo.toml")
    if ($LASTEXITCODE -ne 0) { throw "Couldn't build Hearth for e2e." }
  } finally {
    $env:TAURI_CONFIG = $previousConfig
    $env:CARGO_TARGET_DIR = $previousTarget
  }
}

function Reset-Sandbox {
  if (Test-Path -LiteralPath $Fixture) {
    $resolvedFixture = (Resolve-Path -LiteralPath $Fixture).Path
    if ($resolvedFixture -ne (Join-Path $Root "e2e") -or (Get-Item -LiteralPath $resolvedFixture).Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
      throw "Unexpected fixture directory."
    }
    # Only delete a folder this runner made. Sandboxes from before the marker
    # existed are accepted only at the default, runner-named location.
    $marked = Test-Path -LiteralPath (Join-Path $resolvedFixture $SandboxMarker) -PathType Leaf
    if (-not $marked -and -not $DefaultRoot) {
      throw "$resolvedFixture already exists and wasn't created by the e2e runner (it has no $SandboxMarker file), so the runner won't delete it. Point HEARTH_E2E_DIR at an empty or new folder."
    }
    # WebView2 can briefly keep profile files open after the app stops.
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while (Test-Path -LiteralPath $resolvedFixture) {
      try {
        Remove-Item -Recurse -Force -LiteralPath $resolvedFixture
      } catch [IO.IOException] {
        if ([DateTime]::UtcNow -ge $deadline) { throw }
        Start-Sleep -Milliseconds 300
      }
    }
  }
  New-Item -ItemType Directory $Fixture | Out-Null
  New-Item -ItemType File (Join-Path $Fixture $SandboxMarker) | Out-Null
  python -I "$Here\make_fixture.py" $Fixture | Out-Null
}

function Start-App([switch]$OAuth) {
  # The mock is an HTTP server with no proxy forwarding. WebView2 bypasses
  # proxies for loopback, so Vite and the fixture servers are still reachable.
  $webviewArgs = "--remote-debugging-port=$env:HEARTH_E2E_CDP_PORT --proxy-server=$MockUrl"
  $sandbox = @{
    # The collections test verifies the offline LOOT refusal via its info log.
    RUST_LOG = "info"
    HEARTH_DATA_DIR = Join-Path $Fixture "hearth-data"
    HEARTH_E2E_FIXTURE = $Fixture
    HEARTH_SKIP_INSTALL_DISCOVERY = "1"
    APPDATA = Join-Path $Fixture "appdata"
    HEARTH_DOCUMENTS_DIR = Join-Path $Fixture "documents"
    LOCALAPPDATA = Join-Path $Fixture "localappdata"
    WEBVIEW2_USER_DATA_FOLDER = Join-Path $Fixture "webview"
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $webviewArgs
    HEARTH_NEXUS_API_BASE = "$MockUrl/v1"
    HEARTH_ASSISTANT_API_BASE = "$MockUrl/ai"
    # Other suites must not inherit a client id from the parent shell.
    HEARTH_NEXUS_CLIENT_ID = $null
    HEARTH_NEXUS_OAUTH_ISSUER = $null
    HEARTH_NEXUS_OAUTH_NO_BROWSER = $null
  }
  # Only the OAuth suite turns on browser login. The id is a test value, not a
  # client id issued to another app.
  if ($OAuth) {
    $sandbox["HEARTH_NEXUS_CLIENT_ID"] = "hearth-e2e-client"
    $sandbox["HEARTH_NEXUS_OAUTH_ISSUER"] = $MockUrl
    $sandbox["HEARTH_NEXUS_OAUTH_NO_BROWSER"] = "1"
  }
  $previous = @{}
  $log = Join-Path $Root "app.log"
  try {
    foreach ($key in $sandbox.Keys) {
      $previous[$key] = [Environment]::GetEnvironmentVariable($key)
      [Environment]::SetEnvironmentVariable($key, $sandbox[$key])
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
      $targets = Invoke-RestMethod "http://127.0.0.1:$env:HEARTH_E2E_CDP_PORT/json/list" -TimeoutSec 2
      if ($targets | Where-Object { $_.url -like "$ViteUrl/*" }) { return }
    } catch {}
    Start-Sleep -Milliseconds 500
  }
  throw "Hearth didn't start (see $Root\app.log)"
}

function Wait-Vite {
  $deadline = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $deadline) {
    if ($vite.HasExited) { break }
    try {
      $null = Invoke-WebRequest "$ViteUrl/" -UseBasicParsing -TimeoutSec 2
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

$sha256 = [Security.Cryptography.SHA256]::Create()
try { $hash = $sha256.ComputeHash([Text.Encoding]::UTF8.GetBytes($Repo.ToLowerInvariant())) }
finally { $sha256.Dispose() }
$checkoutKey = [BitConverter]::ToString($hash, 0, 8).Replace("-", "").ToLowerInvariant()
$block = Select-PortBlock ([BitConverter]::ToUInt32($hash, 0))
$ports = @("HEARTH_E2E_CDP_PORT", "HEARTH_E2E_MOCK_PORT", "HEARTH_E2E_VITE_PORT")
$previousEnv = @{}
$vite = $null
$failed = 0
try {
  $Base = $block.Base
  for ($index = 0; $index -lt $ports.Count; $index++) {
    $key = $ports[$index]
    $previousEnv[$key] = [Environment]::GetEnvironmentVariable($key)
    [Environment]::SetEnvironmentVariable($key, [string]($Base + $index))
  }
  $ViteUrl = "http://localhost:$env:HEARTH_E2E_VITE_PORT"
  $MockUrl = "http://127.0.0.1:$env:HEARTH_E2E_MOCK_PORT"
  Write-Host "Hearth e2e ports $Base-$($Base + 2)"

  $BuildRoot = Join-Path $env:LOCALAPPDATA "hearth-build"
  $DefaultRoot = -not $env:HEARTH_E2E_DIR
  $SandboxMarker = ".hearth-e2e-sandbox"
  $Root = if ($DefaultRoot) { Join-Path $BuildRoot "e2e-sandbox-$Base" } else { $env:HEARTH_E2E_DIR }
  $Root = (New-Item -ItemType Directory -Force $Root).FullName
  $Fixture = Join-Path $Root "e2e"
  $Shots = Join-Path $Root "shots"
  New-Item -ItemType Directory -Force $Shots | Out-Null
  if ($Exe) {
    $Exe = (Resolve-Path -LiteralPath $Exe).Path
    # A release build ignores the fixture's Nexus redirect and test credentials.
    if ((Split-Path $Exe -Leaf) -ne "hearth-app.exe" -or (Split-Path (Split-Path $Exe -Parent) -Leaf) -ne "debug") {
      throw "-Exe must point at debug\hearth-app.exe in a Cargo target folder. The tests only run the debug build this script makes, because a release build would use your real Nexus Mods login."
    }
    # debug\hearth-app.exe sits two levels under the cargo target directory.
    $Target = Split-Path (Split-Path $Exe -Parent) -Parent
  } else {
    $Target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $BuildRoot "target-e2e-$checkoutKey" }
  }
  # Always launch the debug build made below, whatever -Exe named.
  $Exe = Join-Path $Target "debug\hearth-app.exe"
  $previousEnv["Path"] = $env:Path
  $env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')
  Build-App
  foreach ($port in $Base..($Base + 2)) {
    if (-not (Test-PortFree $port)) { throw "Hearth e2e port $port became unavailable during the build." }
  }

  # Keep Vite running when a suite restarts the desktop against the same fixture.
  $viteLog = Join-Path $Root "vite.log"
  $vite = Start-Process npm.cmd -ArgumentList "run", "dev" -WorkingDirectory (Join-Path $Repo "app") -RedirectStandardOutput $viteLog -RedirectStandardError "$viteLog.err" -WindowStyle Hidden -PassThru
  Wait-Vite
  foreach ($suite in $Suites) {
    $name = $suite -replace '\.mjs$', ''
    Write-Host "===== $name" -ForegroundColor Cyan
    Reset-Sandbox
    $mock = $null
    $app = $null
    try {
      $mock = Start-Process node -ArgumentList "`"$Here\mock-nexus.mjs`"", "`"$Fixture\nexusfiles`"" -WindowStyle Hidden -PassThru
      if ($name -eq "e2e-oauth") { $app = Start-App -OAuth }
      else { $app = Start-App }
      Wait-Debugger
      # Node writes progress to stderr. Under Stop, PowerShell 5.1 treats that as terminating.
      $savedPreference = $ErrorActionPreference
      try {
        $ErrorActionPreference = "Continue"
        node "$Here\$name.mjs" $Fixture $Shots $Exe $app.Id
        $suiteCode = $LASTEXITCODE
      } finally {
        $ErrorActionPreference = $savedPreference
      }
      if ($suiteCode -ne 0) { $failed++ }
    } finally {
      Stop-Tree $app
      Stop-Tree $mock
    }
  }
} finally {
  Stop-Tree $vite
  $block.Reservations | ForEach-Object { $_.Dispose() }
  foreach ($key in $previousEnv.Keys) { [Environment]::SetEnvironmentVariable($key, $previousEnv[$key]) }
}
Write-Host ""
if ($failed) { Write-Host "$failed suite(s) failed. Screenshots: $Shots" -ForegroundColor Red; exit 1 }
Write-Host "All suites passed. Screenshots: $Shots" -ForegroundColor Green

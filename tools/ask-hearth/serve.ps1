# Start the standalone Ollama process with a private model cache and home.
# The benchmark uses 11439. Only the interactive app uses 11434.
param([switch] $ForApp)

$ErrorActionPreference = 'Stop'
$ollama = (Get-Command ollama.exe -CommandType Application).Source
$root = Join-Path $env:LOCALAPPDATA 'hearth-build\ask-hearth'
$port = if ($ForApp) { 11434 } else { 11439 }
$runtime = Join-Path $root "runtime-$port"
$models = Join-Path $root 'models'
New-Item -ItemType Directory -Path $runtime, $models -Force | Out-Null

$settings = @{
  OLLAMA_HOST = "127.0.0.1:$port"
  OLLAMA_MODELS = $models
  OLLAMA_NO_CLOUD = '1'
  OLLAMA_NOPRUNE = '1'
  OLLAMA_NUM_PARALLEL = '1'
  HOME = $runtime
  USERPROFILE = $runtime
}
$previous = @{}
try {
  foreach ($key in $settings.Keys) {
    $previous[$key] = [Environment]::GetEnvironmentVariable($key)
    [Environment]::SetEnvironmentVariable($key, $settings[$key])
  }
  & $ollama serve
  if ($LASTEXITCODE -ne 0) {
    throw "Ollama could not serve on port $port. Check that the port is free."
  }
} finally {
  foreach ($key in $previous.Keys) {
    [Environment]::SetEnvironmentVariable($key, $previous[$key])
  }
}

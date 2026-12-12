# Fails if a tracked file contains a personal email address or a Windows
# profile path. GitHub noreply addresses and RFC 2606 example domains are
# public. The fictional account "Casey Quinn" is the redaction fixture in
# app/src-tauri/src/redact.rs and report.rs, not a person.
param(
    [switch]$SelfTestOnly
)

$ErrorActionPreference = "Stop"

function Test-AllowedEmailDomain([string]$domain) {
    switch ($domain.ToLowerInvariant()) {
        "users.noreply.github.com" { return $true }
        "example.com" { return $true }
        "example.org" { return $true }
        "example.net" { return $true }
        default { return $false }
    }
}

function Normalize-ProfileName([string]$name) {
    return $name.Trim().TrimEnd('.', ',', ';', ')', ']', '}', "'")
}

function Test-AllowedProfileName([string]$name) {
    $name = Normalize-ProfileName $name
    # steamuser is the account inside every Proton prefix, not a person.
    return $name.Equals("Casey Quinn", [StringComparison]::OrdinalIgnoreCase) -or
        $name.Equals("steamuser", [StringComparison]::OrdinalIgnoreCase)
}

function Find-PrivacyHits([string]$text) {
    $hits = New-Object System.Collections.Generic.List[string]
    $email = [regex]'[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}'
    foreach ($match in $email.Matches($text)) {
        $value = $match.Value
        if ($value -match '(?i)\.(png|jpe?g|gif|svg|ico|icns|webp)$') { continue }
        $domain = ($value -split '@', 2)[1]
        if (Test-AllowedEmailDomain $domain) { continue }
        $hits.Add("email $value")
    }

    # One backslash, forward slashes, and the doubled backslashes of a source string.
    $profilePatterns = @(
        '(?i)[A-Za-z]:\\Users\\(?<name>[^\\/:*?"<>|\r\n]+)'
        '(?i)[A-Za-z]:/Users/(?<name>[^\\/:*?"<>|\r\n]+)'
        '(?i)[A-Za-z]:\\\\Users\\\\(?<name>[^\\/:*?"<>|\r\n]+)'
    )
    foreach ($pattern in $profilePatterns) {
        foreach ($match in [regex]::Matches($text, $pattern)) {
            $name = $match.Groups['name'].Value
            if (Test-AllowedProfileName $name) { continue }
            $hits.Add("profile $($match.Value)")
        }
    }
    return $hits
}

function Invoke-PrivacySelfTest {
    $failed = $false
    function Assert-Clean([string]$label, [string]$text) {
        $hits = @(Find-PrivacyHits $text)
        if ($hits.Count -ne 0) {
            Write-Host "self-test $label kept a hit: $($hits -join '; ')"
            $script:failed = $true
        }
    }
    function Assert-Hit([string]$label, [string]$text) {
        $hits = @(Find-PrivacyHits $text)
        if ($hits.Count -eq 0) {
            Write-Host "self-test $label missed a hit"
            $script:failed = $true
        }
    }

    Assert-Clean "example" "write to casey.quinn@example.com please"
    Assert-Clean "noreply" "owner 1+dev@users.noreply.github.com"
    Assert-Clean "fixture" 'profile C:\Users\Casey Quinn\Desktop'
    Assert-Clean "fixture-slash" 'C:/Users/casey quinn/Desktop'
    Assert-Clean "fixture-escaped" 'opened C:\\Users\\Casey Quinn\\AppData'
    Assert-Clean "retina" 'icons/128x128@2x.png'
    Assert-Clean "proton" 'C:\users\steamuser\Documents\My Games'

    Assert-Hit "mail" ("contact dev@" + "gmail.com today")
    Assert-Hit "other-mail" ("a@" + "outlook.com")
    Assert-Hit "evil-example" ("a@" + "evil.example.com")
    Assert-Hit "path" ("see " + 'C:' + '\Users\' + 'Ada Lovelace' + '\notes')
    Assert-Hit "slash" ('C:' + '/Users/' + 'Ada')
    Assert-Hit "escaped" ('C:' + '\\Users\\' + 'Ada')
    Assert-Hit "partial-fixture" ('C:' + '\Users\' + 'Casey')

    if ($failed) { exit 1 }
    Write-Host "privacy self-test passed"
}

Invoke-PrivacySelfTest
if ($SelfTestOnly) { exit 0 }

$root = (git rev-parse --show-toplevel).Trim()
if ($LASTEXITCODE -ne 0 -or -not $root) { Write-Host "privacy check needs a git checkout"; exit 1 }
Set-Location $root

$skip = @(".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico", ".icns", ".zip", ".7z", ".rar", ".exe", ".dll", ".pdb", ".wav", ".ogg")
$findings = New-Object System.Collections.Generic.List[string]
$listed = @(git ls-files)
foreach ($rel in $listed) {
    $ext = [IO.Path]::GetExtension($rel).ToLowerInvariant()
    if ($skip -contains $ext) { continue }
    $full = Join-Path $root ($rel -replace '/', '\')
    if (-not (Test-Path -LiteralPath $full)) { continue }
    $bytes = [IO.File]::ReadAllBytes($full)
    if ($bytes -contains 0) { continue }
    $text = [Text.Encoding]::UTF8.GetString($bytes)
    $lines = $text -split "`n", -1
    for ($i = 0; $i -lt $lines.Count; $i++) {
        foreach ($hit in @(Find-PrivacyHits $lines[$i])) {
            $shown = ($rel -replace '\\', '/')
            $findings.Add("${shown}:$($i + 1): $hit")
        }
    }
}

if ($findings.Count -gt 0) {
    Write-Host "Tracked files contain personal email addresses or Windows profile paths:"
    $findings | ForEach-Object { Write-Host $_ }
    exit 1
}

Write-Host "privacy check passed ($($listed.Count) tracked paths)"
exit 0

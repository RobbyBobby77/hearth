# Stage the console program, its DLL and both license files. The MSI is
# unpacked as an administrative image without installing it.
$ErrorActionPreference = "Stop"
$asset = '7z2606-x64.msi'
$sha256 = '6dc822569e777d9a3ecd5ffcbc22b55600af87e6c5d9810a64e8566cf5a4af9f'
$destination = Join-Path $PSScriptRoot '..\app\src-tauri\rar-tools\windows'
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('hearth-7zip-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $scratch | Out-Null
try {
    $package = Join-Path $scratch $asset
    $image = (New-Item -ItemType Directory -Path (Join-Path $scratch 'unpacked')).FullName
    curl.exe -fLsS --retry 3 "https://github.com/ip7z/7zip/releases/download/26.06/$asset" -o $package
    if ($LASTEXITCODE) { throw 'Could not download the official 7-Zip MSI.' }
    if ((Get-FileHash -Algorithm SHA256 -LiteralPath $package).Hash -ne $sha256) {
        throw 'The 7-Zip MSI did not match its pinned SHA-256.'
    }
    $arguments = @('/a', ('"{0}"' -f $package), '/qn', ('TARGETDIR="{0}"' -f $image))
    $extract = Start-Process msiexec.exe -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
    if ($extract.ExitCode -ne 0) { throw "7-Zip MSI extraction failed ($($extract.ExitCode))." }
    $console = @(Get-ChildItem -LiteralPath $image -Recurse -File -Filter '7z.exe')
    if ($console.Count -ne 1) { throw 'Expected one 7-Zip console executable in the MSI.' }
    $output = (New-Item -ItemType Directory -Force -Path $destination).FullName
    foreach ($file in @('7z.exe', '7z.dll', 'License.txt')) {
        Copy-Item -LiteralPath (Join-Path $console[0].DirectoryName $file) -Destination $output -Force
    }
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'licenses\7zip-LGPL-2.1.txt') -Destination (Join-Path $output 'LGPL-2.1.txt') -Force
    Write-Output (Join-Path $output '7z.exe')
} finally {
    $resolved = (Resolve-Path -LiteralPath $scratch).Path
    if ($resolved -eq $scratch -and -not (Get-Item -LiteralPath $resolved).Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}

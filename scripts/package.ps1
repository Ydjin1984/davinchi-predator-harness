# Build every Windows release artifact and write checksums.
#
#   scripts\package.ps1                # build + zip + installer + SHA256SUMS.txt
#   scripts\package.ps1 -SkipBuild     # reuse an existing dist\DaVinchi-Dictator
#   scripts\package.ps1 -NoInstaller   # zip only (no Inno Setup on this machine)
#
# Artifact names are stable on purpose: README and the GUI updater point at
# releases/latest/download/<name>, so the name must not carry the version.
param(
    [switch]$SkipBuild,
    [switch]$NoInstaller
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dist = Join-Path $root 'dist'
$payload = Join-Path $dist 'DaVinchi-Dictator'
$zip = Join-Path $dist 'DaVinchi-Predator-Harness-portable.zip'
$setup = Join-Path $dist 'DaVinchi-Predator-Harness-Setup.exe'
$sums = Join-Path $dist 'SHA256SUMS.txt'
$iss = Join-Path $root 'installer\DaVinchiDictator.iss'

# Single source of truth for the version is the workspace manifest.
$version = ([regex]::Match((Get-Content (Join-Path $root 'Cargo.toml') -Raw), '(?m)^version\s*=\s*"([^"]+)"')).Groups[1].Value
if (-not $version) { throw 'cannot read the workspace version from Cargo.toml' }
Write-Host "version: $version"

if (-not $SkipBuild) {
    & (Join-Path $PSScriptRoot 'build.ps1')
    if ($LASTEXITCODE -ne 0) { throw 'build.ps1 failed' }
}
if (-not (Test-Path (Join-Path $payload 'DaVinchi.Desktop.exe'))) {
    throw "missing GUI payload: $payload. Run without -SkipBuild."
}

# --- portable zip -----------------------------------------------------------
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path (Join-Path $payload '*') -DestinationPath $zip -CompressionLevel Optimal
Write-Host "portable: $zip"

# --- installer --------------------------------------------------------------
if (-not $NoInstaller) {
    $iscc = $null
    # Inno Setup 6 and 7 may coexist, and Chocolatey installs 6 under
    # %LOCALAPPDATA%\Programs rather than Program Files; either compiler builds
    # this script.
    $localPrograms = if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'Programs' } else { $null }
    $roots = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, $localPrograms) | Where-Object { $_ -and (Test-Path $_) }
    foreach ($root_dir in $roots) {
        $found = Get-ChildItem -Path (Join-Path $root_dir 'Inno Setup*') -Filter 'ISCC.exe' -Recurse -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending | Select-Object -First 1
        if ($found) { $iscc = $found.FullName; break }
    }
    if (-not $iscc -and (Get-Command iscc -ErrorAction SilentlyContinue)) { $iscc = 'iscc' }
    if (-not $iscc) {
        throw 'Inno Setup (ISCC.exe) not found. Install it, or pass -NoInstaller to build only the portable zip.'
    }
    Write-Host "iscc: $iscc"
    if (Test-Path $setup) { Remove-Item $setup -Force }
    & $iscc "/DAppVersion=$version" $iss
    if ($LASTEXITCODE -ne 0) { throw "iscc failed with exit code $LASTEXITCODE" }
    Write-Host "installer: $setup"
}

# --- checksums --------------------------------------------------------------
$lines = foreach ($file in @($setup, $zip)) {
    if (Test-Path $file) {
        $hash = (Get-FileHash -Algorithm SHA256 -Path $file).Hash.ToLowerInvariant()
        "$hash  $(Split-Path -Leaf $file)"
    }
}
# LF line endings: the file is consumed on Linux too.
[System.IO.File]::WriteAllText($sums, (($lines -join "`n") + "`n"))
Write-Host "checksums: $sums"
Get-Content $sums | ForEach-Object { Write-Host "  $_" }

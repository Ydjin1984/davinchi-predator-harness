# Build and produce a portable zip.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
& (Join-Path $PSScriptRoot 'build.ps1')
$src = Join-Path $root 'dist\DaVinchi-Dictator'
$zip = Join-Path $root 'dist\DaVinchi-Predator-Harness-portable.zip'
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path (Join-Path $src '*') -DestinationPath $zip -CompressionLevel Optimal
Write-Host "Portable archive: $zip"

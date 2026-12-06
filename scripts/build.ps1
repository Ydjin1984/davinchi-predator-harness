# Build the Rust runtime and publish the Avalonia GUI into dist\DaVinchi-Dictator.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    Write-Host '== cargo build --release =='
    cargo build --release -p davinci-cli
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

    Write-Host '== dotnet publish =='
    $out = Join-Path $root 'dist\DaVinchi-Dictator'
    dotnet publish (Join-Path $root 'desktop\DaVinchi.Desktop\DaVinchi.Desktop.csproj') `
        -c Release -r win-x64 --self-contained true `
        -p:PublishSingleFile=false -o $out
    if ($LASTEXITCODE -ne 0) { throw 'dotnet publish failed' }

    Copy-Item (Join-Path $root 'target\release\davinci.exe') (Join-Path $out 'davinci.exe') -Force
    Write-Host "Built: $out"
} finally {
    Pop-Location
}

# Start the GUI; it starts davinci.exe serve when the backend is not running.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root 'dist\DaVinchi-Dictator\DaVinchi.Desktop.exe'
if (-not (Test-Path $exe)) { $exe = Join-Path $root 'desktop\DaVinchi.Desktop\bin\Debug\net10.0\DaVinchi.Desktop.exe' }
if (-not (Test-Path $exe)) { throw "GUI not found. Run scripts\build.ps1 first." }
Start-Process -FilePath $exe

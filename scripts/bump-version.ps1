# Set one version everywhere it is written down.
#
#   scripts\bump-version.ps1 0.5.0
#
# Touches: Cargo.toml (workspace.package.version), Cargo.lock (three workspace
# crates), the Avalonia project (Version/AssemblyVersion/FileVersion) and the
# Inno Setup fallback (#define AppVersion). The .iss is no longer authoritative:
# CI passes /DAppVersion from Cargo.toml, so this only keeps a manual build
# honest. The script does not commit, tag or push — it prints the next commands.
param(
    [Parameter(Mandatory = $true, Position = 0)][string]$Version
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

if ($Version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.]+)?$') {
    throw "'$Version' is not a SemVer version such as 0.5.0 or 0.5.0-rc.1"
}
# AssemblyVersion only accepts up to four numeric fields after the dot.
$numeric = ($Version -split '[-+]')[0]
if ($numeric -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$') {
    throw "cannot derive a numeric assembly version from '$Version'"
}

function Update-File {
    param([string]$Path, [string]$Pattern, [string]$Replacement, [string]$Label)
    $full = Join-Path $root $Path
    $text = Get-Content $full -Raw
    $updated = [regex]::Replace($text, $Pattern, $Replacement)
    if ($updated -eq $text) {
        Write-Host "  unchanged: $Path ($Label)"
        return
    }
    # Preserve the file's existing line endings; WriteAllText with no BOM keeps
    # UTF-8 source files readable by the Rust and .NET toolchains.
    [System.IO.File]::WriteAllText($full, $updated)
    Write-Host "  updated:   $Path ($Label)"
}

Write-Host "version -> $Version"

Update-File 'Cargo.toml' '(?m)^(version\s*=\s*)"[^"]*"' "`$1`"$Version`"" 'workspace.package.version'
Update-File 'desktop/DaVinchi.Desktop/DaVinchi.Desktop.csproj' '<Version>[^<]*</Version>' "<Version>$numeric</Version>" 'Version'
Update-File 'desktop/DaVinchi.Desktop/DaVinchi.Desktop.csproj' '<AssemblyVersion>[^<]*</AssemblyVersion>' "<AssemblyVersion>$numeric.0</AssemblyVersion>" 'AssemblyVersion'
Update-File 'desktop/DaVinchi.Desktop/DaVinchi.Desktop.csproj' '<FileVersion>[^<]*</FileVersion>' "<FileVersion>$numeric.0</FileVersion>" 'FileVersion'
Update-File 'installer/DaVinchiDictator.iss' '(?m)^(#define AppVersion\s*)"[^"]*"' "`$1`"$Version`"" 'AppVersion'

# Cargo.lock records each workspace crate's own version. It is edited directly:
# `cargo metadata` would have to resolve the whole dependency graph, and the
# graph includes Linux-only crates that a Windows machine may never have
# downloaded, so that command fails offline with "failed to download alsa".
$lockPath = Join-Path $root 'Cargo.lock'
$lock = Get-Content $lockPath -Raw
$lockOriginal = $lock
foreach ($crate in 'davinci-core', 'davinci-api', 'davinci-cli') {
    $pattern = '(?m)(\[\[package\]\]\r?\nname = "' + [regex]::Escape($crate) + '"\r?\nversion = ")[^"]*(")'
    $lock = [regex]::Replace($lock, $pattern, '${1}' + $Version + '${2}')
}
foreach ($crate in 'davinci-core', 'davinci-api', 'davinci-cli') {
    $check = [regex]::Match($lock, '\[\[package\]\]\r?\nname = "' + [regex]::Escape($crate) + '"\r?\nversion = "([^"]+)"')
    if ($check.Groups[1].Value -ne $Version) {
        throw "Cargo.lock still pins $crate at '$($check.Groups[1].Value)' instead of '$Version'"
    }
}
if ($lock -ne $lockOriginal) {
    [System.IO.File]::WriteAllText($lockPath, $lock)
    Write-Host '  updated:   Cargo.lock (workspace crates)'
} else {
    Write-Host '  unchanged: Cargo.lock (workspace crates)'
}

$changelog = Get-Content (Join-Path $root 'CHANGELOG.md') -Raw
if ($changelog -notmatch "(?m)^## \[$([regex]::Escape($numeric))\]") {
    Write-Warning "CHANGELOG.md has no '## [$numeric]' section yet — add it before tagging."
}

Write-Host @"

Next:
  cargo test --workspace
  git add -A
  git commit -m "release: $Version"
  git tag -a v$Version -m "DaVinchi Predator Harness $Version"
  git push origin master --follow-tags
"@

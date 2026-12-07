#!/usr/bin/env bash
# Build the Linux .deb package for DaVinchi Predator Harness.
#
# Inputs are the artifacts produced by the normal build:
#   target/release/davinci          Rust runtime (cargo build --release)
#   dist/DaVinchi-Dictator/         published Avalonia GUI (dotnet publish -r linux-x64)
#
# Usage:
#   scripts/package-linux.sh                      # x64, version from Cargo.toml
#   scripts/package-linux.sh --version 0.5.0
#   scripts/package-linux.sh --gui dist/DaVinchi-Dictator --out dist
#   scripts/package-linux.sh --arch arm64
#
# Layout installed by the package (same as releases up to 0.4.x):
#   /opt/davinchi-predator/          GUI + davinci runtime
#   /usr/bin/davinchi-predator       launcher that exports DAVINCI_BIN
#   /usr/share/applications/...      desktop entry
#   /usr/share/icons/hicolor/256x256/apps/...  icon
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION=""
ARCH="x64"
DAVINCI="$ROOT/target/release/davinci"
GUI="$ROOT/dist/DaVinchi-Dictator"
OUT="$ROOT/dist"

while [ $# -gt 0 ]; do
    case "$1" in
        --version) VERSION="$2"; shift 2 ;;
        --arch)    ARCH="$2"; shift 2 ;;
        --davinci) DAVINCI="$2"; shift 2 ;;
        --gui)     GUI="$2"; shift 2 ;;
        --out)     OUT="$2"; shift 2 ;;
        -h|--help) sed -n '2,20p' "${BASH_SOURCE[0]}"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done

# The workspace manifest is the single source of truth for the version.
if [ -z "$VERSION" ]; then
    VERSION="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n1)"
fi
[ -n "$VERSION" ] || { echo "cannot determine version (pass --version)" >&2; exit 1; }

case "$ARCH" in
    x64|x86_64) ARCH="x64"; DEB_ARCH="amd64" ;;
    arm64|aarch64) ARCH="arm64"; DEB_ARCH="arm64" ;;
    *) echo "unsupported --arch: $ARCH (x64 or arm64)" >&2; exit 2 ;;
esac

command -v dpkg-deb >/dev/null || { echo "dpkg-deb is required (apt-get install dpkg)" >&2; exit 1; }
[ -f "$DAVINCI" ] || { echo "missing runtime: $DAVINCI (run: cargo build --release -p davinci-cli)" >&2; exit 1; }
[ -d "$GUI" ] || { echo "missing GUI payload: $GUI (run: dotnet publish ... -r linux-$ARCH)" >&2; exit 1; }
[ -f "$GUI/DaVinchi.Desktop" ] || { echo "missing $GUI/DaVinchi.Desktop" >&2; exit 1; }

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

APP="$STAGE/opt/davinchi-predator"
mkdir -p "$APP" "$STAGE/usr/bin" "$STAGE/usr/share/applications"
mkdir -p "$STAGE/usr/share/icons/hicolor/256x256/apps" "$STAGE/DEBIAN"

# Debug symbols are not useful in a shipped package and roughly double its size.
(cd "$GUI" && tar -cf - --exclude='*.pdb' .) | (cd "$APP" && tar -xf -)
install -m 0755 "$DAVINCI" "$APP/davinci"

cat > "$STAGE/usr/bin/davinchi-predator" <<'LAUNCHER'
#!/bin/sh
export DAVINCI_BIN=/opt/davinchi-predator/davinci
exec /opt/davinchi-predator/DaVinchi.Desktop "$@"
LAUNCHER
chmod 0755 "$STAGE/usr/bin/davinchi-predator"

cat > "$STAGE/usr/share/applications/davinchi-predator.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=DaVinchi Predator Harness
Comment=Native AI agent harness
Exec=davinchi-predator
Icon=davinchi-predator
Terminal=false
Categories=Development;Utility;
DESKTOP

# The icon is cosmetic: keep packaging even when ImageMagick is absent.
# `command -v convert` alone is not enough: on Windows, convert.exe is the
# filesystem conversion tool, not ImageMagick.
LOGO="$ROOT/desktop/DaVinchi.Desktop/Assets/predator-logo.png"
ICON="$STAGE/usr/share/icons/hicolor/256x256/apps/davinchi-predator.png"
icon_tool=""
if [ -f "$LOGO" ]; then
    if command -v convert >/dev/null && convert -version 2>/dev/null | grep -qi imagemagick; then
        icon_tool="convert"
    elif command -v magick >/dev/null && magick -version 2>/dev/null | grep -qi imagemagick; then
        icon_tool="magick"
    fi
fi
if [ -n "$icon_tool" ]; then
    "$icon_tool" "$LOGO" -resize 256x256 "$ICON" || { echo "warning: icon conversion failed" >&2; rm -f "$ICON"; }
fi
if [ ! -f "$ICON" ]; then
    echo "warning: packaging without an icon (ImageMagick not available)" >&2
fi

cat > "$STAGE/DEBIAN/control" <<CONTROL
Package: davinchi-predator-harness
Version: $VERSION
Section: utils
Priority: optional
Architecture: $DEB_ARCH
Maintainer: DaVinchi Predator Harness contributors
Depends: libasound2 | libasound2t64, libx11-6, libice6, libsm6, libfontconfig1
Description: DaVinchi Predator Harness
 Native AI agent harness with local LLM providers, tools, MCP, memory and voice.
CONTROL
chmod 0644 "$STAGE/DEBIAN/control"

mkdir -p "$OUT"
DEB="$OUT/DaVinchi-Predator-Harness-linux-$ARCH.deb"
rm -f "$DEB"
# zstd keeps the archive small and unpacks fast on every current Debian/Ubuntu.
dpkg-deb --root-owner-group -Zzstd --build "$STAGE" "$DEB"

echo "package: $DEB"
ls -lh "$DEB"
if command -v sha256sum >/dev/null; then
    echo "$(sha256sum "$DEB" | cut -d' ' -f1)  $(basename "$DEB")"
fi

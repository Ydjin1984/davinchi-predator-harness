set -e
cd /mnt/e/Dictator/DaVinchi-Dictator
STAGE=/tmp/davinchi-deb
rm -rf "$STAGE"
mkdir -p "$STAGE/DEBIAN"
mkdir -p "$STAGE/opt/davinchi-predator"
mkdir -p "$STAGE/usr/bin"
mkdir -p "$STAGE/usr/share/applications"
mkdir -p "$STAGE/usr/share/icons/hicolor/256x256/apps"
cp -r dist/linux-x64/. "$STAGE/opt/davinchi-predator/"
cp target-linux/release/davinci "$STAGE/opt/davinchi-predator/davinci"
chmod +x "$STAGE/opt/davinchi-predator/DaVinchi.Desktop" "$STAGE/opt/davinchi-predator/davinci"
cat > "$STAGE/DEBIAN/control" <<'EOF'
Package: davinchi-predator-harness
Version: 0.5.0
Section: utils
Priority: optional
Architecture: amd64
Maintainer: DaVinchi Predator Harness contributors
Depends: libasound2, libx11-6, libice6, libsm6, libfontconfig1
Description: DaVinchi Predator Harness
 Native AI agent harness with local LLM providers, tools, MCP, memory and voice.
EOF
printf '#!/bin/sh\nexport DAVINCI_BIN=/opt/davinchi-predator/davinci\nexec /opt/davinchi-predator/DaVinchi.Desktop "$@"\n' > "$STAGE/usr/bin/davinchi-predator"
chmod 755 "$STAGE/usr/bin/davinchi-predator"
cat > "$STAGE/usr/share/applications/davinchi-predator.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=DaVinchi Predator Harness
Comment=Native AI agent harness
Exec=davinchi-predator
Icon=davinchi-predator
Terminal=false
Categories=Development;Utility;
EOF
cp dist/davinchi-predator.png "$STAGE/usr/share/icons/hicolor/256x256/apps/davinchi-predator.png"
chmod 755 "$STAGE/DEBIAN"
chmod 644 "$STAGE/DEBIAN/control"
rm -f dist/DaVinchi-Predator-Harness-linux-x64.deb
dpkg-deb --build --root-owner-group "$STAGE" /mnt/e/Dictator/DaVinchi-Dictator/dist/DaVinchi-Predator-Harness-linux-x64.deb
dpkg-deb -I /mnt/e/Dictator/DaVinchi-Dictator/dist/DaVinchi-Predator-Harness-linux-x64.deb | head -12
ls -la /mnt/e/Dictator/DaVinchi-Dictator/dist/DaVinchi-Predator-Harness-linux-x64.deb

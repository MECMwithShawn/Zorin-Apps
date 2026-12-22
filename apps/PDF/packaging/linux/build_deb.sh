#!/usr/bin/env bash
# Build a .deb from the PyInstaller bundle in dist/axentra.
set -euo pipefail
cd "$(dirname "$0")/../.."
VERSION=$(python3 -c "import tomllib;print(tomllib.load(open('pyproject.toml','rb'))['project']['version'])")
ARCH=$(dpkg --print-architecture)
PKG=build/deb/axentra_${VERSION}_${ARCH}
rm -rf "$PKG"
mkdir -p "$PKG/DEBIAN" "$PKG/opt/axentra" "$PKG/usr/bin" "$PKG/usr/share/applications"
cp -a dist/axentra/. "$PKG/opt/axentra/"
ln -s /opt/axentra/axentra "$PKG/usr/bin/axentra"
cp packaging/linux/axentra.desktop "$PKG/usr/share/applications/"
for s in 16 24 32 48 64 128 256 512; do
  d="$PKG/usr/share/icons/hicolor/${s}x${s}/apps"; mkdir -p "$d"
  cp "packaging/icons/axentra-$s.png" "$d/axentra.png"
done
SIZE=$(du -sk "$PKG" | cut -f1)
cat > "$PKG/DEBIAN/control" <<CTRL
Package: axentra
Version: ${VERSION}
Section: office
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${SIZE}
Depends: libxcb-cursor0, libegl1, libgl1, libfontconfig1, libxkbcommon-x11-0, libdbus-1-3
Recommends: libreoffice-core, ghostscript
Suggests: tesseract-ocr-eng
Maintainer: Axentra <noreply@axentra.invalid>
Homepage: https://github.com/axentra/axentra
Description: Full-featured PDF editor
 View, annotate, edit, organize, fill and create forms, redact, sign,
 convert and OCR PDF documents. No accounts, activation or telemetry.
CTRL
cat > "$PKG/DEBIAN/postinst" <<'POST'
#!/bin/sh
set -e
command -v update-desktop-database >/dev/null && update-desktop-database -q /usr/share/applications || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q /usr/share/icons/hicolor || true
POST
chmod 755 "$PKG/DEBIAN/postinst"
dpkg-deb --root-owner-group --build "$PKG" "dist/axentra_${VERSION}_${ARCH}.deb"
echo "Built dist/axentra_${VERSION}_${ARCH}.deb"

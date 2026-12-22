#!/usr/bin/env bash
# Build an AppImage from dist/axentra. Needs appimagetool on PATH (CI downloads it).
set -euo pipefail
cd "$(dirname "$0")/../.."
VERSION=$(python3 -c "import tomllib;print(tomllib.load(open('pyproject.toml','rb'))['project']['version'])")
APPDIR=build/Axentra.AppDir
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
cp -a dist/axentra/. "$APPDIR/usr/bin/"
cp packaging/linux/axentra.desktop "$APPDIR/axentra.desktop"
cp packaging/linux/axentra.desktop "$APPDIR/usr/share/applications/"
cp packaging/icons/axentra-256.png "$APPDIR/axentra.png"
cp packaging/icons/axentra-256.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/axentra.png"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/axentra" "$@"
RUN
chmod +x "$APPDIR/AppRun"
ARCH=x86_64 appimagetool "$APPDIR" "dist/Axentra-${VERSION}-x86_64.AppImage"

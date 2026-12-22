#!/bin/sh
# Builds axentra-space_<version>-<rev>_amd64.deb. Usage: packaging/build-deb.sh [revision] [outdir]
set -eu
umask 022
cd "$(dirname "$0")/.."
REV=${1:-1}
OUT=${2:-../space-linux}
VER=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cargo build --release --offline
cargo test --release --offline --quiet
ROOT=$(mktemp -d)
chmod 755 "$ROOT"
trap 'rm -rf "$ROOT"' EXIT
install -Dm755 target/release/axentra-space "$ROOT/opt/axentra/space/axentra-space"
echo "$VER-$REV" > "$ROOT/opt/axentra/space/VERSION"
mkdir -p "$ROOT/usr/bin"; ln -s /opt/axentra/space/axentra-space "$ROOT/usr/bin/axentra-space"
install -Dm644 packaging/axentra-space.desktop "$ROOT/usr/share/applications/axentra-space.desktop"
install -Dm644 assets/axentra-space-256.png "$ROOT/usr/share/icons/hicolor/256x256/apps/axentra-space.png"
install -Dm644 assets/axentra-space.svg "$ROOT/usr/share/icons/hicolor/scalable/apps/axentra-space.svg"
install -Dm644 packaging/space.json "$ROOT/usr/share/axentra/command/apps/space.json"
install -Dm644 README.md "$ROOT/usr/share/doc/axentra-space/README.md"
SIZE=$(du -sk --apparent-size "$ROOT" | cut -f1)
mkdir -p "$ROOT/DEBIAN"
cat > "$ROOT/DEBIAN/control" <<CTL
Package: axentra-space
Version: $VER-$REV
Architecture: amd64
Maintainer: Axentra
Installed-Size: $SIZE
Depends: libc6, libgl1, libxkbcommon0, xdg-utils, libglib2.0-bin
Section: utils
Priority: optional
Description: Disk usage viewer with a treemap (Axentra suite)
 Scans a folder in parallel and shows a size-sorted tree, a file-type
 table and a cushion treemap of every file. Items can be opened or moved
 to the Trash.
CTL
mkdir -p "$OUT"
dpkg-deb --root-owner-group --build "$ROOT" "$OUT/axentra-space_${VER}-${REV}_amd64.deb"

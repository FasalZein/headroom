#!/usr/bin/env bash
# Packs a Linux headroom binary into Headroom-<version>-linux-<arch>.AppImage and .tar.gz plus SHA256SUMS
# in <dist-dir>. Both carry headroom.desktop and the 256 px icon (assets/icon/headroom-256.png); the AppImage
# also carries the 512 px one.
# Usage: scripts/package-linux.sh <headroom binary> <version> <x64|arm64> <dist-dir>
# Env: APPIMAGETOOL (appimagetool AppImage) and APPIMAGE_RUNTIME (type2 runtime file), both pinned by
# the release workflow.
set -euo pipefail
[[ $# -eq 4 ]] || { echo 'usage: scripts/package-linux.sh <headroom binary> <version> <x64|arm64> <dist-dir>' >&2; exit 2; }
bin=$1 version=$2 arch=$3 dist=$4
: "${APPIMAGETOOL:?package-linux: set APPIMAGETOOL to the appimagetool AppImage}"
: "${APPIMAGE_RUNTIME:?package-linux: set APPIMAGE_RUNTIME to the type2 runtime file}"
case $arch in
  x64) appimage_arch=x86_64 ;;
  arm64) appimage_arch=aarch64 ;;
  *) echo "package-linux: unknown arch '$arch' (want x64 or arm64)" >&2; exit 2 ;;
esac
[[ -x $bin ]] || { echo "package-linux: no executable at $bin" >&2; exit 1; }
root=$(cd "$(dirname "$0")/.." && pwd)
name="Headroom-$version-linux-$arch"
mkdir -p "$dist"
dist=$(cd "$dist" && pwd)
[[ ! -e "$dist/$name.AppImage" && ! -e "$dist/$name.tar.gz" ]] || { echo "package-linux: $dist already holds $name" >&2; exit 1; }
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

cp "$root/assets/icon/headroom-256.png" "$scratch/headroom.png"
cat >"$scratch/headroom.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Headroom
Comment=Usage limits of your AI subscriptions in the tray
Exec=headroom
Icon=headroom
Terminal=false
Categories=Utility;
StartupNotify=false
DESKTOP

# .tar.gz: one top-level directory with the binary, the desktop file and the icon.
tree="$scratch/$name"
mkdir -p "$tree"
install -m 755 "$bin" "$tree/headroom"
install -m 644 "$scratch/headroom.desktop" "$scratch/headroom.png" "$tree/"
tar -C "$scratch" --owner=0 --group=0 -czf "$dist/$name.tar.gz" "$name"

# AppImage: AppRun is the binary itself (no shell needed at launch).
appdir="$scratch/Headroom.AppDir"
mkdir -p "$appdir/usr/bin" "$appdir/usr/share/applications" "$appdir/usr/share/icons/hicolor/256x256/apps" \
  "$appdir/usr/share/icons/hicolor/512x512/apps"
install -m 755 "$bin" "$appdir/usr/bin/headroom"
ln -s usr/bin/headroom "$appdir/AppRun"
install -m 644 "$scratch/headroom.desktop" "$appdir/headroom.desktop"
install -m 644 "$scratch/headroom.desktop" "$appdir/usr/share/applications/headroom.desktop"
install -m 644 "$scratch/headroom.png" "$appdir/headroom.png"
install -m 644 "$scratch/headroom.png" "$appdir/usr/share/icons/hicolor/256x256/apps/headroom.png"
install -m 644 "$root/assets/icon/headroom-512.png" "$appdir/usr/share/icons/hicolor/512x512/apps/headroom.png"
ln -s headroom.png "$appdir/.DirIcon"
# Extract-and-run: no FUSE needed on the build host.
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=$appimage_arch "$APPIMAGETOOL" --no-appstream --runtime-file "$APPIMAGE_RUNTIME" \
  "$appdir" "$dist/$name.AppImage"
chmod 755 "$dist/$name.AppImage"

(cd "$dist" && sha256sum "$name.AppImage" "$name.tar.gz" >SHA256SUMS && cat SHA256SUMS)

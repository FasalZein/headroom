#!/usr/bin/env bash
# Packs Headroom.app into Headroom-<version>-macos-universal.zip and .dmg plus SHA256SUMS in <dist-dir>.
# Usage: scripts/package-macos.sh <Headroom.app> <version> <dist-dir>
set -euo pipefail
[[ $# -eq 3 ]] || { echo 'usage: scripts/package-macos.sh <Headroom.app> <version> <dist-dir>' >&2; exit 2; }
app=$1 version=$2 dist=$3
[[ -d $app ]] || { echo "package-macos: no app at $app" >&2; exit 1; }
name="Headroom-$version-macos-universal"
mkdir -p "$dist"
[[ ! -e "$dist/$name.zip" && ! -e "$dist/$name.dmg" ]] || { echo "package-macos: $dist already holds $name" >&2; exit 1; }
ditto -c -k --keepParent "$app" "$dist/$name.zip"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
ditto "$app" "$stage/Headroom.app"
ln -s /Applications "$stage/Applications"
# hdiutil on CI runners sometimes fails with "Resource busy"; retry a few times.
for attempt in 1 2 3; do
  if hdiutil create -volname Headroom -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dist/$name.dmg"; then break; fi
  [[ $attempt -lt 3 ]] || { echo 'package-macos: hdiutil create failed 3 times' >&2; exit 1; }
  sleep 5
done
(cd "$dist" && shasum -a 256 "$name.zip" "$name.dmg" >SHA256SUMS && cat SHA256SUMS)

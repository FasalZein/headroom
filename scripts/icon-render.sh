#!/usr/bin/env bash
# Regenerates the committed icon rasters in assets/icon/ from the SVG masters there, so CI and the
# packaging scripts need no rasteriser. Run it after changing an SVG and commit the results.
#   headroom.svg           app icon master (64 px and up)
#   headroom-small.svg     the same art tuned for 16-32 px (thicker surface line and rim)
#   tray.svg, tray-1x.svg  tray glyph, 36 px (@2x) and 18 px (@1x), macOS template (black + alpha)
# Writes: Headroom.icns (16-512 pt, @1x and @2x), headroom.ico (16, 24, 32, 48, 64, 256),
#   headroom-256.png, headroom-512.png (Linux), tray-18.png, tray-36.png.
# Tools: resvg (SVG -> PNG), ImageMagick 7 "magick" (.ico), iconutil (.icns; macOS only).
# A missing resvg or magick runs through nix: nix run nixpkgs#resvg / nixpkgs#imagemagick.
# Usage: scripts/icon-render.sh
set -euo pipefail
[[ $(uname -s) == Darwin ]] || { echo 'icon-render: iconutil (the .icns step) needs macOS.' >&2; exit 1; }
dir=$(cd "$(dirname "$0")/../assets/icon" && pwd)
resvg() { if type -P resvg >/dev/null; then command resvg "$@"; else nix run nixpkgs#resvg -- "$@"; fi; }
magick() { if type -P magick >/dev/null; then command magick "$@"; else nix run nixpkgs#imagemagick -- "$@"; fi; }
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

# png <px> <out>: the small master up to 32 px, the full master above.
png() {
  local src=headroom.svg
  (($1 <= 32)) && src=headroom-small.svg
  resvg -w "$1" -h "$1" "$dir/$src" "$2"
}

set=$scratch/Headroom.iconset
mkdir "$set"
for size in 16 32 128 256 512; do
  png "$size" "$set/icon_${size}x${size}.png"
  png $((size * 2)) "$set/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$set" -o "$dir/Headroom.icns"

for size in 16 24 32 48 64 256; do png "$size" "$scratch/ico-$size.png"; done
# PNG timestamps off, so an unchanged SVG gives unchanged bytes.
magick "$scratch"/ico-{16,24,32,48,64,256}.png -define png:exclude-chunks=date,time "$dir/headroom.ico"

png 256 "$dir/headroom-256.png"
png 512 "$dir/headroom-512.png"
resvg -w 18 -h 18 "$dir/tray-1x.svg" "$dir/tray-18.png"
resvg -w 36 -h 36 "$dir/tray.svg" "$dir/tray-36.png"
ls -l "$dir"

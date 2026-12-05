#!/usr/bin/env bash
# Builds the universal (arm64 + x86_64) Headroom.app, ad-hoc signed, into <out-dir>/Headroom.app.
# Follows Deadbolt's crates/app/scripts/bundle.sh. Usage: scripts/bundle-macos.sh <out-dir>
# Needs both Rust Darwin targets: rustup target add aarch64-apple-darwin x86_64-apple-darwin
set -euo pipefail
[[ $(uname -s) == Darwin ]] || { echo 'bundle-macos: bundling requires macOS.' >&2; exit 1; }
[[ $# -eq 1 ]] || { echo 'usage: scripts/bundle-macos.sh <out-dir>' >&2; exit 2; }
out=$1
[[ $out == /* ]] || out="$PWD/$out"
root=$(cd "$(dirname "$0")/.." && pwd)
app_out="$out/Headroom.app"
[[ ! -e $app_out ]] || { echo "bundle-macos: refusing to replace $app_out" >&2; exit 1; }
cd "$root"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

bundle_id=io.github.fasalzein.headroom
min_macos=12.0
export MACOSX_DEPLOYMENT_TARGET=$min_macos
metadata=$(cargo metadata --no-deps --format-version 1 --locked)
version=$(python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "headroom"))' <<<"$metadata")
target=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])' <<<"$metadata")
# CFBundleVersion must be numeric: X.Y.Z as X*10000 + Y*100 + Z.
build=$(printf '%s\n' "${version%%-*}" | awk -F. '{ print ($1 * 10000) + ($2 * 100) + $3 }')

for arch in aarch64 x86_64; do
  cargo build --release --locked -p headroom --bin headroom --target "$arch-apple-darwin"
done
lipo -create "$target/aarch64-apple-darwin/release/headroom" "$target/x86_64-apple-darwin/release/headroom" \
  -output "$scratch/headroom"

app="$scratch/Headroom.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$scratch/headroom" "$app/Contents/MacOS/Headroom"
chmod 755 "$app/Contents/MacOS/Headroom"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Headroom</string>
<key>CFBundleDisplayName</key><string>Headroom</string>
<key>CFBundleIdentifier</key><string>$bundle_id</string>
<key>CFBundleExecutable</key><string>Headroom</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$build</string>
<key>CFBundleIconFile</key><string>Headroom</string>
<key>LSMinimumSystemVersion</key><string>$min_macos</string>
<key>LSUIElement</key><true/>
<key>NSHighResolutionCapable</key><true/>
<key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"

# Placeholder icon art until Design direction delivers the icon.
swift scripts/icon.swift "$scratch/icon.png"
mkdir "$scratch/Headroom.iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$scratch/icon.png" --out "$scratch/Headroom.iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$scratch/icon.png" --out "$scratch/Headroom.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$scratch/Headroom.iconset" -o "$app/Contents/Resources/Headroom.icns"

# Ad-hoc signature; Developer ID signing happens in the release workflow's sign-macos job.
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
archs=$(lipo -archs "$app/Contents/MacOS/Headroom")
[[ $archs == *arm64* && $archs == *x86_64* ]] || { echo "bundle-macos: binary archs are '$archs', want arm64 and x86_64" >&2; exit 1; }
# Self-check: the bundled binary runs and reports the bundle's version.
[[ $("$app/Contents/MacOS/Headroom" --version) == "headroom $version" ]] || { echo 'bundle-macos: --version self-check failed' >&2; exit 1; }

mkdir -p "$out"
mv "$app" "$app_out"
echo "$app_out"

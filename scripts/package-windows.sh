#!/usr/bin/env bash
# Usage: scripts/package-windows.sh <headroom.exe> <version> <dist-dir>   (Windows runner, Git Bash)
# Builds Headroom-<version>-windows-x64.msi from an already built (and, when signing, signed)
# headroom.exe with cargo-wix and crates/app/wix/main.wxs, and writes <dist-dir>/SHA256SUMS.
# Needs WIX_BIN (from scripts/install-wix.sh) and cargo-wix on PATH.
set -euo pipefail
exe=${1:?usage: package-windows.sh <headroom.exe> <version> <dist-dir>}
version=${2:?missing version}
dist=${3:?missing dist dir}
: "${WIX_BIN:?set WIX_BIN to the WiX Toolset 3 bin folder (scripts/install-wix.sh)}"
[[ -f $exe ]] || { echo "package-windows: no file at $exe" >&2; exit 1; }
[[ $(basename "$exe") == headroom.exe ]] || { echo "package-windows: main.wxs expects headroom.exe, got $exe" >&2; exit 1; }

cd "$(dirname "$0")/.."
mkdir -p "$dist"
name="Headroom-$version-windows-x64.msi"
bin_dir=$(cd "$(dirname "$exe")" && pwd)
# Windows Installer orders only major.minor.build: betas map below their release (headroom_core::update::msi_version).
msi_version=$(cargo run -q --locked -p headroom-core --example msi_version -- "$version")
cargo wix --package headroom --no-build --nocapture --install-version "$msi_version" \
  --bin-path "$(cygpath -w "$WIX_BIN")" \
  --target-bin-dir "$(cygpath -w "$bin_dir")" \
  --output "$(cygpath -w "$dist/$name")"
[[ -s $dist/$name ]] || { echo "package-windows: cargo wix made no $dist/$name" >&2; exit 1; }
(cd "$dist" && sha256sum "$name" >SHA256SUMS && cat SHA256SUMS)

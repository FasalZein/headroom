#!/usr/bin/env bash
# Usage: scripts/install-wix.sh <dir>   (Windows runner, Git Bash)
# Installs the pinned packaging tools for scripts/package-windows.sh: cargo-wix and the WiX Toolset 3
# binaries (cargo-wix 0.3 drives WiX 3's candle.exe and light.exe). Prints nothing else on stdout
# than the WiX bin folder; export it as WIX_BIN.
set -euo pipefail
dir=${1:?usage: install-wix.sh <dir>}
wix_url=https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314-binaries.zip
wix_sha256=6ac824e1642d6f7277d0ed7ea09411a508f6116ba6fae0aa5f2c7daa2ff43d31

cargo install cargo-wix --version 0.3.9 --locked >&2
mkdir -p "$dir"
curl -fsSL -o "$dir/wix.zip" "$wix_url"
echo "$wix_sha256  $dir/wix.zip" | sha256sum -c - >&2
unzip -q -o "$dir/wix.zip" -d "$dir/bin"
[[ -f $dir/bin/candle.exe && -f $dir/bin/light.exe ]] || { echo "install-wix: no candle.exe/light.exe in $wix_url" >&2; exit 1; }
echo "$dir/bin"

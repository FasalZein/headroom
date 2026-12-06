#!/usr/bin/env bash
# Kit tooltip: opens Settings → Add account, rests the pointer on the first Sign in tile and
# screenshots the window before 400 ms (no bubble) and after (the bubble "Sign in to Codex").
# Usage: scripts/e2e-tooltip-macos.sh <out-dir>
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?out dir}
mkdir -p "$out"
cargo build -q -p headroom --features test-endpoints
swiftc -O -o "$TMPDIR/hr-window-id" scripts/window-id.swift 2>/dev/null
swiftc -O -o "$TMPDIR/hr-window-bounds" scripts/window-bounds.swift 2>/dev/null
swiftc -O -o "$TMPDIR/hr-move" scripts/move.swift 2>/dev/null
tmp=$(mktemp -d)
mkdir -p "$tmp/home" "$tmp/root"
isolated "$tmp/home" RUNE_DIRS_ROOT="$tmp/root" HEADROOM_APPEARANCE=light HEADROOM_TEST_SETTINGS=add \
  RUNE_PERF_WARN=0 ./target/debug/headroom >"$tmp/app.log" 2>&1 &
app=$!
trap 'kill $app 2>/dev/null || true' EXIT
id=""
for _ in $(seq 1 100); do id=$("$TMPDIR/hr-window-id" "$app" || true); [ -n "$id" ] && break; sleep 0.2; done
[ -n "$id" ] || { echo "no Settings window"; tail -20 "$tmp/app.log"; exit 1; }
sleep 2
read -r x y w h < <("$TMPDIR/hr-window-bounds" "$app")
echo "window $x $y $w $h"
# First Sign in tile: sheet left edge (w-480)/2 + 20 inset + ~60; row ~y 250 under the title bar.
tx=$((x + (w - 480) / 2 + 80)); ty=$((y + 250))
"$TMPDIR/hr-move" 5 5
sleep 0.3
"$TMPDIR/hr-move" "$tx" "$ty"
sleep 0.15
screencapture -x -o -l "$id" "$out/tooltip-before.png"
sleep 1.2
screencapture -x -o -l "$id" "$out/tooltip-open.png"
echo "captured $out/tooltip-before.png $out/tooltip-open.png (pointer at $tx,$ty)"
cp "$tmp/app.log" "$out/app.log"

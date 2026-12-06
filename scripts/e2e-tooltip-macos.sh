#!/usr/bin/env bash
# Kit tooltip: opens Settings → Add account, makes the window key (frontmost + a title-bar
# click, as e2e-settings-actions does), rests the pointer on the first Sign in tile (two moves),
# and screenshots before and 600 ms after. Asserts the bubble: the after shot has a solid block
# of the tooltip fill (light ink) that the before shot lacks (scripts/tooltip-pixels.py).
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
swiftc -O -o "$TMPDIR/hr-click" scripts/click.swift 2>/dev/null
tmp=$(mktemp -d)
mkdir -p "$tmp/home" "$tmp/root"
isolated "$tmp/home" RUNE_DIRS_ROOT="$tmp/root" HEADROOM_APPEARANCE=light HEADROOM_TEST_SETTINGS=add \
  RUNE_PERF_WARN=0 ./target/debug/headroom >"$tmp/app.log" 2>&1 &
app=$!
trap 'kill $app 2>/dev/null || true; cp "$tmp/app.log" "$out/app.log" 2>/dev/null || true' EXIT
id=""
for _ in $(seq 1 100); do id=$("$TMPDIR/hr-window-id" "$app" || true); [ -n "$id" ] && break; sleep 0.2; done
[ -n "$id" ] || { echo "no Settings window"; tail -20 "$tmp/app.log"; exit 1; }
sleep 2
read -r x y w h < <("$TMPDIR/hr-window-bounds" "$app")
echo "window $x $y $w $h"
# Key window: frontmost, then a click on the title bar (no control there).
osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $app) to true" >/dev/null
"$TMPDIR/hr-click" "$((x + w - 60))" "$((y + 12))"
sleep 0.5
# First Sign in tile (Codex): sheet left edge (w-480)/2 + 20 inset, first grid row.
tx=$((x + (w - 480) / 2 + 80)); ty=$((y + 32 + 156))
"$TMPDIR/hr-move" "$((x + 20))" "$((y + h - 20))"
sleep 0.3
screencapture -x -o -t bmp -l "$id" "$tmp/before.bmp"
"$TMPDIR/hr-move" "$tx" "$ty"
sleep 0.1
"$TMPDIR/hr-move" "$((tx + 2))" "$((ty + 1))"
sleep 0.6
screencapture -x -o -t bmp -l "$id" "$tmp/after.bmp"
sips -s format png "$tmp/before.bmp" --out "$out/tooltip-before.png" >/dev/null
sips -s format png "$tmp/after.bmp" --out "$out/tooltip-open.png" >/dev/null
echo "pointer at $tx,$ty; shots $out/tooltip-before.png $out/tooltip-open.png"
# The "Sign in to Codex" bubble at 1x measured 1715 new ink pixels on the CI runner (run 47643046678);
# text alone adds none (it is in both shots).
python3 scripts/tooltip-pixels.py "$tmp/before.bmp" "$tmp/after.bmp" 800

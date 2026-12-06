#!/usr/bin/env bash
# Priority tab and the limit menu on macOS against the fake Codex server (5-hour at 91%): the popup
# opens on Priority (Default Tab) with the 5-hour under Running out; a click on "All usage" shows the
# Provider list; a right-click on a limit row opens its menu and "Pin to Priority" stores the pin
# (limit_prefs, migration 15); back on Priority the limit is under Pinned. Captures each state.
#
#   scripts/e2e-priority-macos.sh <out-dir>
#
# Points are searched (the header can wrap) until the app logs the action. CI only (e2e-env.sh).
set -euo pipefail
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-priority-macos.sh <out-dir>}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
bin=$tmp/bin
mkdir -p "$bin"
swiftc -O -o "$bin/window-id" scripts/window-id.swift 2>/dev/null
swiftc -O -o "$bin/window-bounds" scripts/window-bounds.swift 2>/dev/null
swiftc -O -o "$bin/click" scripts/click.swift 2>/dev/null
swiftc -O -o "$bin/key" scripts/key.swift 2>/dev/null
cat > "$tmp/rclick.swift" <<'EOF'
import CoreGraphics
import Foundation
let a = CommandLine.arguments
let p = CGPoint(x: Double(a[1])!, y: Double(a[2])!)
CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .right)!.post(tap: .cghidEventTap)
usleep(150000)
for t in [CGEventType.rightMouseDown, .rightMouseUp] {
  CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: .right)!.post(tap: .cghidEventTap)
  usleep(50000)
}
EOF
swiftc -O -o "$bin/rclick" "$tmp/rclick.swift" 2>/dev/null
port=$((20000 + RANDOM % 20000))
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
fail() { echo "e2e: FAIL $*"; cp "$tmp/app.log" "$out/app.log" 2>/dev/null || true; exit 1; }

now=$(date +%s)
mkdir -p "$tmp/srv" "$tmp/codex" "$tmp/home" "$tmp/root"
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
printf '%s' '{"status":200,"used":91,"weekly":40}' > "$tmp/srv/control.json"
python3 scripts/fake-codex-server.py "$port" "$tmp/srv" &
pids+=($!)

app=
start() {
  isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$port" HEADROOM_APPEARANCE=light \
    HEADROOM_TEST_KEEP_POPUP=1 RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!
  pids+=("$app")
  sleep 3
}
P() { printf 'tell application "System Events" to tell (first process whose unix id is %s)' "$app"; }
open_popup() {
  for _ in $(seq 20); do
    osascript -e "$(P) to click menu bar item 1 of menu bar 1" >/dev/null 2>&1 && { sleep 2; return; }
    sleep 0.5
  done
  fail "cannot click the tray item of pid $app"
}
ensure_open() { [ -n "$("$bin/window-id" "$app")" ] || open_popup; }
shoot() {
  local id
  ensure_open
  id=$("$bin/window-id" "$app")
  [ -n "$id" ] || fail "no popup window for $1"
  screencapture -x -o -l "$id" "$out/$1"
  echo "e2e: $out/$1"
}
flips() { grep -c "headroom: display $1" "$tmp/app.log" || true; }
# Clicks column x of the first limit row (searching its y) until the app logs one more flip of $2.
flip_at() { # <x> <Reset|Amount>
  local before x y w h
  before=$(flips "$2")
  for dy in $(seq 100 8 200); do
    ensure_open
    read -r x y w h < <("$bin/window-bounds" "$app")
    "$bin/click" "$((x + $1))" "$((y + dy))"
    sleep 0.7
    [ "$(flips "$2")" -gt "$before" ] && { echo "e2e: $2 flipped at y $dy"; return; }
  done
  fail "no $2 flip from clicks at x $1"
}
db() { sqlite3 "$(find "$tmp/root" -name state.sqlite3 | head -1)" "$1"; }
logged() { grep -c "$1" "$tmp/app.log" || true; }
# Clicks (x, y) for y in a range until the log gains a line matching $4.
click_until() { # <x> <y0> <y1> <pattern>
  local before x y w h
  before=$(logged "$4")
  for dy in $(seq "$2" 6 "$3"); do
    ensure_open
    read -r x y w h < <("$bin/window-bounds" "$app")
    "$bin/click" "$((x + $1))" "$((y + dy))"
    sleep 0.8
    [ "$(logged "$4")" -gt "$before" ] && { echo "e2e: '$4' at y $dy"; tab_y=$dy; return; }
  done
  fail "no '$4' from clicks at x $1, y $2..$3"
}

start
open_popup
shoot priority-0-opens-on-priority.png
click_until 117 60 130 "headroom: tab all_usage"
shoot priority-1-all-usage.png
# Right-click down the limit rows (label column); the native menu's first item is "Pin to Priority".
pinned=
for dy in $(seq $((tab_y + 50)) 8 $((tab_y + 140))); do
  ensure_open
  read -r x y w h < <("$bin/window-bounds" "$app")
  "$bin/rclick" "$((x + 50))" "$((y + dy))"
  sleep 1
  "$bin/key" "$app" 125; sleep 0.3; "$bin/key" "$app" 36; sleep 1
  if [ "$(logged 'limit menu .* Pin(true)')" -gt 0 ]; then pinned=1; echo "e2e: pinned from y $dy"; break; fi
done
[ -n "$pinned" ] || fail "the limit menu never pinned"
[ "$(db 'SELECT count(*) FROM limit_prefs WHERE pinned = 1')" = 1 ] || fail "limit pin not stored"
click_until 50 "$tab_y" "$tab_y" "headroom: tab priority"
shoot priority-2-pinned.png
cp "$tmp/app.log" "$out/app.log"
echo "e2e: PASS priority + limit menu"

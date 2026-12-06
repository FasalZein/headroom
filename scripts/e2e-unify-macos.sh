#!/usr/bin/env bash
# Unify Accounts in the popup on macOS: a fake Proxy Hub (scripts/fake-cliproxy-server.py with
# CLIPROXY_SECOND_CODEX=1) lists two enabled Codex logins, each with its own Reset Credits (codex-hub
# b2: 1, codex-two e5: 2), plus a disabled one. All usage shows three Codex cards (the test build's
# "headroom: test popup ... cards=" line); right-click the Codex header, "Unify accounts" stores
# display_prefs.unify_codex = 1 and the Codex section shows two: the two read logins as one card,
# the disabled login on its own (an Account whose read failed is never merged). On that card, codex-two's "2 reset credits" row → its
# first Use → Reset now spends exactly one credit, codex-two's soonest one (the fake hub logs
# auth_index e5, credit e5-credit_0), none of codex-hub's. After a restart the card is still one.
# Captures each state.
#
#   scripts/e2e-unify-macos.sh <out-dir>
#
# CI only (e2e-env.sh).
set -euo pipefail
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-unify-macos.sh <out-dir>}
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
swiftc -O -o "$bin/ocr-find" scripts/ocr-find.swift 2>/dev/null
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

mkdir -p "$tmp/hub" "$tmp/empty" "$tmp/home" "$tmp/root"
echo e2e-management-key >"$tmp/hub/key"
CLIPROXY_SECOND_CODEX=1 python3 scripts/fake-cliproxy-server.py "$port" "$tmp/hub" &
pids+=($!)
sleep 1

app=
start() {
  isolated "$tmp/empty" CODEX_HOME="$tmp/empty" GROK_HOME="$tmp/empty" CLAUDE_CONFIG_DIR="$tmp/empty" \
    HEADROOM_CURSOR_BASE_URL=http://127.0.0.1:9 HEADROOM_APPEARANCE=light HEADROOM_TEST_KEEP_POPUP=1 \
    HEADROOM_TEST_PROXY_HUB_URL="http://127.0.0.1:$port" HEADROOM_TEST_PROXY_HUB_KEY=e2e-management-key \
    RUNE_CREDENTIALS=memory RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!
  pids+=("$app")
  for _ in $(seq 60); do
    f=$(find "$tmp/root" -name usage-feed.json 2>/dev/null | head -1 || true)
    [ -n "$f" ] && grep -q 'acct-e2e-2' "$f" && break
    sleep 0.5
  done
  sleep 2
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

# The Codex card count in the popup's latest test line (cards=claude:1,codex:2,...).
codex_cards() { grep 'headroom: test popup ' "$tmp/app.log" | tail -1 | grep -o 'codex:[0-9]*' | cut -d: -f2; }
# Clicks the text $1 (Vision OCR of a fresh popup screenshot, at or below y $2) in the popup.
click_text() { # <text> [min-y] <shot name>
  local xy x y w h
  shoot "$3"
  xy=($("$bin/ocr-find" "$out/$3" "$1" "${2:-0}")) || fail "no '$1' in $3"
  read -r x y w h < <("$bin/window-bounds" "$app")
  "$bin/click" "$((x + xy[0]))" "$((y + xy[1]))"
  sleep 2
  echo "e2e: clicked '$1' at ${xy[*]}"
  text_y=${xy[1]}
}
spends() { cat "$tmp/hub/spends.log" 2>/dev/null || true; }

start
open_popup
click_until 117 60 130 "headroom: tab all_usage"
shoot unify-0-separate.png
[ "$(codex_cards)" = 3 ] || fail "expected 3 Codex cards before Unify, got '$(codex_cards)'"
# Right-click down the list; where the Codex header's menu opened, pick its 3rd item (Unify); where
# another menu opened, Escape closes it (an Escape with no menu would close the popup).
unified=
for dy in $(seq $((tab_y + 30)) 8 600); do
  ensure_open
  read -r x y w h < <("$bin/window-bounds" "$app")
  [ "$dy" -lt "$((h - 40))" ] || break
  before=$(logged 'provider menu open codex')
  opened=$(logged 'menu open')
  "$bin/rclick" "$((x + 60))" "$((y + dy))"
  sleep 1
  if [ "$(logged 'provider menu open codex')" -gt "$before" ]; then
    for _ in 1 2 3; do "$bin/key" "$app" 125; sleep 0.2; done
    "$bin/key" "$app" 36; sleep 1.5
    [ "$(logged 'provider menu codex Unify(true)')" -gt 0 ] && { unified=1; echo "e2e: unified from y $dy"; break; }
  elif [ "$(logged 'menu open')" -gt "$opened" ]; then
    "$bin/key" "$app" 53; sleep 0.5
  fi
done
[ -n "$unified" ] || fail "Unify accounts never picked from the Codex menu"
[ "$(db 'SELECT unify_codex FROM display_prefs')" = 1 ] || fail "unify_codex not stored"
shoot unify-1-one-card.png
[ "$(codex_cards)" = 2 ] || fail "expected 2 Codex cards after Unify (merged + disabled), got '$(codex_cards)'"
echo "e2e: ok Codex cards 3 -> 2 (the two read logins merged)"
# Spend on the merged card: codex-two's credits (2), its first (soonest) Use, Reset now.
click_text "2 reset credits" 0 unify-2a-credits.png
row_y=$text_y
for _ in $(seq 20); do grep -q 'rate-limit-reset-credits' "$tmp/hub/requests.log" && break; sleep 0.5; done
sleep 1
click_text "Use" "$row_y" unify-2b-credit-list.png
click_text "Reset now" 0 unify-2c-confirm.png
for _ in $(seq 20); do [ -n "$(spends)" ] && break; sleep 0.5; done
sleep 2
shoot unify-2d-spent.png
echo "e2e: spends: $(spends)"
[ "$(spends | wc -l | tr -d ' ')" = 1 ] || fail "expected exactly one spend, got: $(spends)"
python3 -c 'import json,sys; s=json.loads(open(sys.argv[1]).readline()); assert s == {"auth_index": "e5", "credit_id": "e5-credit_0"}, s' "$tmp/hub/spends.log" \
  || fail "the spend did not use codex-two's soonest credit: $(spends)"
echo "e2e: ok Use on the merged card spent codex-two's credit e5-credit_0 only"
kill "$app"; sleep 1
start
open_popup
click_until 117 60 130 "headroom: tab all_usage"
shoot unify-3-after-restart.png
[ "$(db 'SELECT unify_codex FROM display_prefs')" = 1 ] || fail "unify_codex lost on restart"
[ "$(codex_cards)" = 2 ] || fail "expected 2 Codex cards after the restart, got '$(codex_cards)'"
cp "$tmp/app.log" "$out/app.log"
echo "e2e: PASS unify"

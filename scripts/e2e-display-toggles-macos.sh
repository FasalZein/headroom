#!/usr/bin/env bash
# Display toggles in the popup (OpenUsage parity, headroom::interact) on macOS against the fake Codex
# server: click a reset time (every row flips countdown -> exact time), click an amount (left ->
# used), the footer More menu's Privacy Mode (names masked), each stored in display_prefs and still
# applied after a restart. Captures the popup per state.
#
#   scripts/e2e-display-toggles-macos.sh <out-dir>
#
# Click points are popup points (360 wide): amount column x 254, reset column x 324; the first limit
# row's y is searched from 100 to 200 until the app logs the flip. CI only (e2e-env.sh).
set -euo pipefail
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-display-toggles-macos.sh <out-dir>}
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

start
open_popup
shoot toggles-0-default.png
flip_at 324 Reset
shoot toggles-1-exact-time.png
[ "$(db 'SELECT reset_display FROM display_prefs')" = exact_time ] || fail "reset_display not stored"
flip_at 254 Amount
shoot toggles-2-used.png
[ "$(db 'SELECT amount_display FROM display_prefs')" = used ] || fail "amount_display not stored"
# Footer More (x 331, 22 pt above the bottom) opens the native menu; Down + Return picks Privacy Mode.
for _ in 1 2 3; do
  ensure_open
  read -r x y w h < <("$bin/window-bounds" "$app")
  "$bin/click" "$((x + 331))" "$((y + h - 22))"
  sleep 1
  "$bin/key" "$app" 125; sleep 0.3; "$bin/key" "$app" 36; sleep 1
  [ "$(flips Privacy)" -gt 0 ] && break
done
[ "$(flips Privacy)" -gt 0 ] || fail "Privacy Mode never switched"
shoot toggles-3-privacy.png
[ "$(db 'SELECT privacy_mode FROM display_prefs')" = 1 ] || fail "privacy_mode not stored"
kill "$app"; sleep 1
start
open_popup
shoot toggles-4-after-restart.png
grep -c "headroom: display" "$tmp/app.log"
cp "$tmp/app.log" "$out/app.log"
echo "e2e: PASS display toggles"

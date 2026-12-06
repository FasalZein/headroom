#!/usr/bin/env bash
# End-to-end flow for the designed tray popup (#21) on macOS: drives the app against the fake Codex
# server through every popup state and screenshots each in light and dark (HEADROOM_APPEARANCE,
# test-endpoints builds only), then checks Escape and an outside click close the popup.
#
#   scripts/e2e-popup-macos.sh <out-dir>
#
# Needs Accessibility and Screen Recording permission. Other Headroom runs may be up: the app is
# addressed by pid. HOME is an empty directory and RUNE_DIRS_ROOT a temp dir, so no real login or
# app data is touched. The token in the fake login is not a real token.
set -euo pipefail
out=${1:?usage: scripts/e2e-popup-macos.sh <out-dir>}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
port=$((20000 + RANDOM % 20000))
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT

now=$(date +%s)
mkdir -p "$tmp/srv" "$tmp/codex" "$tmp/nocodex" "$tmp/home"
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
control() { printf '%s' "$1" > "$tmp/srv/control.json"; }
control '{"status":200,"used":42,"weekly":88}'
python3 scripts/fake-codex-server.py "$port" "$tmp/srv" &
pids+=($!)

app=
start() { # <mode> <codex-home> [server-url]
  local root="$tmp/root-$RANDOM"
  HOME="$tmp/home" CODEX_HOME="$2" HEADROOM_CODEX_BASE_URL="${3:-http://127.0.0.1:$port}" HEADROOM_APPEARANCE="$1" \
    RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$root" ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!
  pids+=("$app")
  sleep 3
}
item_x() {
  osascript -e "tell application \"System Events\" to tell (first process whose unix id is $app) to get position of menu bar item 1 of menu bar 1" | cut -d, -f1 | tr -d ' '
}
open_popup() {
  osascript -e "tell application \"System Events\" to tell (first process whose unix id is $app) to click menu bar item 1 of menu bar 1" >/dev/null
  sleep "${1:-1.5}"
}
windows() {
  osascript -e "tell application \"System Events\" to tell (first process whose unix id is $app) to count windows"
}
shoot() { # <png>
  local x
  x=$(item_x)
  screencapture -x -R "$((x - 200)),0,420,520" "$1"
  echo "e2e: $1"
}
stop() { kill "$app" 2>/dev/null || true; wait "$app" 2>/dev/null || true; }

for mode in light dark; do
  control '{"status":200,"used":42,"weekly":88}'
  start "$mode" "$tmp/codex"; open_popup; shoot "$out/populated-$mode.png"
  control '{"status":200,"used":97,"weekly":12}'; open_popup 0.3; osascript -e 'tell application "System Events" to key code 53'; sleep 0.3
  open_popup; shoot "$out/critical-$mode.png"
  control '{"status":200,"used":12,"weekly":30}'; open_popup 0.3; osascript -e 'tell application "System Events" to key code 53'; sleep 0.3
  open_popup; shoot "$out/all-clear-$mode.png"
  control '{"status":401}'; osascript -e 'tell application "System Events" to key code 53'; sleep 0.3
  open_popup; shoot "$out/login-expired-$mode.png"; stop

  control '{"status":429,"retry_after":600}'
  start "$mode" "$tmp/codex"; open_popup; shoot "$out/backing-off-$mode.png"; stop
  control '{"status":200,"shape":"changed"}'
  start "$mode" "$tmp/codex"; open_popup; shoot "$out/unexpected-$mode.png"; stop
  start "$mode" "$tmp/codex" "http://127.0.0.1:9"; open_popup; shoot "$out/offline-$mode.png"; stop
  start "$mode" "$tmp/nocodex"; open_popup; shoot "$out/no-accounts-$mode.png"; stop

  control '{"status":200,"used":42,"weekly":88,"delay":8}'
  start "$mode" "$tmp/codex"; open_popup 0.8; shoot "$out/first-fetch-$mode.png"
  sleep 9
  control '{"status":200,"used":42,"weekly":88,"primary_reset_in":4}'
  osascript -e 'tell application "System Events" to key code 53'; sleep 0.3; open_popup 0.3
  osascript -e 'tell application "System Events" to key code 53'; sleep 9
  control '{"status":200,"used":42,"weekly":88,"delay":8}'
  open_popup 1.5; shoot "$out/refreshing-reset-passed-$mode.png"; stop
done

# Closing: Escape, then a click outside (on the desktop corner).
control '{"status":200,"used":42,"weekly":88}'
start light "$tmp/codex"; open_popup
echo "e2e: windows while open: $(windows)"
osascript -e 'tell application "System Events" to key code 53'; sleep 0.8
echo "e2e: windows after Escape: $(windows)"
open_popup
echo "e2e: windows open again: $(windows)"
osascript -e 'tell application "System Events" to click at {5, 700}' >/dev/null 2>&1 || true; sleep 0.8
echo "e2e: windows after outside click: $(windows)"
stop
grep -c 'wham/usage' "$tmp/srv/requests.log" | sed 's/^/e2e: usage reads served: /'
cp "$tmp/app.log" "$out/app.log"

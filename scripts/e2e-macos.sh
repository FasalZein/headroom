#!/usr/bin/env bash
# End-to-end check of the tray popup on macOS (ticket #2), without a live Provider:
# builds the app with the test-only endpoint override, serves a wham/usage response from a local
# fake server, starts the app with a fake Codex login, clicks the tray icon through System Events
# and screenshots the popup.
#
#   scripts/e2e-macos.sh <out-dir>
#
# States captured: accounts.png (a Codex Account with two Usage Windows), no-login.png (no Codex
# login: "No Accounts found"). Needs Accessibility and Screen Recording permission for the
# terminal. The token in the fake login is not a real token.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-macos.sh <out-dir>}
mkdir -p "$out"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT

now=$(date +%s)
mkdir -p "$tmp/srv/backend-api/wham" "$tmp/codex" "$tmp/empty"
cat > "$tmp/srv/backend-api/wham/usage" <<EOF
{"plan_type":"plus","rate_limit":{"allowed":true,"limit_reached":false,
 "primary_window":{"used_percent":42,"limit_window_seconds":18000,"reset_at":$((now + 3 * 3600 + 12 * 60))},
 "secondary_window":{"used_percent":7,"limit_window_seconds":604800,"reset_at":$((now + 4 * 86400))}}}
EOF
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
python3 -m http.server 8765 --bind 127.0.0.1 --directory "$tmp/srv" >"$tmp/srv.log" 2>&1 &
pids+=($!)

shoot() { # <codex-home> <png>
  isolated "$tmp/home" CODEX_HOME="$1" HEADROOM_CODEX_BASE_URL=http://127.0.0.1:8765 RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" \
    ./target/debug/headroom >"$tmp/app.log" 2>&1 &
  local app=$!
  pids+=("$app")
  sleep 4
  local pos
  pos=$(osascript -e 'tell application "System Events" to tell process "headroom" to get position of menu bar item 1 of menu bar 1')
  osascript -e 'tell application "System Events" to tell process "headroom" to click menu bar item 1 of menu bar 1' >/dev/null
  sleep 1.5
  local x=${pos%%,*}
  # Only the popup: 360 points wide, centred under the 40-point status item.
  screencapture -x -R "$((x + 20 - 190)),0,380,200" "$2"
  cat "$tmp/app.log"
  kill "$app"
  wait "$app" 2>/dev/null || true
}
shoot "$tmp/codex" "$out/accounts.png"
grep -q 'GET /backend-api/wham/usage' "$tmp/srv.log" && echo "e2e: fake server answered wham/usage"
shoot "$tmp/empty" "$out/no-login.png"
echo "e2e: screenshots in $out"

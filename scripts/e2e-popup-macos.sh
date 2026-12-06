#!/usr/bin/env bash
# End-to-end flow for the designed tray popup (#21) on macOS: drives the app against the fake Codex
# server through every popup state and captures the popup window alone (screencapture -l, so other
# apps' windows cannot cover it) in light and dark (HEADROOM_APPEARANCE, test-endpoints builds
# only), then checks Escape and an outside click close the popup.
#
#   scripts/e2e-popup-macos.sh <out-dir> [state ...]
#
# A popup open reads again only when the last read is over 30 s old (refresh POPUP_FRESH_SECS), so
# each state starts its own app run, and a state that needs an earlier reading waits 31 s.
# Needs Accessibility and Screen Recording permission. Other Headroom runs may be up: the app is
# addressed by pid. HOME is an empty directory and RUNE_DIRS_ROOT a temp dir, so no real login or
# app data is touched. The token in the fake login is not a real token.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-popup-macos.sh <out-dir> [state ...]}
shift
states=("$@")
[ ${#states[@]} -gt 0 ] || states=(populated critical all-clear login-expired backing-off unexpected offline no-accounts first-fetch refreshing-reset-passed)
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
swiftc -O -o "$TMPDIR/hr-window-id" scripts/window-id.swift 2>/dev/null
swiftc -O -o "$TMPDIR/hr-click" scripts/click.swift 2>/dev/null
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
  local root="${ROOT:-$tmp/root-$RANDOM}"
  isolated "$tmp/home" CODEX_HOME="$2" HEADROOM_CODEX_BASE_URL="${3:-http://127.0.0.1:$port}" HEADROOM_APPEARANCE="$1" \
    RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$root" ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!
  pids+=("$app")
  sleep 3
}
P() { printf 'tell application "System Events" to tell (first process whose unix id is %s)' "$app"; }
open_popup() { osascript -e "$(P) to click menu bar item 1 of menu bar 1" >/dev/null; sleep "${1:-1.5}"; }
windows() { osascript -e "$(P) to count windows"; }
escape() { osascript -e 'tell application "System Events" to key code 53'; sleep 0.6; }
shoot() { # <png>
  local id
  for _ in $(seq 10); do
    id=$("$TMPDIR/hr-window-id" "$app")
    [ -n "$id" ] && break
    sleep 0.3
  done
  [ -n "$id" ] || { echo "e2e: FAIL no popup window for $1"; return 1; }
  screencapture -x -o -l "$id" "$1"
  echo "e2e: $1"
}
stop() { kill "$app" 2>/dev/null || true; wait "$app" 2>/dev/null || true; }

state() { # <name> <mode>
  local png="$out/$1-$2.png"
  case $1 in
  populated)
    # A Renewal Date 13 days ahead, written to the state store between two runs ("Renews … · 13d").
    control '{"status":200,"used":42,"weekly":88}'
    export ROOT="$tmp/renew-$2"; start "$2" "$tmp/codex"
    db="$ROOT/data/io.github.fasalzein.headroom/state.sqlite3"
    for _ in $(seq 30); do [ -s "$db" ] && break; sleep 0.5; done
    stop
    sqlite3 "$db" \
      "INSERT INTO renewal_dates VALUES ('codex:acct-e2e', '$(date -v+13d +%F)', 'monthly')"
    start "$2" "$tmp/codex"; unset ROOT; open_popup; shoot "$png" ;;
  critical) control '{"status":200,"used":97,"weekly":12}'; start "$2" "$tmp/codex"; open_popup; shoot "$png" ;;
  all-clear) control '{"status":200,"used":12,"weekly":30}'; start "$2" "$tmp/codex"; open_popup; shoot "$png" ;;
  login-expired)
    control '{"status":200,"used":42,"weekly":88}'; start "$2" "$tmp/codex"
    control '{"status":401}'; sleep 31; open_popup 2; shoot "$png" ;;
  backing-off) control '{"status":429,"retry_after":600}'; start "$2" "$tmp/codex"; open_popup; shoot "$png" ;;
  unexpected) control '{"status":200,"shape":"changed"}'; start "$2" "$tmp/codex"; open_popup; shoot "$png" ;;
  offline) start "$2" "$tmp/codex" "http://127.0.0.1:9"; open_popup; shoot "$png" ;;
  no-accounts) start "$2" "$tmp/nocodex"; open_popup; shoot "$png" ;;
  first-fetch) control '{"status":200,"used":42,"weekly":88,"delay":8}'; start "$2" "$tmp/codex"; open_popup 1; shoot "$png" ;;
  refreshing-reset-passed)
    control '{"status":200,"used":42,"weekly":88,"primary_reset_in":20}'; start "$2" "$tmp/codex"
    control '{"status":200,"used":42,"weekly":88,"delay":10}'; sleep 31; open_popup 1.5; shoot "$png" ;;
  esac
  stop
}
for mode in light dark; do
  for s in "${states[@]}"; do state "$s" "$mode"; done
done

# Closing: Escape, then a click outside the popup (below it, on the desktop or another app).
control '{"status":200,"used":42,"weekly":88}'
start light "$tmp/codex"
open_popup; echo "e2e: windows while open: $(windows)"
escape; echo "e2e: windows after Escape: $(windows)"
open_popup; echo "e2e: windows open again: $(windows)"
y=$(osascript -e "$(P) to get position of menu bar item 1 of menu bar 1" | cut -d, -f1 | tr -d ' ')
"$TMPDIR/hr-click" "$((y > 600 ? y - 500 : y + 600))" 800; sleep 0.8
echo "e2e: windows after outside click: $(windows)"
stop
echo "e2e: usage reads served: $(grep -c 'wham/usage' "$tmp/srv/requests.log")"
cp "$tmp/app.log" "$out/app.log"

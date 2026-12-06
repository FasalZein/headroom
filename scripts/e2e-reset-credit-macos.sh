#!/usr/bin/env bash
# End-to-end flow for spending a Reset Credit from the popup (#27) on macOS, against the fake Codex
# server only (never a real spend endpoint): the credit row, the confirm panel, Cancel (nothing
# sent), Reset now with a first answer held past the 20 s transport timeout (Failed), Try again
# (the same redeem_request_id; the fake spends a key once), Done with the Account read again, and a
# refusal. Captures the popup window per state in light and dark (HEADROOM_APPEARANCE).
#
#   scripts/e2e-reset-credit-macos.sh <out-dir>
#
# Buttons are found in a capture of the popup (scripts/find-button.py) and clicked (click.swift):
# Rune exposes no Accessibility tree to System Events at the pinned rev. HOME is
# an empty directory and RUNE_DIRS_ROOT a temp dir; the token in the fake login is not a real token.
set -euo pipefail
out=${1:?usage: scripts/e2e-reset-credit-macos.sh <out-dir>}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
# Own copies: other e2e runs compile older versions to the shared $TMPDIR/hr-* names.
bin=$tmp/bin
mkdir -p "$bin"
swiftc -O -o "$bin/window-id" scripts/window-id.swift 2>/dev/null
swiftc -O -o "$bin/click" scripts/click.swift 2>/dev/null
port=$((20000 + RANDOM % 20000))
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
fail() { echo "e2e: FAIL $*"; cp "$tmp/app.log" "$out/app.log" 2>/dev/null || true; exit 1; }

now=$(date +%s)
mkdir -p "$tmp/srv" "$tmp/codex" "$tmp/home"
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
control() { printf '%s' "$1" > "$tmp/srv/control.json"; rm -f "$tmp/srv/spends.log" "$tmp/srv/requests.log"; }
control '{"status":200,"used":91,"weekly":40,"credits":2}'
python3 scripts/fake-codex-server.py "$port" "$tmp/srv" &
pids+=($!)

app=
start() { # <mode>
  HOME="$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$port" HEADROOM_APPEARANCE="$1" \
    HEADROOM_TEST_KEEP_POPUP=1 RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root-$RANDOM" ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!
  pids+=("$app")
  sleep 3
}
P() { printf 'tell application "System Events" to tell (first process whose unix id is %s)' "$app"; }
open_popup() {
  for _ in $(seq 20); do
    osascript -e "$(P) to click menu bar item 1 of menu bar 1" >/dev/null 2>&1 && { sleep "${1:-1.5}"; return; }
    sleep 0.5
  done
  fail "cannot click the tray item of pid $app"
}
press() { # <use|cancel|primary|ok> [wait]: finds the button in a capture, clicks its centre
  local w xy
  for _ in $(seq 10); do
    ensure_open
    w=($("$bin/window-id" "$app" --origin))
    [ ${#w[@]} = 3 ] && break
    echo "e2e: window lookup gave '${w[*]:-}'"
    sleep 0.5
  done
  [ ${#w[@]} = 3 ] || fail "no popup window to press $1 in"
  screencapture -x -o -l "${w[0]}" "$tmp/press.png"
  xy=($(python3 scripts/find-button.py "$tmp/press.png" "$1")) || fail "no $1 button"
  echo "e2e: press $1 at window ${w[1]},${w[2]} + ${xy[*]}"
  "$bin/click" "$(( w[1] + xy[0] ))" "$(( w[2] + xy[1] ))"
  sleep "${2:-0.8}"
}
# The popup sometimes loses focus between synthetic clicks and closes; the spend state lives in the
# app, so opening it again shows the same panel.
ensure_open() {
  [ -n "$("$bin/window-id" "$app")" ] && return
  echo "e2e: popup closed; opening it again"
  open_popup
}
shoot() { # <png>
  local id
  ensure_open
  for _ in $(seq 10); do
    id=$("$bin/window-id" "$app")
    [ -n "$id" ] && break
    sleep 0.3
  done
  [ -n "$id" ] || fail "no popup window for $1"
  screencapture -x -o -l "$id" "$1"
  echo "e2e: $1"
}
# Other e2e runs on this Mac click their own windows and take focus, which closes the popup:
# press until the popup shows what the press leads to (<expect>: a find-button.py kind, or "-").
press_until() { # <button> <expect> [wait]
  local id pressed=
  for _ in $(seq 8); do
    ensure_open
    id=$("$bin/window-id" "$app")
    [ -n "$id" ] || continue
    screencapture -x -o -l "$id" "$tmp/check.png"
    [ -n "$pressed" ] && python3 scripts/find-button.py "$tmp/check.png" "$2" >/dev/null 2>&1 && return
    if python3 scripts/find-button.py "$tmp/check.png" "$1" >/dev/null 2>&1; then
      press "$1" "${3:-0.8}"
      pressed=1
    fi
  done
  fail "pressing $1 never showed $2"
}
stop() { kill "$app" 2>/dev/null || true; wait "$app" 2>/dev/null || true; }
spend_posts() { grep -c 'POST' "$tmp/srv/requests.log" 2>/dev/null || true; }
credit_reads() { grep -c 'rate-limit-reset-credits ' "$tmp/srv/requests.log" 2>/dev/null || true; }

for mode in light dark; do
  # Cancel sends nothing.
  control '{"status":200,"used":91,"weekly":40,"credits":2,"consume":["delay:25","ok"]}'
  start "$mode"; open_popup
  shoot "$out/credit-row-$mode.png"
  press_until use primary; shoot "$out/confirm-$mode.png"
  press_until cancel use; shoot "$out/cancelled-$mode.png"
  [ "$(spend_posts)" = 0 ] && [ "$(credit_reads)" = 0 ] || fail "Cancel sent a request: $(cat "$tmp/srv/requests.log")"
  echo "e2e: $mode cancel: 0 spend requests, 0 credit reads"
  # Reset now: the first answer is held past the transport timeout, Try again reuses the key.
  press_until use primary; press primary 1.5; shoot "$out/resetting-$mode.png"
  sleep 22; shoot "$out/failed-$mode.png"
  press_until primary ok 4; sleep 2; shoot "$out/done-$mode.png"
  echo "e2e: $mode spend requests:"; cat "$tmp/srv/spends.log"
  keys=$(python3 -c 'import json,sys; print(len({json.loads(l)["body"]["redeem_request_id"] for l in open(sys.argv[1])}))' "$tmp/srv/spends.log")
  [ "$(spend_posts)" = 2 ] && [ "$keys" = 1 ] || fail "expected 2 POSTs with 1 key, got $(spend_posts) with $keys"
  grep -q '"answer": "again"' "$tmp/srv/spends.log" || fail "the retry was not recognised as the same spend"
  stop
  # Refused.
  control '{"status":200,"used":91,"weekly":40,"credits":1,"consume":["refuse"]}'
  start "$mode"; open_popup
  press_until use primary; press_until primary ok 3; shoot "$out/refused-$mode.png"
  [ "$(spend_posts)" = 1 ] || fail "refused: expected 1 POST, got $(spend_posts)"
  stop
done
cp "$tmp/app.log" "$out/app.log"
echo "e2e: PASS"

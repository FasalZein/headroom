#!/usr/bin/env bash
# End-to-end flow for spending a Reset Credit from the popup (#27) on macOS, against the fake Codex
# server only (never a real spend endpoint): the collapsed "N reset credits ▸" row, the expanded list
# (one row per credit, each with Use; the fake's credits expire on different days), Use on the
# second row and its confirm panel, Cancel (nothing sent), Escape (back to the list), Reset now with a first answer held past the 20 s transport
# timeout (Failed), Cancel (the stored spend stays: Try again, no Use credit), a restart (the stored
# spend comes back), Try again answered HTTP 401 (not settled: the key stays, "sign in again"), Try
# again (the same redeem_request_id; the fake spends a key once), every spend naming the second
# row's credit_id (credit_0: the listing is soonest expiry first), Done with the
# Account read again and the stored spend cleared, and a refusal. Captures the popup window per state in light and dark (HEADROOM_APPEARANCE).
#
#   scripts/e2e-reset-credit-macos.sh <out-dir>     (CODEX_MODES= runs only the Claude part)
#
# Buttons are found in a capture of the popup (scripts/find-button.py) and clicked (click.swift):
# Rune exposes no Accessibility tree to System Events at the pinned rev. HOME is
# an empty directory and RUNE_DIRS_ROOT a temp dir; the token in the fake login is not a real token.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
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
swiftc -O -o "$bin/key" scripts/key.swift 2>/dev/null
swiftc -O -o "$bin/move" scripts/move.swift 2>/dev/null
swiftc -O -o "$bin/window-bounds" scripts/window-bounds.swift 2>/dev/null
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

# The credit rows are on All usage; the popup opens on its Default Tab (Priority unless set), so
# each state store starts with Default Tab All usage. A first launch with no login creates it.
mkdir -p "$tmp/nologin"
all_usage() { # <RUNE_DIRS_ROOT>
  local db="$1/data/io.github.fasalzein.headroom/state.sqlite3" p
  if [ ! -f "$db" ]; then
    isolated "$tmp/home" CODEX_HOME="$tmp/nologin" RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$1" ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
    p=$!
    for _ in $(seq 80); do sqlite3 "$db" "SELECT 1 FROM display_prefs LIMIT 1" >/dev/null 2>&1 && break; sleep 0.25; done
    sleep 1; kill "$p" 2>/dev/null || true; wait "$p" 2>/dev/null || true
  fi
  sqlite3 "$db" "INSERT OR REPLACE INTO display_prefs (id, reset_display, amount_display, default_tab, privacy_mode, unify_claude, unify_codex) VALUES (1, 'countdown', 'left', 'all_usage', 0, 0, 0)" \
    || fail "cannot set the Default Tab in $db"
}
app=
start() { # <mode>
  local root=${ROOT:-$tmp/root-$RANDOM}
  all_usage "$root"
  isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$port" HEADROOM_APPEARANCE="$1" \
    HEADROOM_TEST_KEEP_POPUP=1 RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$root" ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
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
# Captures the popup: by window id, else (screencapture cannot always make an image from the
# popup's window on the CI runner) the screen region of the window's bounds.
cap() { # <window id> <png>
  local b
  /bin/rm -f "$2"
  screencapture -x -o -l "$1" "$2" 2>/dev/null && [ -s "$2" ] && return
  b=($("$bin/window-bounds" "$app"))
  [ ${#b[@]} = 4 ] || return 1
  echo "e2e: window capture failed; capturing the region ${b[*]}"
  screencapture -x -R "${b[0]},${b[1]},${b[2]},${b[3]}" "$2"
}
press() { # <use|useN|cancel|primary|ok|toggle> [wait]: finds the button in a capture, clicks its centre
  local w xy
  for _ in $(seq 10); do
    ensure_open
    w=($("$bin/window-id" "$app" --origin))
    [ ${#w[@]} = 3 ] && break
    echo "e2e: window lookup gave '${w[*]:-}'"
    sleep 0.5
  done
  [ ${#w[@]} = 3 ] || fail "no popup window to press $1 in"
  cap "${w[0]}" "$tmp/press.png"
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
  cap "$id" "$1"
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
    cap "$id" "$tmp/check.png" || { sleep 0.5; continue; }
    [ -n "$pressed" ] && python3 scripts/find-button.py "$tmp/check.png" "$2" >/dev/null 2>&1 && return
    if python3 scripts/find-button.py "$tmp/check.png" "$1" >/dev/null 2>&1; then
      press "$1" "${3:-0.8}"
      pressed=1
    fi
  done
  fail "pressing $1 never showed $2"
}
# Use buttons on screen, counting Settings (find-button.py uses).
uses() { # <png>
  python3 scripts/find-button.py "$1" uses
}
# Expands the collapsed "N reset credits ▸" row until <n> Use buttons (and Settings) show. The
# pointer then moves to the header text: the toggle row's hover fill would read as a button.
expand() { # <n>
  local id w
  for _ in $(seq 6); do
    ensure_open
    id=$("$bin/window-id" "$app")
    [ -n "$id" ] || continue
    # A window that has just appeared may not be capturable yet.
    cap "$id" "$tmp/check.png" || { sleep 0.5; continue; }
    [ "$(uses "$tmp/check.png")" = $(( $1 + 1 )) ] && return
    press toggle 0.3
    w=($("$bin/window-id" "$app" --origin))
    "$bin/move" "$(( w[1] + 60 ))" "$(( w[2] + 20 ))"; sleep 1.5
  done
  fail "expanding the reset credits never showed $1 Use buttons"
}
stop() { kill "$app" 2>/dev/null || true; wait "$app" 2>/dev/null || true; }
spend_posts() { grep -c 'POST' "$tmp/srv/requests.log" 2>/dev/null || true; }
credit_reads() { grep -c 'rate-limit-reset-credits ' "$tmp/srv/requests.log" 2>/dev/null || true; }

usage_after_last_post() { # a wham/usage read after the last spend request (the Account read again)
  awk '/POST/ {p = NR} /wham\/usage/ {u = NR} END {exit !(p && u > p)}' "$tmp/srv/requests.log"
}
escape() { # a click on the header text first gives the popup key focus (other runs may hold it)
  local w
  w=($("$bin/window-id" "$app" --origin))
  "$bin/click" "$(( w[1] + 60 ))" "$(( w[2] + 20 ))"; sleep 0.3
  "$bin/key" "$app" 53; sleep 0.8
}

for mode in ${CODEX_MODES-light dark}; do
  export ROOT="$tmp/root-$mode"
  # Escape cancels the panel (the popup stays open) and sends nothing.
  control '{"status":200,"used":91,"weekly":40,"credits":2,"consume":["delay:25","unauth","ok"]}'
  start "$mode"; open_popup
  shoot "$out/credit-row-$mode.png"
  [ "$(uses "$out/credit-row-$mode.png")" = 1 ] || fail "the collapsed row shows a Use button"
  # Expanding lists the credits (a GET, reads only): one row per credit, kind and expiry, each with Use.
  expand 2; shoot "$out/credit-list-$mode.png"
  [ "$(credit_reads)" -ge 1 ] || fail "expanding did not list the credits"
  press_until use2 primary; shoot "$out/confirm-$mode.png"
  escape; shoot "$out/escaped-$mode.png"
  [ "$(uses "$out/escaped-$mode.png")" = 3 ] || fail "Escape did not go back to the credit list"
  press_until use2 primary; press_until cancel use2; shoot "$out/cancelled-$mode.png"
  [ "$(uses "$out/cancelled-$mode.png")" = 3 ] || fail "Cancel did not go back to the credit list"
  [ "$(spend_posts)" = 0 ] || fail "Cancel or Escape sent a spend: $(cat "$tmp/srv/requests.log")"
  echo "e2e: $mode cancel and Escape: 0 spend requests ($(credit_reads) credit list reads)"
  # Reset now: the first answer is held past the transport timeout (Failed). Cancel keeps the
  # stored spend: the row offers Try again, not Use credit.
  press_until use2 primary; press primary 1.5; shoot "$out/resetting-$mode.png"
  sleep 22; shoot "$out/failed-$mode.png"
  press cancel 2; shoot "$out/held-$mode.png"
  python3 scripts/find-button.py "$out/held-$mode.png" use >/dev/null 2>&1 && fail "Use credit offered while a spend may have gone through"
  python3 scripts/find-button.py "$out/held-$mode.png" primary >/dev/null || fail "no Try again after Cancel on a failed spend"
  # Quit and start again: the stored spend comes back and Try again sends the same key.
  stop; sleep 1; start "$mode"; open_popup 2
  shoot "$out/held-after-restart-$mode.png"
  # Try again gets HTTP 401 (the token expired meanwhile): not settled, so the key stays stored and
  # the panel says to sign in again, with Try again.
  press primary 3; shoot "$out/signin-$mode.png"
  python3 scripts/find-button.py "$out/signin-$mode.png" ok >/dev/null 2>&1 && fail "HTTP 401 ended the spend (OK shown)"
  python3 scripts/find-button.py "$out/signin-$mode.png" primary >/dev/null || fail "no Try again after HTTP 401"
  [ "$(sqlite3 "$ROOT/data/io.github.fasalzein.headroom/state.sqlite3" 'SELECT count(*) FROM pending_spend')" = 1 ] \
    || fail "HTTP 401 deleted the stored spend"
  press_until primary ok 4; sleep 2; shoot "$out/done-$mode.png"
  echo "e2e: $mode spend requests:"; cat "$tmp/srv/spends.log"
  keys=$(python3 -c 'import json,sys; print(len({json.loads(l)["body"]["redeem_request_id"] for l in open(sys.argv[1])}))' "$tmp/srv/spends.log")
  [ "$(spend_posts)" = 3 ] && [ "$keys" = 1 ] || fail "expected 3 POSTs with 1 key across Cancel, a restart and a 401, got $(spend_posts) with $keys"
  grep -q '"answer": "again"' "$tmp/srv/spends.log" || fail "the retry was not recognised as the same spend"
  ids=$(python3 -c 'import json,sys; print(" ".join(sorted({json.loads(l)["body"]["credit_id"] for l in open(sys.argv[1])})))' "$tmp/srv/spends.log")
  [ "$ids" = credit_0 ] || fail "the spend did not name the second row's credit (credit_0): $ids"
  echo "e2e: $mode every spend named credit_0, the second row's credit"
  usage_after_last_post || fail "the Account was not read again after the spend"
  echo "e2e: $mode usage read again after the spend"
  db="$ROOT/data/io.github.fasalzein.headroom/state.sqlite3"
  [ "$(sqlite3 "$db" 'SELECT count(*) FROM pending_spend')" = 0 ] || fail "the pending spend was not cleared after done"
  stop
  # Refused.
  export ROOT="$tmp/root-$mode-refused"
  control '{"status":200,"used":91,"weekly":40,"credits":1,"consume":["refuse"]}'
  start "$mode"; open_popup
  expand 1; press_until use1 primary; press_until primary ok 3; shoot "$out/refused-$mode.png"
  [ "$(spend_posts)" = 1 ] || fail "refused: expected 1 POST, got $(spend_posts)"
  stop
done

# Claude (fake Claude API): one row per reset left (g_session 1, g_weekly 2: three rows), and Use on
# the second row (the first weekly reset) spends g_weekly.
cport=$((port + 1))
mkdir -p "$tmp/csrv" "$tmp/claude" "$tmp/nocodex"
printf '{"claudeAiOauth":{"accessToken":"not-a-real-token","expiresAt":%s}}' "$(( (now + 86400) * 1000 ))" > "$tmp/claude/.credentials.json"
printf '{"oauthAccount":{"emailAddress":"e2e@example.com","accountUuid":"acct-claude-e2e"}}' > "$tmp/claude/.claude.json"
python3 scripts/fake-claude-server.py "$cport" "$tmp/csrv" &
pids+=($!)
for mode in light dark; do
  export ROOT="$tmp/root-claude-$mode"
  all_usage "$ROOT"
  isolated "$tmp/home" CODEX_HOME="$tmp/nocodex" CLAUDE_CONFIG_DIR="$tmp/claude" HEADROOM_CLAUDE_BASE_URL="http://127.0.0.1:$cport" \
    HEADROOM_APPEARANCE="$mode" HEADROOM_TEST_KEEP_POPUP=1 RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$ROOT" \
    ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!; pids+=("$app"); sleep 3
  open_popup
  # The fake keeps its grants across runs: light spends one weekly reset, so dark lists two rows.
  if [ "$mode" = light ]; then expand 3; else expand 2; fi
  shoot "$out/claude-credit-list-$mode.png"
  press_until use2 primary; shoot "$out/claude-confirm-$mode.png"
  if [ "$mode" = light ]; then
    press_until primary ok 3; sleep 2; shoot "$out/claude-done-$mode.png"
    cat "$tmp/csrv/spends.log"
    python3 - "$tmp/csrv/spends.log" <<'PY' || fail "the Claude spend did not spend the chosen weekly grant"
import json, sys
s = [json.loads(l) for l in open(sys.argv[1])]
assert len(s) == 1, s
b = s[0]["body"]
assert b["program"] == "cedar_ember" and b["grant_id"] == "g_weekly" and b["request_id"], b
assert s[0]["path"].endswith("/reset_rate_limits") and s[0]["answer"] == "reset", s
PY
    awk '/POST/ {p = NR} /oauth\/usage/ {u = NR} END {exit !(p && u > p)}' "$tmp/csrv/requests.log" \
      || fail "the Claude Account was not read again after the spend"
    echo "e2e: claude spent g_weekly once and read the Account again"
  fi
  stop
done
cp "$tmp/app.log" "$out/app.log"
echo "e2e: PASS"

#!/usr/bin/env bash
# End-to-end flow for the Dashboard window (#24) on macOS against the fake Codex server, in light
# and dark (HEADROOM_APPEARANCE, test-endpoints builds only):
#   populated   one Codex Account, 5-hour 42% (refills in 3 h) and weekly 88% (refills in 4 d);
#               opened from the popup's Dashboard button. (The tray
#               menu's Open Dashboard is not driven here: a posted Control-click did not open the
#               Rune tray menu on 2026-12-06 with several Headroom runs in the menu bar.)
#               Expected metrics: "1 of 2 limits over 80%", Tightest: weekly 88% then 5-hour 42%,
#               Next refills: 5-hour (3h 0m) then weekly,
#               Accounts: 1 account · 1 OK.
#   live        the same window after the server answers 97% / 12% and the Dashboard's Refresh
#               runs, without reopening: 5-hour 97% (critical) heads Tightest.
#   login-expired  the server answers 401 and Refresh runs: "1 account · 0 OK · 1 login
#               expired", rows at 45%, header "… needs a new login".
#   first-fetch the fake server delays 8 s: skeleton rows.
#   no-accounts no Codex login: "No accounts yet".
#   interact    (light) OpenUsage interactions: a click on the 5-hour row's amount flips every
#               amount (left -> used; column head "Used"), a click on its reset flips every reset
#               (countdown -> exact time); a right-click on the Account header opens the Account
#               menu and picks "Pin to menu bar" (stored pin); a right-click on the 5-hour row
#               opens the limit menu and picks its Pin (limit_prefs). Checked in the app log.
#
#   scripts/e2e-dashboard-macos.sh <out-dir> [state ...]
#
# Needs Accessibility and Screen Recording permission. The app is addressed by pid (other Headroom
# runs may be up). HOME is an empty directory and RUNE_DIRS_ROOT a temp dir. The token in the fake
# login is not a real token.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-dashboard-macos.sh <out-dir> [state ...]}
shift
states=("$@")
[ ${#states[@]} -gt 0 ] || states=(populated history first-fetch no-accounts popup-button interact)
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
swiftc -O -o "$TMPDIR/hr-window-id" scripts/window-id.swift 2>/dev/null
swiftc -O -o "$TMPDIR/hr-ctrl-click" scripts/ctrl-click.swift 2>/dev/null
swiftc -O -o "$TMPDIR/hr-click" scripts/click.swift 2>/dev/null
swiftc -O -o "$TMPDIR/hr-right-click" scripts/right-click.swift 2>/dev/null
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
start() { # <mode> <codex-home>
  local root="${ROOT:-$tmp/root-$RANDOM}"
  # The Dashboard opens at launch (HEADROOM_OPEN_DASHBOARD) for the state screenshots: the opaque
  # dark test popup stays at window alpha 0 (seen 2026-12-06) and tray clicks are flaky while other
  # runs share the menu bar. The popup's Dashboard button is driven once, in "popup-button".
  isolated "$tmp/home" HEADROOM_OPEN_DASHBOARD=${OPEN_AT_LAUNCH:-1} CODEX_HOME="$2" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$port" HEADROOM_APPEARANCE="$1" \
    RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$root" ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!
  pids+=("$app")
  sleep 3
}
P() { printf 'tell application "System Events" to tell (first process whose unix id is %s)' "$app"; }
open_popup() { osascript -e "$(P) to click menu bar item 1 of menu bar 1" >/dev/null; sleep "${1:-1.5}"; }
# Tray menu (secondary click): Open Headroom, Refresh now, Open Dashboard, … ; <downs> picks the item.
tray_menu() { # <downs>
  local pos x
  pos=$(osascript -e "$(P) to get position of menu bar item 1 of menu bar 1")
  x=${pos%%,*}
  "$TMPDIR/hr-ctrl-click" "$((x + 10))" 12
  sleep 1
  for _ in $(seq "$1"); do osascript -e 'tell application "System Events" to key code 125'; sleep 0.2; done
  osascript -e 'tell application "System Events" to key code 36'
  sleep 2
}
# Clicks the popup footer's Dashboard button (left of Settings; System Events cannot press Rune
# buttons by name).
popup_dashboard() {
  local b x y w h
  b=$(osascript -e "$(P) to get {position, size} of window 1")
  IFS=', ' read -r x y w h <<< "$b"
  "$TMPDIR/hr-click" "$((x + w - 16 - 68 - 8 - 40))" "$((y + h - 22))"
  sleep 2
}
# Clicks the Dashboard header's Refresh button (top right, under the 28 pt titlebar), waits for the read.
dash_refresh() {
  local b x y w h
  b=$(osascript -e "$(P) to get {position, size} of window 1")
  IFS=', ' read -r x y w h <<< "$b"
  "$TMPDIR/hr-click" "$((x + w - 24 - 40))" "$((y + 28 + 30))"
  sleep 3
}
# Light: the popup (screenshot), then its Dashboard button. Dark: already open from launch.
open_dash() { # <mode> [popup wait]
  [ "${OPEN_AT_LAUNCH:-1}" = 1 ] && return 0
  # A click on the tray item sometimes opens nothing while other runs share the menu bar: retry.
  for _ in 1 2 3; do
    open_popup "${2:-1.5}"
    [ -n "$("$TMPDIR/hr-window-id" "$app")" ] && break
  done
  [ "${2:-}" = 0.5 ] || shoot "$out/popup-$1.png"
  popup_dashboard
}
# Clicks limit row <n> (0-based) of the first Account in the table (layout: titlebar 28, header
# 70, lanes 16 + 26 + 18 + 25 per Account (24 + hairline) + 16, table top 24 + 24 + 28, account row 34, rows 31).
row_click() {
  local b x y w h
  b=$(osascript -e "$(P) to get {position, size} of window 1")
  IFS=', ' read -r x y w h <<< "$b"
  "$TMPDIR/hr-click" "$((x + 200))" "$((y + 28 + 71 + 102 + 1 + 24 + 24 + 29 + 35 + 31 * $1 + 16))"
  sleep 1.5
}
# Clicks range segment <n> (0: 24 hours, 1: 7 days, 2: 30 days): kit::segmented, 3 × 72 pt
# segments 2 pt apart in a 2 pt track, left of the 100 pt Refresh slot, 16 pt gap, 24 pt inset.
range_click() {
  local b x y w h
  b=$(osascript -e "$(P) to get {position, size} of window 1")
  IFS=', ' read -r x y w h <<< "$b"
  "$TMPDIR/hr-click" "$((x + w - 24 - 100 - 16 - 2 - (2 - $1) * 74 - 36))" "$((y + 28 + 35))"
  sleep 1
}
# Table geometry for the interact state (dashboard.rs): the table ends 24 pt inside the 320 pt rail
# and its 1 pt rule; from the right: Refills 90 · Last 7 days 64 · Pace 110 · amount 40, 10 apart.
# Rows as in row_click; the Account header (34 pt) sits right above the first row.
table_point() { # <what: amount|reset|head|row> -> "x y" in global points
  local b x y w h right top
  b=$(osascript -e "$(P) to get {position, size} of window 1")
  IFS=', ' read -r x y w h <<< "$b"
  right=$((x + w - 320 - 1 - 24))
  top=$((y + 28 + 71 + 102 + 1 + 24 + 24 + 29))
  case $1 in
  amount) echo "$((right - 314)) $((top + 35 + 16))" ;;
  reset) echo "$((right - 45)) $((top + 35 + 16))" ;;
  head) echo "$((x + 420)) $((top + 17))" ;;
  row) echo "$((x + 200)) $((top + 35 + 16))" ;;
  esac
}
# Picks item <n> (1-based, separators skipped by AppKit) of the open native menu with the keyboard.
menu_pick() {
  sleep 1
  for _ in $(seq "$1"); do osascript -e 'tell application "System Events" to key code 125'; sleep 0.2; done
  osascript -e 'tell application "System Events" to key code 36'
  sleep 1.5
}
expect_log() { # <pattern> <what>
  if grep -q "$1" "$tmp/app.log"; then echo "e2e: ok $2"; else echo "e2e: FAIL $2 (no '$1' in the log)"; exit 1; fi
}
windows() { osascript -e "$(P) to count windows"; }
shoot() { # <png>
  local id
  for _ in $(seq 10); do
    id=$("$TMPDIR/hr-window-id" "$app")
    [ -n "$id" ] && break
    sleep 0.3
  done
  [ -n "$id" ] || { echo "e2e: FAIL no window for $1"; return 1; }
  screencapture -x -o -l "$id" "$1"
  echo "e2e: $1"
}
stop() { kill "$app" 2>/dev/null || true; wait "$app" 2>/dev/null || true; }

state() { # <name> <mode>
  case $1 in
  populated)
    control '{"status":200,"used":42,"weekly":88}'
    start "$2" "$tmp/codex"
    open_dash "$2"
    echo "e2e: windows after opening the Dashboard: $(windows)"
    echo "e2e: Dashboard opened count: $(grep -c "Dashboard opened" "$tmp/app.log" || true)"
    shoot "$out/dashboard-populated-$2.png"
    control '{"status":200,"used":97,"weekly":12}'; dash_refresh
    shoot "$out/dashboard-live-$2.png"
    control '{"status":401}'; dash_refresh
    shoot "$out/dashboard-login-expired-$2.png" ;;
  history)
    # Six days of stored samples (sparklines, burn chart), then the Weekly row's drawer.
    control '{"status":200,"used":42,"weekly":88}'
    export ROOT="$tmp/hist-$2"; start "$2" "$tmp/codex"
    db="$ROOT/data/io.github.fasalzein.headroom/state.sqlite3"
    for _ in $(seq 30); do [ -s "$db" ] && break; sleep 0.5; done
    sleep 1; stop
    t0=$(date +%s)
    for w in $(sqlite3 "$db" "SELECT DISTINCT window_id FROM usage_history"); do
      for d in 25 21 17 13 10 6 5 4 3 2 1; do
        for h in 2 9 15; do
          sqlite3 "$db" "INSERT OR REPLACE INTO usage_history (account_id, window_id, at, percent_used, resets_at) VALUES ('codex:acct-e2e', '$w', $((t0 - d * 86400 + h * 3600)), $(( (84 - d * 13 + h + 400) % 100 )), $((t0 - (d / 7) * 604800)))"
        done
      done
      for m in 20 15 10 5 2; do
        sqlite3 "$db" "INSERT OR REPLACE INTO usage_history (account_id, window_id, at, percent_used, resets_at) VALUES ('codex:acct-e2e', '$w', $((t0 - m * 3600)), $(( 80 - m * 3 )), $((t0 + 3 * 86400)))"
      done
    done
    start "$2" "$tmp/codex"; unset ROOT; sleep 2
    shoot "$out/dashboard-history-$2.png"
    row_click 1; shoot "$out/dashboard-drawer-$2.png"
    osascript -e 'tell application "System Events" to key code 53'; sleep 1
    shoot "$out/dashboard-drawer-closed-$2.png"
    range_click 0; shoot "$out/dashboard-range-24h-$2.png"
    range_click 2; shoot "$out/dashboard-range-30d-$2.png" ;;
  popup-button)
    [ "$2" = light ] || return 0
    control '{"status":200,"used":42,"weekly":88}'
    export OPEN_AT_LAUNCH=0; start "$2" "$tmp/codex"
    before=$(grep -c 'Dashboard opened' "$tmp/app.log" || true)
    open_dash "$2"; export OPEN_AT_LAUNCH=1
    after=$(grep -c 'Dashboard opened' "$tmp/app.log" || true)
    echo "e2e: popup Dashboard button: windows $(windows), Dashboard opened $((after - before)) time(s) by the button"
    # Tray clicks are flaky while other runs share the menu bar: report, do not stop the run.
    shoot "$out/dashboard-from-popup-$2.png" || echo "e2e: popup-button not proven in this run" ;;
  first-fetch)
    control '{"status":200,"used":42,"weekly":88,"delay":8}'; start "$2" "$tmp/codex"; open_dash "$2" 0.5
    shoot "$out/dashboard-first-fetch-$2.png" ;;
  no-accounts) start "$2" "$tmp/nocodex"; open_dash "$2"; shoot "$out/dashboard-no-accounts-$2.png" ;;
  interact)
    [ "$2" = light ] || return 0
    control '{"status":200,"used":42,"weekly":88}'
    export ROOT="$tmp/interact"; start "$2" "$tmp/codex"; unset ROOT; sleep 2
    shoot "$out/dashboard-interact-start-$2.png"
    # shellcheck disable=SC2046
    "$TMPDIR/hr-click" $(table_point amount); sleep 1.5
    expect_log 'display Amount -> .*amount used' "amount click flips to used"
    shoot "$out/dashboard-interact-amount-$2.png"
    # shellcheck disable=SC2046
    "$TMPDIR/hr-click" $(table_point reset); sleep 1.5
    expect_log 'display Reset -> reset exact' "reset click flips to exact time"
    shoot "$out/dashboard-interact-reset-$2.png"
    # shellcheck disable=SC2046
    "$TMPDIR/hr-right-click" $(table_point head)
    menu_pick 3
    expect_log 'account menu: Pin(true)' "Account menu: Pin to menu bar"
    db="$tmp/interact/data/io.github.fasalzein.headroom/state.sqlite3"
    echo "e2e: stored pin: $(sqlite3 "$db" "SELECT id, pin FROM accounts WHERE pin IS NOT NULL" 2>&1)"
    shoot "$out/dashboard-interact-pinned-$2.png"
    # shellcheck disable=SC2046
    "$TMPDIR/hr-right-click" $(table_point row)
    menu_pick 1
    expect_log 'limit menu codex:primary Pin(true)' "limit menu: pin the 5-hour limit"
    echo "e2e: stored limit prefs: $(sqlite3 "$db" "SELECT * FROM limit_prefs" 2>&1)"
    shoot "$out/dashboard-interact-unpinned-$2.png" ;;
  esac
  stop
}
for mode in ${MODES:-light dark}; do
  for s in "${states[@]}"; do state "$s" "$mode"; done
done
echo "e2e: usage reads served: $(grep -c 'wham/usage' "$tmp/srv/requests.log")"
cp "$tmp/app.log" "$out/app.log"

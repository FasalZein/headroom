#!/usr/bin/env bash
# The Alerts page's Burning fast and Use it or lose it switches and General's Time format
# (Auto / 12-hour / 24-hour) on macOS, driven by clicks in the running Settings window against the
# fake Codex server: each click is checked in the state store, kept after a restart, and the popup's
# exact reset time is read back (Vision OCR of its screenshot) as a 12-hour time ("pm"/"am") under
# 12-hour and as HH:MM with no am/pm under 24-hour. Screenshots per state into <out-dir>.
# CI only (e2e-env.sh).
#   scripts/e2e-alerts-settings-macos.sh <out-dir>
#
# Click points are window points with the 32 pt title bar (from scripts/snap-settings.sh renders):
# tabs y 64 (Alerts 360, General 448); Burning fast switch (671, 263), Use it or lose it (671, 308);
# Time format Auto (527, 402), 12-hour (584, 402), 24-hour (652, 402); Default tab All usage
# (650, 447), so the popup opens on its limit rows. Popup: reset column x 324.
set -euo pipefail
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-alerts-settings-macos.sh <out-dir>}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
bin=$tmp/bin
mkdir -p "$bin"
for t in window-id window-bounds click ocr; do swiftc -O -o "$bin/$t" "scripts/$t.swift" 2>/dev/null; done
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
app=
fail() { echo "e2e: FAIL $*"; cp "$tmp/app.log" "$out/app.log" 2>/dev/null || true
  [ -n "$app" ] && screencapture -x -o -l "$("$bin/window-id" "$app")" "$out/fail.png" 2>/dev/null || true
  exit 1; }
ok() { echo "e2e: ok $*"; }

now=$(date +%s)
mkdir -p "$tmp/srv" "$tmp/codex" "$tmp/home" "$tmp/root"
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
# The primary window resets 3 h from now: its exact time reads "h:mm am/pm" or "HH:MM".
printf '{"status":200,"used":40,"weekly":20,"reset_at":%s}' "$((now + 3 * 3600 + 300))" > "$tmp/srv/control.json"
port=$((20000 + RANDOM % 20000))
python3 scripts/fake-codex-server.py "$port" "$tmp/srv" & pids+=($!)
sleep 1
db="$tmp/root/data/io.github.fasalzein.headroom/state.sqlite3"
q() { sqlite3 "$db" "$1"; }

# start [settings page]: with a page, Settings opens at launch; without, the popup is kept open.
start() {
  local page=${1:-}
  isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$port" \
    HEADROOM_APPEARANCE=light HEADROOM_TEST_KEEP_POPUP=1 ${page:+HEADROOM_TEST_SETTINGS=$page} \
    RUNE_CREDENTIALS=memory RUNE_LOGIN_ITEM=memory RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" \
    ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!; pids+=("$app")
  if [ -n "$page" ]; then
    for _ in $(seq 1 50); do [ -n "$("$bin/window-id" "$app")" ] && break; sleep 0.2; done
    sleep 3
    osascript -e "tell application \"System Events\" to tell (first process whose unix id is $app) to set position of window 1 to {40, 100}" >/dev/null
  else
    sleep 3
  fi
}
stop() { kill "$app"; wait "$app" 2>/dev/null || true; app=; }
click_at() {
  local x y w h; read -r x y w h < <("$bin/window-bounds" "$app")
  osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $app) to true" >/dev/null
  "$bin/click" "$((x + 600))" "$((y + 12))"; sleep 0.3
  "$bin/click" "$((x + $1))" "$((y + $2))"; sleep 1.5
}
shot() { screencapture -x -o -l "$("$bin/window-id" "$app")" "$out/$1.png"; echo "e2e: $out/$1.png"; }
P() { printf 'tell application "System Events" to tell (first process whose unix id is %s)' "$app"; }
open_popup() {
  for _ in $(seq 20); do
    osascript -e "$(P) to click menu bar item 1 of menu bar 1" >/dev/null 2>&1 && { sleep 2; return; }
    sleep 0.5
  done
  fail "cannot click the tray item of pid $app"
}
flips() { grep -c "headroom: display Reset" "$tmp/app.log" || true; }
# The popup's reset column shows exact times: click a reset until the app logs the flip (once,
# stored in display_prefs and kept for later runs).
exact_time() {
  [ "$(q 'SELECT reset_display FROM display_prefs' 2>/dev/null)" = exact_time ] && return
  local before x y w h; before=$(flips)
  for dy in $(seq 100 8 200); do
    read -r x y w h < <("$bin/window-bounds" "$app")
    "$bin/click" "$((x + 324))" "$((y + dy))"; sleep 0.7
    [ "$(flips)" -gt "$before" ] && return
  done
  fail "no reset flip"
}
# popup_times <name>: the popup's screenshot and the clock times OCR reads in it.
popup_times() {
  start; open_popup; exact_time; sleep 1; shot "$1"
  "$bin/ocr" "$out/$1.png" > "$out/$1.txt"
  stop
  grep -Eio '[0-9]{1,2}:[0-9]{2} ?(am|pm)?' "$out/$1.txt" || true
}

# 1. Alerts: both switches off by default, each click stores it on, kept after a restart.
start alerts
shot 01-alerts-default
# No settings row until the first save means the defaults (both off).
case "$(q 'SELECT notify_burning_fast, notify_use_it_or_lose_it FROM settings')" in "" | "0|0") ;; *) fail "defaults $(q 'SELECT notify_burning_fast, notify_use_it_or_lose_it FROM settings')" ;; esac
click_at 671 263
[ "$(q 'SELECT notify_burning_fast FROM settings')" = 1 ] || fail "Burning fast click not stored"
click_at 671 308
[ "$(q 'SELECT notify_use_it_or_lose_it FROM settings')" = 1 ] || fail "Use it or lose it click not stored"
shot 02-alerts-both-on
ok "Burning fast and Use it or lose it stored on"
# 2. General: 12-hour.
click_at 448 64; shot 03-general
[ "$(q 'SELECT time_format FROM settings')" = auto ] || fail "time format default $(q 'SELECT time_format FROM settings')"
click_at 650 447
[ "$(q 'SELECT default_tab FROM display_prefs')" = all_usage ] || fail "Default tab All usage not stored"
click_at 584 402
[ "$(q 'SELECT time_format FROM settings')" = 12h ] || fail "12-hour not stored: $(q 'SELECT time_format FROM settings')"
shot 04-general-12h
stop
start alerts
shot 05-alerts-after-restart
[ "$(q 'SELECT notify_burning_fast, notify_use_it_or_lose_it, time_format FROM settings')" = "1|1|12h" ] || fail "lost on restart"
click_at 671 263
[ "$(q 'SELECT notify_burning_fast FROM settings')" = 0 ] || fail "Burning fast off not stored"
click_at 671 263
[ "$(q 'SELECT notify_burning_fast FROM settings')" = 1 ] || fail "Burning fast on again not stored"
stop
ok "switches and 12-hour kept after a restart; a switch turns off and on again"
# 3. The popup's exact reset time under 12-hour.
t12=$(popup_times 06-popup-12h)
echo "e2e: 12-hour times: $(echo $t12)"
grep -Eiq '[0-9]:[0-9]{2} ?(am|pm)' <<<"$t12" || fail "no 12-hour time in the popup (OCR: $(tr '\n' ' ' < "$out/06-popup-12h.txt"))"
ok "12-hour reset time rendered"
# 4. 24-hour, then the popup.
start general
click_at 652 402
[ "$(q 'SELECT time_format FROM settings')" = 24h ] || fail "24-hour not stored: $(q 'SELECT time_format FROM settings')"
shot 07-general-24h
stop
t24=$(popup_times 08-popup-24h)
echo "e2e: 24-hour times: $(echo $t24)"
grep -Eq '[0-9]{2}:[0-9]{2}' <<<"$t24" || fail "no HH:MM time in the popup (OCR: $(tr '\n' ' ' < "$out/08-popup-24h.txt"))"
grep -Eiq '(am|pm)' <<<"$t24" && fail "24-hour popup still shows am/pm: $t24"
ok "24-hour reset time rendered"
# 5. Auto.
start general
click_at 527 402
[ "$(q 'SELECT time_format FROM settings')" = auto ] || fail "Auto not stored: $(q 'SELECT time_format FROM settings')"
shot 09-general-auto
stop
cp "$tmp/app.log" "$out/app.log"
echo "e2e: PASS alerts switches and time format"

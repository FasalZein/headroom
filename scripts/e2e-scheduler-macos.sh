#!/usr/bin/env bash
# End-to-end check of the refresh scheduler on macOS (ticket #6): several app instances, each with
# its own fake Codex server (scripts/fake-codex-server.py), app data root and settings, run in
# parallel; the script reads tray titles and opens popups through System Events and keeps each
# server's request log.
#
#   scripts/e2e-scheduler-macos.sh <out-dir> [scenario...]   (default: all six)
#
# Scenarios: follow (1-minute interval, no Pinned Account: the tightest limit, the server's percent
# changes each minute), pinned (the Codex Account pinned), backoff (429 with Retry-After: 600), login (401,
# then Refresh now from the tray menu), popup5 (popup opened 5 times in 10 seconds), fail (500, then
# a changed response shape, then 200). Takes about 12 minutes. Needs Accessibility and Screen
# Recording permission for the terminal. Tokens in the fake logins are not real tokens.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-scheduler-macos.sh <out-dir>}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
bin=$PWD/target/debug/headroom
tmp=$(mktemp -d)
pids=()
# Apps start inside scenario subshells, so their pids are collected from the pid files.
cleanup() {
  for p in "${pids[@]}" $(cat "$tmp"/*/pid 2>/dev/null); do kill "$p" 2>/dev/null || true; done
  rm -rf "$tmp"
}
trap cleanup EXIT

b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
log() { echo "$(date +%T) $*" | tee -a "$out/e2e.log"; }

# setup <name> <port> <interval secs> [pin]: fake server, fake login, stored settings; with "pin" the
# Codex Account (codex:acct-<name>) is a Pinned Account (accounts.pin, migration 9; its row is
# written before the first read, which keeps it). The tray has one item either way.
setup() {
  local d=$tmp/$1 now
  now=$(date +%s)
  mkdir -p "$d/codex" "$d/none"
  echo '{"status":200,"used":1}' >"$d/control.json"
  : >"$d/requests.log"
  cat >"$d/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-$1"}}
EOF
  python3 scripts/fake-codex-server.py "$2" "$d" &
  pids+=($!)
  # A first run without a login creates the state store; then the settings row is written.
  isolated "$d/home" CODEX_HOME="$d/none" RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$d/root" "$bin" >"$d/create.log" 2>&1 &
  local p=$!
  sleep 3
  kill "$p" || { echo "e2e: FAIL the store-creating launch exited early"; tail -40 "$d/create.log"; exit 1; }
  wait "$p" 2>/dev/null || true
  sqlite3 "$d/root/data/io.github.fasalzein.headroom/state.sqlite3" \
    "INSERT OR REPLACE INTO settings (id, refresh_interval_secs, thresholds, launch_at_login,
       linux_popup_corner)
     VALUES (1, $3, '[80.0,95.0]', 0, 'top_right');"
  if [ "${4:-}" = pin ]; then
    sqlite3 "$d/root/data/io.github.fasalzein.headroom/state.sqlite3" \
      "INSERT INTO accounts (id, provider, source, label, hidden, pin)
       VALUES ('codex:acct-$1', 'codex', 'detected', 'e2e@example.com', 0, 1)
       ON CONFLICT (id) DO UPDATE SET pin = 1;"
  fi
}

# launch <name> <port>: starts the app; its pid goes to $tmp/<name>/pid.
launch() {
  local d=$tmp/$1
  isolated "$d/home" CODEX_HOME="$d/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$2" RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$d/root" \
    "$bin" >"$d/app.log" 2>&1 &
  echo $! >"$d/pid"
  pids+=($!)
}

control() { echo "$2" >"$tmp/$1/control.json"; log "$1: server now answers $2"; }
# Usage reads only: other local tools sometimes probe the port with GET /.
requests() { grep -c ' /backend-api/wham/usage ' "$tmp/$1/requests.log" || true; }
proc() { echo "first process whose unix id is $(cat "$tmp/$1/pid")"; }
# One System Events action at a time across scenarios.
ui_lock() { until mkdir "$tmp/ui.lock" 2>/dev/null; do sleep 0.2; done; }
ui_unlock() { rmdir "$tmp/ui.lock"; }
title() { # every tray item's title, comma-separated
  ui_lock
  osascript -e "tell application \"System Events\" to tell ($(proc "$1")) to get title of every menu bar item of menu bar 1" 2>&1 || true
  ui_unlock
}
# shot <name> <png>: clicks the tray item, screenshots the popup under it, closes it with Escape.
shot() {
  ui_lock
  local pos x
  pos=$(osascript -e "tell application \"System Events\" to tell ($(proc "$1")) to get position of menu bar item 1 of menu bar 1")
  osascript -e "tell application \"System Events\" to tell ($(proc "$1")) to click menu bar item 1 of menu bar 1" >/dev/null
  sleep 1.5
  x=${pos%%,*}
  screencapture -x -R "$((x - 160)),0,400,230" "$out/$2"
  osascript -e 'tell application "System Events" to key code 53' >/dev/null
  sleep 0.5
  ui_unlock
  log "$1: screenshot $2"
}
click_only() {
  ui_lock
  osascript -e "tell application \"System Events\" to tell ($(proc "$1")) to click menu bar item 1 of menu bar 1" >/dev/null
  sleep 0.3
  osascript -e 'tell application "System Events" to key code 53' >/dev/null
  ui_unlock
}
# Rune opens the tray menu on a secondary click and System Events offers only AXPress, so a
# Control-click is posted (scripts/ctrl-click.swift); then Down, Down, Return picks "Refresh now"
# (menu: Open Headroom, Refresh now, separator, Quit). The tray item must be visible on screen.
refresh_now() {
  ui_lock
  local pos x
  pos=$(osascript -e "tell application \"System Events\" to tell ($(proc "$1")) to get position of menu bar item 1 of menu bar 1" || true)
  x=${pos%%,*}
  swift scripts/ctrl-click.swift "$((x + 10))" 12 || true
  sleep 1
  screencapture -x -R "$((x - 20)),0,300,140" "$out/$1-tray-menu.png" || true
  osascript -e 'tell application "System Events" to key code 125' -e 'delay 0.2' \
    -e 'tell application "System Events" to key code 125' -e 'delay 0.2' \
    -e 'tell application "System Events" to key code 36' >/dev/null || true
  ui_unlock
  log "$1: chose Refresh now"
}
sample_titles() { # <name> <seconds>
  local end=$((SECONDS + $2))
  while ((SECONDS < end)); do
    echo "$(date +%s) $(title "$1")" >>"$out/$1-titles.log"
    sleep 10
  done
}
finish() { # <name>: copies the logs out
  cp "$tmp/$1/requests.log" "$out/$1-requests.log"
  cp "$tmp/$1/app.log" "$out/$1-app.log"
  cp "$tmp/$1/root/data/io.github.fasalzein.headroom/usage-feed.json" "$out/$1-feed.json" 2>/dev/null || true
}

follow() {
  control follow '{"status":200,"used":42}'
  launch follow 8781
  (sleep 75; control follow '{"status":200,"used":55}'; sleep 60; control follow '{"status":200,"used":77}') &
  sample_titles follow 200
  shot follow follow-popup.png
  finish follow
}
pinned() {
  control pinned '{"status":200,"used":30}'
  launch pinned 8782
  (sleep 75; control pinned '{"status":200,"used":64}') &
  sample_titles pinned 140
  finish pinned
}
backoff() {
  control backoff '{"status":429,"retry_after":600}'
  launch backoff 8783
  until [ "$(requests backoff)" -ge 1 ]; do sleep 0.5; done
  control backoff '{"status":200,"used":50}'
  sleep 20
  shot backoff backoff-popup.png
  sleep 640
  shot backoff backoff-recovered.png
  echo "$(date +%s) $(title backoff)" >>"$out/backoff-titles.log"
  finish backoff
}
login() {
  control login '{"status":401}'
  launch login 8784
  sleep 190
  log "login: $(requests login) usage read(s) after 190 s with a 1-minute interval (want 1)"
  shot login login-broken.png
  control login '{"status":200,"used":33}'
  refresh_now login
  sleep 5
  log "login: $(requests login) usage read(s) after Refresh now (want 2); title $(title login)"
  shot login login-after-refresh-now.png
  finish login
}
popup5() {
  control popup5 '{"status":200,"used":20}'
  launch popup5 8785
  sleep 35
  local before
  before=$(requests popup5)
  for _ in 1 2 3 4 5; do
    click_only popup5
    sleep 1.5
  done
  sleep 3
  log "popup5: usage reads before the 5 opens $before, after $(requests popup5) (want at most 1 more)"
  finish popup5
}
fail() {
  control fail '{"status":500}'
  launch fail 8786
  (sleep 70; control fail '{"status":200,"shape":"changed"}'; sleep 60; control fail '{"status":200,"used":61}') &
  sample_titles fail 200
  shot fail fail-recovered.png
  finish fail
}

shift
scenarios=("$@")
[ ${#scenarios[@]} -gt 0 ] || scenarios=(follow pinned backoff login popup5 fail)
: >"$out/e2e.log"
jobs_=()
for s in "${scenarios[@]}"; do
  case $s in
    follow) setup follow 8781 60 ;;
    pinned) setup pinned 8782 60 pin ;;
    backoff) setup backoff 8783 60 pin ;;
    login) setup login 8784 60 pin ;;
    popup5) setup popup5 8785 300 pin ;;
    fail) setup fail 8786 60 pin ;;
    *) echo "unknown scenario $s" >&2; exit 2 ;;
  esac
done
for s in "${scenarios[@]}"; do
  "$s" &
  jobs_+=($!)
done
wait "${jobs_[@]}"
log "e2e: done, evidence in $out"

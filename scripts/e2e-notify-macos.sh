#!/usr/bin/env bash
# End-to-end check of notifications on macOS (ticket #20) in a bundled Headroom.app (only a bundled
# app can post), against the fake Codex server. One Account's primary window goes 70% -> 85% ->
# 97% -> 97%, the app restarts at 97%, the window has its Window Reset, then the server answers
# 401. The app log's "notification" lines are the posts; the run fails unless they are exactly one
# each of: 80%, 95%, Window Reset, login broken. Then a click on the login-broken notification
# (the test build's HEADROOM_TEST_NOTIFY_CLICK hook, the same handler as a banner click: CI cannot
# click a banner) must open the popup on All usage at that Account, where ordinary opens show the
# Default Tab (Priority).
#
#   scripts/e2e-notify-macos.sh <out-dir>
#
# Writes app.log, notifications.txt and a screenshot after each post to <out-dir>. Banners show
# only once notifications are allowed for io.github.fasalzein.headroom (System Settings >
# Notifications); posts are logged either way. Reads are triggered by clicking the tray item
# (popup open, more than 30 s apart): needs Accessibility and Screen Recording permission.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-notify-macos.sh <out-dir>}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT

app_dir="$tmp/Headroom.app"
mkdir -p "$app_dir/Contents/MacOS"
cp target/debug/headroom "$app_dir/Contents/MacOS/Headroom"
cat > "$app_dir/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Headroom</string>
<key>CFBundleIdentifier</key><string>io.github.fasalzein.headroom</string>
<key>CFBundleExecutable</key><string>Headroom</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.0.0</string>
<key>LSUIElement</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$app_dir"

now=$(date +%s)
reset_at=$((now + 200))
mkdir -p "$tmp/codex" "$tmp/root" "$tmp/home" "$tmp/srv"
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
control() { echo "$1" > "$tmp/srv/control.json"; echo "$(date +%H:%M:%S) server: $1"; }
control "{\"status\": 200, \"used\": 70, \"reset_at\": $reset_at}"
port=$((20000 + RANDOM % 20000))
python3 scripts/fake-codex-server.py "$port" "$tmp/srv" &
pids+=($!)
db="$tmp/root/data/io.github.fasalzein.headroom/state.sqlite3"

start_app() {
  isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$port" \
    RUNE_DIRS_ROOT="$tmp/root" RUNE_PERF_WARN=0 HEADROOM_TEST_NOTIFY_CLICK="$tmp/notify-click" \
    "$app_dir/Contents/MacOS/Headroom" >>"$out/app.log" 2>&1 &
  app=$!
  pids+=("$app")
}
stop_app() { kill "$app"; wait "$app" 2>/dev/null || true; echo "$(date +%H:%M:%S) app stopped"; }
reads() { grep -c 'stored Snapshot taken at' "$out/app.log" || true; }
# Waits for the next stored read after $1 reads.
wait_read() {
  for _ in $(seq 1 60); do [[ $(reads) -gt $1 ]] && return 0; sleep 0.5; done
  echo "FAIL: no read stored" >&2; exit 1
}
read_now() { # popup open reads again (the scheduler skips Accounts read in the last 30 s)
  local n; n=$(reads)
  sleep 31
  osascript -e "tell application \"System Events\" to tell (first process whose unix id is $app) to click menu bar item 1 of menu bar 1" >/dev/null
  wait_read "$n"
  sleep 1
}
shot() { screencapture -x "$out/$1.png"; echo "$(date +%H:%M:%S) screenshot $1.png"; }
posts() { grep -c 'headroom: notification .*(posted)' "$out/app.log" || true; }

: > "$out/app.log"
echo "== run 1: 70%"
start_app
wait_read 0
shot step1-70
control "{\"status\": 200, \"used\": 85, \"reset_at\": $reset_at}"
read_now; shot step2-85
control "{\"status\": 200, \"used\": 97, \"reset_at\": $reset_at}"
read_now; shot step3-97
read_now; shot step4-97-again
stop_app
echo "== run 2: restart at 97%"
n=$(reads)
start_app
wait_read "$n"
sleep 1
shot step5-restart
echo "== Window Reset after $reset_at"
while [[ $(date +%s) -le $reset_at ]]; do sleep 1; done
control "{\"status\": 200, \"used\": 3, \"reset_at\": $((reset_at + 18000))}"
read_now; shot step6-reset
echo "== 401"
control '{"status": 401}'
read_now; shot step7-login-broken
read_now; shot step8-still-broken
echo "== click the login-broken notification"
popup_line() { grep 'headroom: test popup ' "$out/app.log" | tail -1; }
before=$(popup_line)
echo "before: $before"
[[ $before == *"tab=priority"* ]] || { echo "e2e-notify: FAIL the popup did not open on Priority before the click"; exit 1; }
echo "codex:acct-e2e" > "$tmp/notify-click"
for _ in $(seq 1 20); do [[ $(popup_line) == *"tab=all_usage"* ]] && break; sleep 0.5; done
sleep 1; shot step9-notification-click
after=$(popup_line)
echo "after: $after"
[[ $after == *"tab=all_usage first=codex:acct-e2e "* ]] \
  || { echo "e2e-notify: FAIL a notification click did not open All usage at codex:acct-e2e"; exit 1; }
echo "e2e-notify: ok a notification click opens All usage at its Account"
stop_app

# Release builds log no ledger key (it holds the Account id); the test build adds this line.
# Only banners the OS took count (posted=true, review C e2e-notify-macos.sh:129); a refused post
# (posted=false) fails the run.
grep 'headroom: test notification [a-z-]*|.* posted=true' "$out/app.log" | sed 's/^.*headroom: test notification //; s/ posted=true.*$//' > "$out/notifications.txt"
grep 'headroom: test notification .* posted=false' "$out/app.log" && { echo "e2e-notify: FAIL the OS refused a banner"; fail_posted=1; } || fail_posted=0
echo "-- notifications"; cat "$out/notifications.txt"
grep 'notification permission' "$out/app.log" | head -1 || true
want=('threshold|codex:acct-e2e|codex:primary|80|' 'threshold|codex:acct-e2e|codex:primary|95|'
  'reset|codex:acct-e2e|codex:primary|'
  'login|codex:acct-e2e|')
fail=0
for w in "${want[@]}"; do
  c=$(grep -cF -- "$w" "$out/notifications.txt" || true)
  echo "$c x $w"; [[ $c -eq 1 ]] || fail=1
done
total=$(wc -l < "$out/notifications.txt" | tr -d ' ')
echo "total $total, want ${#want[@]}"; [[ $total -eq ${#want[@]} ]] || fail=1
[[ $fail_posted -eq 0 ]] || fail=1
[[ $fail -eq 0 ]] && echo "e2e-notify: PASS" || { echo "e2e-notify: FAIL"; exit 1; }

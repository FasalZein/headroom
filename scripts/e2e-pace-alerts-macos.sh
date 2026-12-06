#!/usr/bin/env bash
# Burning fast and Use it or lose it fire for real (review chunk B closure P1
# e2e-alerts-settings-macos.sh:62): a bundled test build (only a bundled app can post) reads the fake
# Codex server; both switches on in the state store. Fixed Window Resets: the 5-hour window resets
# ~4.7 h after start (so ~1000 s of it have passed), the weekly one 20 h after start.
#   read 1  5h 3%, weekly 60% used: primes (first reading), neither condition holds
#   read 2  5h 50% (pace far over the limit: Running out), weekly 30% (70% left, <24 h): both fire
#   read 3  same: nothing (same cycle)
#   restart, read 4 same: nothing (the ledger and the rebuilt Notifier)
#   Privacy Mode on; both windows move to a new cycle (resets > 10 min away from the old ones)
#   read 5  both fire again, banners without the Account's name or e-mail
#   read 6  same: nothing
# Checked from the test build's lines "test notification <ledger key> posted=<post's return>
# title=… body=…": exactly those four keys, each posted=true, the first two bodies naming
# e2e@example.com, the last two naming no one. Whether macOS shows a banner is the separate
# "notification permission" line (CI runners deny it): reported, not claimed.
#   scripts/e2e-pace-alerts-macos.sh <out-dir>
set -euo pipefail
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-pace-alerts-macos.sh <out-dir>}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
fail() { echo "e2e-pace-alerts: FAIL $*"; exit 1; }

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
p1=$((now + 17000)) w1=$((now + 20 * 3600))
mkdir -p "$tmp/codex" "$tmp/root" "$tmp/home" "$tmp/srv"
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
control() { echo "$1" > "$tmp/srv/control.json"; echo "$(date +%H:%M:%S) server: $1"; }
control "{\"status\": 200, \"used\": 3, \"reset_at\": $p1, \"weekly\": 60, \"weekly_reset_at\": $w1}"
port=$((20000 + RANDOM % 20000))
python3 scripts/fake-codex-server.py "$port" "$tmp/srv" & pids+=($!)
db="$tmp/root/data/io.github.fasalzein.headroom/state.sqlite3"
q() { sqlite3 "$db" "$1"; }

start_app() {
  isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$port" \
    RUNE_DIRS_ROOT="$tmp/root" RUNE_PERF_WARN=0 \
    "$app_dir/Contents/MacOS/Headroom" >>"$out/app.log" 2>&1 &
  app=$!
  pids+=("$app")
}
stop_app() { kill "$app"; wait "$app" 2>/dev/null || true; echo "$(date +%H:%M:%S) app stopped"; }
reads() { local c; c=$(grep -c 'stored Snapshot taken at' "$out/app.log" 2>/dev/null) || true; echo "${c:-0}"; }
wait_read() {
  for _ in $(seq 1 60); do [[ $(reads) -gt $1 ]] && return 0; sleep 0.5; done
  fail "no read stored after $1"
}
read_now() { # popup open reads again (the scheduler skips Accounts read in the last 30 s)
  local n; n=$(reads)
  sleep 31
  osascript -e "tell application \"System Events\" to tell (first process whose unix id is $app) to click menu bar item 1 of menu bar 1" >/dev/null
  wait_read "$n"
  sleep 1
}
lines() { local c; c=$(grep -c 'headroom: test notification ' "$out/app.log" 2>/dev/null) || true; echo "${c:-0}"; }
expect_new() { # <before> <want> <what>: the posts since <before>
  local got=$(( $(lines) - $1 ))
  [[ $got -eq $2 ]] || fail "$3: $got new notification(s), want $2: $(grep 'test notification' "$out/app.log" | tail -4)"
  echo "e2e-pace-alerts: ok $3 ($got new)"
}

: > "$out/app.log"
start_app
wait_read 0
echo "e2e-pace-alerts: read 1 stored (primes)"
q "INSERT OR IGNORE INTO settings (id, refresh_interval_secs, thresholds, launch_at_login, linux_popup_corner)
   VALUES (1, 300, '[80.0,95.0]', 0, 'top_right');
   UPDATE settings SET notify_burning_fast = 1, notify_use_it_or_lose_it = 1 WHERE id = 1;"
[[ $(q "SELECT notify_burning_fast || notify_use_it_or_lose_it FROM settings") == 11 ]] || fail "switches not stored"
[[ $(lines) -eq 0 ]] || fail "the priming read posted: $(grep 'test notification' "$out/app.log")"
control "{\"status\": 200, \"used\": 50, \"reset_at\": $p1, \"weekly\": 30, \"weekly_reset_at\": $w1}"
n=$(lines); read_now; expect_new "$n" 2 "read 2: Burning fast and Use it or lose it"
n=$(lines); read_now; expect_new "$n" 0 "read 3: same cycle"
stop_app
n=$(lines); m=$(reads); start_app; wait_read "$m"; sleep 2
expect_new "$n" 0 "read 4 after a restart"
q "INSERT OR REPLACE INTO display_prefs (id, reset_display, amount_display, default_tab, privacy_mode, unify_claude, unify_codex) VALUES (1, 'countdown', 'left', 'priority', 1, 0, 0)"
p2=$(( $(date +%s) + 15000 )) w2=$((w1 + 3600))
control "{\"status\": 200, \"used\": 50, \"reset_at\": $p2, \"weekly\": 30, \"weekly_reset_at\": $w2}"
n=$(lines); read_now; expect_new "$n" 2 "read 5: new cycles"
n=$(lines); read_now; expect_new "$n" 0 "read 6: same cycle"
stop_app

grep 'headroom: test notification ' "$out/app.log" | sed 's/^.*headroom: test notification //' > "$out/notifications.txt"
echo "-- notifications"; cat "$out/notifications.txt"
perm=$(grep -m1 'notification permission' "$out/app.log" || echo "no permission line")
echo "-- OS delivery (not asserted): $perm"
check() { # <key prefix> <privacy on|off>
  local l c; c=$(grep -cF -- "$1" "$out/notifications.txt" || true)
  [[ $c -eq 1 ]] || fail "$c lines for $1"
  l=$(grep -F -- "$1" "$out/notifications.txt")
  [[ $l == *" posted=true "* ]] || fail "not posted: $l"
  if [[ $2 == on ]]; then
    local shown=${l#* posted=} # the banner text, after the ledger key (which holds the id)
    [[ $shown != *e2e* && $shown != *@* ]] || fail "Privacy Mode banner names the Account: $l"
  else
    [[ $l == *'body="e2e@example.com: '* ]] || fail "banner body does not name the Account: $l"
  fi
  echo "e2e-pace-alerts: ok $1"
}
check "burning|codex:acct-e2e|codex:primary|$p1 " off
check "use-it|codex:acct-e2e|codex:secondary|$w1 " off
check "burning|codex:acct-e2e|codex:primary|$p2 " on
check "use-it|codex:acct-e2e|codex:secondary|$w2 " on
[[ $(wc -l < "$out/notifications.txt" | tr -d ' ') -eq 4 ]] || fail "want exactly 4 notifications"
echo "e2e-pace-alerts: PASS"

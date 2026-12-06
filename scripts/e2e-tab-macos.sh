#!/usr/bin/env bash
# Keyboard Tab order on macOS (review chunk C, kit/controls.rs:96): every kit control is a Tab stop
# (Cx::web_focus, tab_visits_controls) even with Full Keyboard Access off, and Space / Return press
# the focused one. 1. Settings > General: Shift+Tab x4 from nothing focused reaches the Privacy Mode
# switch (the order ends privacy, channel x2, Check for updates); Space turns it on (display_prefs).
# 2. The popup (HEADROOM_OPEN_POPUP=1): Shift+Tab x3 reaches the footer's Dashboard button (the
# order ends dashboard, settings, more); Return opens the Dashboard.
# Test-endpoints build, fake Codex server, empty HOME, temp RUNE_DIRS_ROOT. Screenshots in <out-dir>.
#   scripts/e2e-tab-macos.sh <out-dir>
set -euo pipefail
out=${1:?usage: scripts/e2e-tab-macos.sh <out-dir>}
mkdir -p "$out"
# The app under test never sees the owner's logins: launch it through isolated.
source "$(dirname "$0")/e2e-env.sh"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
bin=$tmp/bin; mkdir -p "$bin"
for t in window-list key; do swiftc -O -o "$bin/$t" "scripts/$t.swift" 2>/dev/null; done
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
cport=$((20000 + RANDOM % 10000))
mkdir -p "$tmp/srv" "$tmp/codex"
now=$(date +%s)
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
printf '{"status":200,"used":55,"weekly":20}' > "$tmp/srv/control.json"
python3 scripts/fake-codex-server.py "$cport" "$tmp/srv" & pids+=($!)
sleep 1
fail() { echo "e2e: FAIL $*"; cp "$log" "$out/" 2>/dev/null || true; exit 1; }
ok() { echo "e2e: ok $*"; }
launch() { # <name> <env...>
  local name=$1; shift
  log="$tmp/app-$name.log"; root="$tmp/$name/root"; mkdir -p "$tmp/$name/home" "$root"
  isolated "$tmp/$name/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$cport" \
    HEADROOM_APPEARANCE=light HEADROOM_TEST_KEEP_POPUP=1 RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$root" "$@" \
    ./target/debug/headroom >>"$log" 2>&1 &
  HR_PID=$!; pids+=("$HR_PID")
  for _ in $(seq 1 75); do [ -n "$("$bin/window-list" "$HR_PID")" ] && break; sleep 0.2; done
  [ -n "$("$bin/window-list" "$HR_PID")" ] || fail "$name: no window"
  sleep 5
}
front() { osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $HR_PID) to true" >/dev/null; sleep 0.5; }
key() { "$bin/key" "$HR_PID" "$@"; sleep 0.4; }
# The window at least 300 wide (Settings 720, the popup 360; not the tray item). A popup that is
# still fading in can refuse a capture: the screenshot is evidence, the checks are the log and store.
shot() {
  local id; id=$("$bin/window-list" "$HR_PID" | awk '$4 >= 300 { print $1; exit }')
  if [ -n "$id" ] && screencapture -x -o -l "$id" "$out/$1.png"; then echo "shot $out/$1.png"; else echo "shot $1: no capture"; fi
}
db() { sqlite3 "$root/data/io.github.fasalzein.headroom/state.sqlite3" "$1"; }

# 1. Settings > General.
launch settings HEADROOM_TEST_SETTINGS=general
front; shot 1-general
[ "$(db 'SELECT privacy_mode FROM display_prefs' 2>/dev/null || echo 0)" != 1 ] || fail "privacy already on"
for _ in 1 2 3 4; do key 48 shift; done
shot 2-general-privacy-focused
key 49   # Space
sleep 1
shot 3-general-privacy-on
[ "$(db 'SELECT privacy_mode FROM display_prefs')" = 1 ] || fail "Shift+Tab x4 + Space did not turn Privacy Mode on"
ok "Settings: Tab reaches the Privacy Mode switch, Space presses it (stored)"
kill "$HR_PID"; sleep 1

# 2. The popup.
launch popup HEADROOM_OPEN_POPUP=1
front; shot 4-popup
for _ in 1 2 3; do key 48 shift; done
shot 5-popup-dashboard-focused
key 36   # Return
for _ in $(seq 20); do grep -q 'Dashboard opened' "$log" && break; sleep 0.25; done
grep -q 'Dashboard opened' "$log" || fail "Shift+Tab x3 + Return did not open the Dashboard"
ok "popup: Tab reaches the footer's Dashboard button, Return presses it"
echo "e2e: tab-macos passed"

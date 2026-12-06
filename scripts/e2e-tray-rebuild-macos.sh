#!/usr/bin/env bash
# Tray items rebuilt on the main thread (macOS): after Add account, Remove and a settings change
# the tray items match the stored Accounts and settings, and the log has no
# "tray unavailable" line (Rune: "macOS tray must be created on the main thread").
# Drives the Settings window of a test-endpoints build against a fake Codex server and a fake
# OpenRouter server. Empty HOME, temp RUNE_DIRS_ROOT, RUNE_CREDENTIALS=memory, RUNE_LOGIN_ITEM=memory.
# Steps: 1. Add an OpenRouter API key → items [Codex, OpenRouter]. 2. Remove OpenRouter → items
# [Codex]. 3. General → Tightest limit → items [Tightest]. 4. Alerts save → items unchanged.
# Screenshots per step into <out-dir>. Needs Accessibility and Screen Recording for the terminal.
#   scripts/e2e-tray-rebuild-macos.sh <out-dir>
set -euo pipefail
out=${1:?usage: scripts/e2e-tray-rebuild-macos.sh <out-dir>}
mkdir -p "$out"
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
for t in window-list click; do swiftc -O -o "$TMPDIR/hr-$t" "scripts/$t.swift" 2>/dev/null; done
tmp=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
cport=$((20000 + RANDOM % 10000)); oport=$((cport + 1))
mkdir -p "$tmp/srv" "$tmp/codex" "$tmp/home" "$tmp/or/api/v1" "$tmp/root"
now=$(date +%s)
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
printf '{"status":200,"used":55,"weekly":20}' > "$tmp/srv/control.json"
cp crates/providers/tests/fixtures/openrouter/key-standard.json "$tmp/or/api/v1/key"
cp crates/providers/tests/fixtures/openrouter/credits.json "$tmp/or/api/v1/credits"
python3 scripts/fake-codex-server.py "$cport" "$tmp/srv" & pids+=($!)
python3 -m http.server "$oport" --bind 127.0.0.1 --directory "$tmp/or" >/dev/null 2>&1 & pids+=($!)
sleep 1
data="$tmp/root/data/io.github.fasalzein.headroom"; db="$data/state.sqlite3"
log="$tmp/app.log"
q() { sqlite3 "$db" "$1"; }
fail() { echo "e2e: FAIL $*"; grep -n "tray" "$log" | tail -20; cp "$log" "$out/app.log"; exit 1; }
ok() { echo "e2e: ok $*"; }
isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$cport" \
  HEADROOM_OPENROUTER_BASE_URL="http://127.0.0.1:$oport" HEADROOM_APPEARANCE=light \
  HEADROOM_TEST_SETTINGS=add RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" \
  ./target/debug/headroom >>"$log" 2>&1 &
HR_PID=$!; pids+=("$HR_PID")
for _ in $(seq 1 50); do [ -n "$("$TMPDIR/hr-window-list" "$HR_PID")" ] && break; sleep 0.2; done
sleep 4
S=720
win() { "$TMPDIR/hr-window-list" "$HR_PID" | awk -v w="$1" '$4 == w { print; exit }'; }
shot() { local id; id=$(win $S | cut -d' ' -f1); screencapture -x -o -l "$id" "$out/$1.png"; echo "shot $out/$1.png"; }
front() { osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $HR_PID) to true" >/dev/null; }
click() {  # click <x> <y>: Settings-window points; a first click on the title bar makes it key
  local id x y w h; read -r id x y w h < <(win $S); [ -n "$id" ] || fail "no Settings window"
  front; "$TMPDIR/hr-click" "$((x + w / 2))" "$((y + 8))"; sleep 0.3
  "$TMPDIR/hr-click" "$((x + $1))" "$((y + $2))"; sleep 1
}
type_text() { osascript -e "tell application \"System Events\" to keystroke \"$1\""; sleep 0.5; }
# items <want>: the last "tray items" line, and every item of it shown after that line.
items() {
  local want=$1 line
  for _ in $(seq 1 20); do
    line=$(grep -n "tray items \|items \[" "$log" | tail -1)
    case $line in *"$want"*) break ;; esac
    sleep 0.5
  done
  case $line in *"$want"*) ;; *) fail "tray items: want $want, last: $line" ;; esac
  grep -q "tray unavailable" "$log" && fail "log: $(grep -m1 'tray unavailable' "$log")"
  ok "tray items $want, no 'tray unavailable'"
}
items "[Provider(Codex)]"
# 1. Add account → OpenRouter tile → key → Add (sheet coordinates as e2e-uifix-macos.sh).
click 580 344; click 275 461; type_text "sk-or-v1-e2e-not-a-real-key"; click 425 461; sleep 5
[ "$(q "select source from accounts where id like 'openrouter:%'")" = signed_in ] || fail "OpenRouter Account not stored"
items "[Provider(Codex), Provider(OpenRouter)]"
shot 01-openrouter-added
click 660 154; sleep 1   # Done
# 2. Remove OpenRouter (row 2): More → Remove… → confirm. The keychain delete runs on a worker.
click 663 182; read -r id x y w h < <(win $S); "$TMPDIR/hr-click" "$((x + 683))" "$((y + 182 + 60))"; sleep 1
click 641 256; sleep 4
[ "$(q "select count(*) from accounts where id like 'openrouter:%'")" = 0 ] || fail "not removed"
items "[Provider(Codex)]"
shot 02-openrouter-removed
# 3. General → Tightest limit.
click 448 64; click 520 221; sleep 3
[ "$(q "select tray_mode from settings")" = tightest_limit ] || fail "tray mode $(q "select tray_mode from settings")"
items "[Tightest]"
shot 03-tightest
# 4. Alerts → Warn − (a save that keeps the tray mode): the items stay, still no error line.
click 360 64; click 597 131; sleep 4
items "[Tightest]"
shot 04-alerts-saved
kill "$HR_PID"; wait "$HR_PID" 2>/dev/null || true
cp "$log" "$out/app.log"
echo "e2e: all steps passed; screenshots in $out"

#!/usr/bin/env bash
# One tray item whose title is the Pinned Accounts' percentages (docs/design.md, Tray), driven
# through the Settings window of a test-endpoints build against a fake Codex server and a fake
# OpenRouter server (OPENROUTER_API_KEY: a Detected Account). Empty HOME, temp RUNE_DIRS_ROOT,
# RUNE_CREDENTIALS=memory, RUNE_LOGIN_ITEM=memory.
# Steps: 1. Codex + OpenRouter, nothing pinned: one item, title the tightest % across both.
# 2. Pins stored (OpenRouter, then Codex; the Settings chips and the popup menu write the same
# column through Store::set_pinned), relaunch: title "<OpenRouter %>  55%" in pin order, Settings
# General shows both chips pinned.
# Hidden and removed Pinned Accounts are covered by the tray_title property (tray.rs).
# Screenshots per step into <out-dir>. Needs Accessibility and Screen Recording for the terminal.
#   scripts/e2e-tray-pins-macos.sh <out-dir>
set -euo pipefail
out=${1:?usage: scripts/e2e-tray-pins-macos.sh <out-dir>}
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
launch() { # <extra env...>
  isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$cport" \
    HEADROOM_OPENROUTER_BASE_URL="http://127.0.0.1:$oport" OPENROUTER_API_KEY=sk-or-v1-e2e-not-a-real-key \
    HEADROOM_APPEARANCE=light RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" "$@" \
    ./target/debug/headroom >>"$log" 2>&1 &
  HR_PID=$!; pids+=("$HR_PID")
}
launch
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
# title <want>: the last "tray title" line is <want>; one tray item only, never "tray unavailable".
title() {
  local want=$1 line
  for _ in $(seq 1 30); do
    line=$(grep "tray title " "$log" | tail -1)
    [ "$line" = "headroom: tray title $want" ] && break
    sleep 0.5
  done
  [ "$line" = "headroom: tray title $want" ] || fail "tray title: want '$want', last: '$line'"
  grep -q "tray unavailable" "$log" && fail "log: $(grep -m1 'tray unavailable' "$log")"
  [ "$(grep -c "tray item shown" "$log")" = 1 ] || fail "tray items built: $(grep -c "tray item shown" "$log")"
  ok "tray title '$want', one item"
}
menubar() { # <name>: the menu bar band at this run's tray item
  local pos x
  pos=$(osascript -e "tell application \"System Events\" to tell (first process whose unix id is $HR_PID) to get position of menu bar item 1 of menu bar 1" 2>/dev/null) || return 0
  x=${pos%%,*}
  screencapture -x -R "$((x > 300 ? x - 300 : 0)),0,600,30" "$out/$1.png" && echo "shot $out/$1.png"
}
# 1. Nothing pinned: the tightest limit across Codex (55%) and OpenRouter.
for _ in $(seq 1 30); do grep -q "OpenRouter account .*: ok" "$log" && grep -q "Codex account .*: ok" "$log" && break; sleep 0.5; done
tightest=$(python3 - "$log" <<'PY'
import re, sys
pcts = [float(p) for line in open(sys.argv[1]) if " account " in line and ": ok" in line
        for p in re.findall(r" ([0-9.]+)%", line)]
print(f"{round(max(pcts))}%")
PY
)
title "$tightest"
menubar 01-menubar-tightest
or_pct=$(python3 - "$log" <<'PY'
import re, sys
pcts = [float(p) for line in open(sys.argv[1]) if "OpenRouter account" in line and ": ok" in line
        for p in re.findall(r" ([0-9.]+)%", line)]
print(f"{round(max(pcts))}%")
PY
)
[ "$or_pct" != "55%" ] || fail "the OpenRouter fixture should differ from Codex's 55%"
kill "$HR_PID"; wait "$HR_PID" 2>/dev/null || true
# 2. Pin OpenRouter first, Codex second; relaunch with Settings → General open.
or_id=$(q "select id from accounts where id like 'openrouter:%'")
q "update accounts set pin = 1 where id = '$or_id'; update accounts set pin = 2 where id = 'codex:acct-e2e'"
: > "$log"
launch HEADROOM_TEST_SETTINGS=general
for _ in $(seq 1 50); do [ -n "$(win $S)" ] && break; sleep 0.2; done
title "$or_pct  55%"
menubar 02-menubar-pinned
sleep 1
shot 02-settings-general-pinned
kill "$HR_PID"; wait "$HR_PID" 2>/dev/null || true
cp "$log" "$out/app.log"
echo "e2e: all steps passed; screenshots in $out"

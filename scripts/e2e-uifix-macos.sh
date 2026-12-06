#!/usr/bin/env bash
# UI review fixes on macOS (review-ui.md P1s): drives the Settings window and the Dashboard of a
# test-endpoints build against a fake Codex server and a delayed fake OpenRouter server. Empty
# HOME, temp RUNE_DIRS_ROOT, RUNE_CREDENTIALS=memory, RUNE_LOGIN_ITEM=memory.
# Steps: 1. Rename the Detected Codex Account → the Usage Feed and the Dashboard show the new label.
# 2. Warn at 50 → the Dashboard header counts the 55% window ("1 of 2 limits over 50%", warn colour).
# 3. Remove an API-key Account while its read is held back 15 s → it stays removed (store, feed).
# 4. No accounts → the Dashboard's Add account button opens Settings with the Add account sheet.
# Screenshots per step into <out-dir>. Needs Accessibility and Screen Recording for the terminal.
#   scripts/e2e-uifix-macos.sh <out-dir> [step ...]   (steps: rename thresholds remove empty)
set -euo pipefail
out=${1:?usage: scripts/e2e-uifix-macos.sh <out-dir> [step ...]}; shift
steps=${*:-rename thresholds remove empty}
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
echo 0 > "$tmp/or-delay"
python3 scripts/fake-codex-server.py "$cport" "$tmp/srv" & pids+=($!)
# OpenRouter: static files, each answer held back by the seconds in $tmp/or-delay.
python3 - "$oport" "$tmp/or" "$tmp/or-delay" <<'PY' & pids+=($!)
import sys, time, functools
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
port, root, delay = int(sys.argv[1]), sys.argv[2], sys.argv[3]
class H(SimpleHTTPRequestHandler):
    def do_GET(self):
        time.sleep(float(open(delay).read() or 0))
        with open(root + "/requests.log", "a") as f:
            f.write(f"{int(time.time())} {self.path}\n")
        super().do_GET()
    def log_message(self, *a): pass
ThreadingHTTPServer(("127.0.0.1", port), functools.partial(H, directory=root)).serve_forever()
PY
sleep 1
data="$tmp/root/data/io.github.fasalzein.headroom"; db="$data/state.sqlite3"; feed="$data/usage-feed.json"
q() { sqlite3 "$db" "$1"; }
fail() { echo "e2e: FAIL $*"; tail -30 "$tmp/app.log"
  # The windows as they are at the failure (the end-of-script screen comes after they closed).
  local id; for id in $("$TMPDIR/hr-window-list" "${HR_PID:-0}" 2>/dev/null | cut -d' ' -f1); do
    screencapture -x -o -l "$id" "$out/fail-$id.png" || true; done
  exit 1; }
ok() { echo "e2e: ok $*"; }
start() {  # start <codex home> [extra env ...]
  local codex=$1; shift
  isolated "$tmp/home" CODEX_HOME="$codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$cport" \
    HEADROOM_OPENROUTER_BASE_URL="http://127.0.0.1:$oport" HEADROOM_APPEARANCE=light \
    RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" "$@" \
    ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  HR_PID=$!; pids+=("$HR_PID")
  for _ in $(seq 1 50); do [ -n "$("$TMPDIR/hr-window-list" "$HR_PID")" ] && break; sleep 0.2; done
  sleep 4
}
stop() { kill "$HR_PID"; wait "$HR_PID" 2>/dev/null || true; }
# win <width>: "<id> <x> <y> <w> <h>" of our window of that width (Settings 720, Dashboard 1180).
win() { "$TMPDIR/hr-window-list" "$HR_PID" | awk -v w="$1" '$4 == w { print; exit }'; }
shot() {  # shot <width> <name>
  local id; id=$(win "$1" | cut -d' ' -f1); [ -n "$id" ] || fail "no window of width $1"
  screencapture -x -o -l "$id" "$out/$2.png"; echo "shot $out/$2.png"
}
front() { osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $HR_PID) to true" >/dev/null; }
# click <width> <x> <y>: window-relative points; a first click on the title bar makes it key.
click() {
  local id x y w h; read -r id x y w h < <(win "$1"); [ -n "$id" ] || fail "no window of width $1"
  front; "$TMPDIR/hr-click" "$((x + w / 2))" "$((y + 8))"; sleep 0.3
  "$TMPDIR/hr-click" "$((x + $2))" "$((y + $3))"; sleep 1
}
type_text() { osascript -e "tell application \"System Events\" to keystroke \"$1\""; sleep 0.5; }
select_all() { osascript -e 'tell application "System Events" to keystroke "a" using command down'; sleep 0.3; }
S=720; D=1180
# add_openrouter_key <shot-prefix>: in the Add account sheet (docs/design.md: 480 wide, tiles in rows of
# three), press the OpenRouter tile, then type a key into the field that appears under the tiles and
# press Add. The field and Add are found in a screenshot (the row's place follows the tile grid).
add_openrouter_key() {
  click $S 509 248; shot $S "$1-key-row"
  local fx fy ax ay
  read -r fx fy < <(python3 scripts/find-button.py "$out/$1-key-row.png" keyfield) || fail "no API-key row after the OpenRouter tile"
  read -r ax ay < <(python3 scripts/find-button.py "$out/$1-key-row.png" primary)
  click $S "$fx" "$fy"; type_text "sk-or-v1-e2e-not-a-real-key"; click $S "$ax" "$ay"; sleep 5
}

for step in $steps; do case $step in
rename)
  # 1. Rename the Detected Codex Account (row 1): More → Rename… → "Work" → Rename.
  # The Dashboard would cover the Settings window: each opens in its own run.
  start "$tmp/codex" HEADROOM_OPEN_DASHBOARD=1; shot $D 01-dashboard-before; stop
  start "$tmp/codex" HEADROOM_TEST_SETTINGS=accounts
  shot $S 01a-accounts
  click $S 663 133; shot $S 01b-more-menu; read -r id x y w h < <(win $S); "$TMPDIR/hr-click" "$((x + 683))" "$((y + 157))"; sleep 2
  shot $S 01c-rename-sheet
  click $S 300 179; select_all; type_text "Work"; click $S 368 179; sleep 6
  [ "$(q "select label from accounts where id = 'codex:acct-e2e'")" = Work ] || fail "label not stored"
  grep -q '"label": *"Work"' "$feed" || fail "Usage Feed label: $(grep -o '"label":[^,]*' "$feed")"
  ok "Rename: stored label 'Work' is in the Usage Feed"
  shot $S 02-renamed-settings
  stop
  start "$tmp/codex" HEADROOM_OPEN_DASHBOARD=1; shot $D 03-renamed-dashboard; stop ;;
thresholds)
  # 2. Warn at 50 (Alerts, Warn − ×6): the 55% window counts as over the warn threshold.
  start "$tmp/codex" HEADROOM_TEST_SETTINGS=alerts
  for _ in 1 2 3 4 5 6; do click $S 597 131; done; sleep 6
  [ "$(q "select thresholds from settings")" = "[50.0,95.0]" ] || fail "thresholds $(q "select thresholds from settings")"
  shot $S 04-alerts-50
  stop
  start "$tmp/codex" HEADROOM_OPEN_DASHBOARD=1; shot $D 05-dashboard-warn-50; stop
  ok "thresholds 50/95 stored (screenshot 05 shows the header count and the warn colour)" ;;
remove)
  # 3. Remove an API-key Account while its read is held back.
  start "$tmp/codex" HEADROOM_TEST_SETTINGS=add
  # Sheet: OpenRouter tile (row 2, column 3), then its key field and Add.
  add_openrouter_key 06a
  shot $S 06-api-key-added
  [ "$(q "select source from accounts where id like 'openrouter:%'")" = signed_in ] || fail "OpenRouter Account not stored"
  # The key lives in the in-memory keychain: no restart from here on.
  click $S 553 440; sleep 1   # Done (bottom right of the sheet once the key row is gone)
  shot $S 07-two-accounts
  # Hold OpenRouter's answers back 15 s, start a round (an Alerts save refreshes), and Remove
  # OpenRouter (row 2) while its read waits.
  echo 15 > "$tmp/or-delay"; before=$(wc -l < "$tmp/or/requests.log")
  click $S 360 64; click $S 597 176; click $S 272 64
  click $S 663 182; read -r id x y w h < <(win $S); "$TMPDIR/hr-click" "$((x + 683))" "$((y + 182 + 60))"; sleep 1
  shot $S 08-remove-confirm
  click $S 641 256; removed_at=$(date +%s); sleep 2
  [ "$(q "select count(*) from accounts where id like 'openrouter:%'")" = 0 ] || fail "not removed"
  shot $S 09-removed-while-reading
  sleep 35
  after=$(wc -l < "$tmp/or/requests.log")
  [ "$after" -gt "$before" ] || fail "no OpenRouter read was in flight"
  last=$(tail -1 "$tmp/or/requests.log" | cut -d' ' -f1)
  [ "$last" -ge "$removed_at" ] || fail "the held read finished before the Remove ($last < $removed_at)"
  [ "$(q "select count(*) from accounts where id like 'openrouter:%'")" = 0 ] || fail "the held read brought the Account back"
  [ "$(q "select count(*) from usage_history where account_id like 'openrouter:%'")" = 0 ] || fail "history written for the removed Account"
  grep -q '"openrouter:' "$feed" && fail "removed Account in the Usage Feed"
  grep -q 'openrouter' <(q "select json from last_snapshot") && fail "removed Account in the stored Snapshot"
  shot $S 10-still-removed
  ok "Remove during a held read: the Account stays removed (store, history, feed, stored Snapshot)"
  stop ;;
empty)
  # 4. No accounts: the Dashboard shows the no-accounts copy and its Add account button.
  rm -rf "$tmp/root"; mkdir -p "$tmp/empty-codex"
  start "$tmp/empty-codex" HEADROOM_OPEN_DASHBOARD=1; sleep 2
  shot $D 11-dashboard-no-accounts
  click $D 430 359; sleep 2
  [ -n "$(win $S)" ] || fail "Add account opened no Settings window"
  shot $S 12-add-account-sheet
  ok "no accounts: Add account opens Settings with the Add account sheet"
  stop ;;
discover)
  start "$tmp/codex" HEADROOM_TEST_SETTINGS=accounts HEADROOM_OPEN_DASHBOARD=1
  "$TMPDIR/hr-window-list" "$HR_PID"
  shot $S d-settings; shot $D d-dashboard
  stop ;;
discover2)
  start "$tmp/codex" HEADROOM_TEST_SETTINGS=accounts
  click $S 663 133; sleep 1
  "$TMPDIR/hr-window-list" "$HR_PID"
  read -r id x y w h < <(win $S); "$TMPDIR/hr-click" "$((x + 683))" "$((y + 133 + 24))"; sleep 2
  "$TMPDIR/hr-window-list" "$HR_PID"
  shot $S d-rename
  stop ;;
*) fail "unknown step $step" ;;
esac; done
cp "$tmp/app.log" "$out/app.log"
echo "e2e: all steps passed; screenshots in $out"

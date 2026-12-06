#!/usr/bin/env bash
# Dashboard row drawer: Reset Credits (docs/design.md, Row detail) on macOS, against the fake Codex
# server only (never a real spend endpoint). The drawer reuses the popup's Reset Credit list, panel
# and worker (crates/app/src/reset_spend.rs): same confirm question, Cancel, Escape, Reset now, and
# the same stored pending spend. Steps: 1. Click the 5-hour row → the drawer shows the collapsed
# "2 reset credits ▸" row. 2. Expand it → one row per credit (kind, expiry) with Use. 3. Use on the
# second row → the confirm panel. 4. Escape → back to the list, nothing sent. 5. Escape → the list
# collapses. 6. Escape → the drawer closes and focus returns to the row (keyboard focus ring).
# 7. Row → expand → second row's Use → Reset now → one spend naming that row's credit (credit_0:
# the fake's credits expire soonest-first in reverse id order), the stored pending spend cleared,
# the Account read again. Nothing scrolls the drawer by hand: at the default window size the
# collapsed row sits near the bottom edge, so an open panel moves right under the drawer's figure
# (dashboard/drawer.rs) and the confirm step shows without scrolling.
# Screenshots per step into <out-dir>.
#   scripts/e2e-drawer-credit-macos.sh <out-dir>
set -euo pipefail
out=${1:?usage: scripts/e2e-drawer-credit-macos.sh <out-dir>}
mkdir -p "$out"
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
bin=$tmp/bin; mkdir -p "$bin"
for t in window-list click key move; do swiftc -O -o "$bin/$t" "scripts/$t.swift" 2>/dev/null; done
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
port=$((20000 + RANDOM % 10000))
mkdir -p "$tmp/srv" "$tmp/codex" "$tmp/home" "$tmp/root"
now=$(date +%s)
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
printf '{"status":200,"used":91,"weekly":40,"credits":2,"consume":["ok"]}' > "$tmp/srv/control.json"
python3 scripts/fake-codex-server.py "$port" "$tmp/srv" & pids+=($!)
sleep 1
db="$tmp/root/data/io.github.fasalzein.headroom/state.sqlite3"
log="$tmp/app.log"
fail() { echo "e2e: FAIL $*"; tail -20 "$log"; cp "$log" "$out/app.log"; exit 1; }
ok() { echo "e2e: ok $*"; }
isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$port" \
  HEADROOM_APPEARANCE=light HEADROOM_OPEN_DASHBOARD=1 RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" \
  ./target/debug/headroom >>"$log" 2>&1 &
HR_PID=$!; pids+=("$HR_PID")
D=1180
win() { "$bin/window-list" "$HR_PID" | awk -v w="$D" '$4 == w { print; exit }'; }
for _ in $(seq 1 50); do [ -n "$(win)" ] && break; sleep 0.2; done
sleep 5
shot() { local id; id=$(win | cut -d' ' -f1); [ -n "$id" ] || fail "no Dashboard"; screencapture -x -o -l "$id" "$out/$1.png"; echo "shot $out/$1.png"; }
front() { osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $HR_PID) to true" >/dev/null; }
click() {  # click <x> <y>: Dashboard window points (title bar 32 pt); a title-bar click first makes it key
  local id x y w h; read -r id x y w h < <(win); [ -n "$id" ] || fail "no Dashboard"
  front; "$bin/click" "$((x + w / 2))" "$((y + 8))"; sleep 0.3
  "$bin/click" "$((x + $1))" "$((y + $2))"; sleep 1.5
}
escape() { front; "$bin/key" "$HR_PID" 53; sleep 1; }
posts() { grep -c ' POST ' "$tmp/srv/requests.log" 2>/dev/null || true; }
primary() { python3 scripts/find-button.py "$out/$1.png" primary >/dev/null 2>&1; }
ROW=332
# Points in the Dashboard window: the drawer's right padding (no row under it: no hover fill) and the
# column inside the drawer's right-aligned buttons, below the window header.
PAD_X=1170; BTN_X=1150; BTN_MIN_Y=120
uses() { python3 scripts/find-button.py "$out/$1.png" uses $BTN_X $BTN_MIN_Y; }
press_shot() { # <kind> <png name>: finds the button in the screenshot and clicks it (window points)
  local xy id x y w h
  xy=($(python3 scripts/find-button.py "$out/$2.png" "$1" $BTN_X $BTN_MIN_Y)) || fail "no $1 button in $2"
  read -r id x y w h < <(win)
  front; "$bin/click" "$((x + xy[0]))" "$((y + xy[1]))"; sleep 1.5
}
lists() { grep -c 'rate-limit-reset-credits' "$tmp/srv/requests.log" 2>/dev/null || true; }
expand() { # clicks the collapsed row (its height moves with the drawer's layout: tries a few points,
  # done once the credits are read), then moves the pointer into the drawer's right padding (a
  # hover fill reads as a button)
  local id x y w h before ty
  before=$(lists)
  for ty in 720 735 750 705; do
    click 800 "$ty"
    [ "$(lists)" -gt "$before" ] && break
  done
  read -r id x y w h < <(win); "$bin/move" "$((x + PAD_X))" "$((y + 300))"; sleep 0.8
}
# 1. The 5-hour row opens the drawer with the collapsed "2 reset credits ▸" row (no Use yet).
click 300 $ROW; shot 01-drawer
[ "$(uses 01-drawer)" = 0 ] || fail "a Use button shows before the credits are expanded"
# 2. Expanding lists the credits (a read): one row per credit with Use.
expand; shot 02-credit-list
grep -q 'rate-limit-reset-credits' "$tmp/srv/requests.log" || fail "credits not listed"
[ "$(uses 02-credit-list)" = 2 ] || fail "expected 2 credit rows with Use, got $(uses 02-credit-list)"
ok "the expanded list shows one row per credit"
# 3. Use on the second row: its confirm panel.
press_shot use2 02-credit-list; shot 03-confirm
primary 03-confirm || fail "no confirm panel (Reset now) after Use"
ok "Use opens the confirm panel"
# 4. Escape goes back to the list; nothing was sent.
escape; shot 04-escape-back-to-list
primary 04-escape-back-to-list && fail "Escape did not cancel the panel"
[ "$(uses 04-escape-back-to-list)" = 2 ] || fail "Escape did not go back to the list"
[ "$(posts)" = 0 ] || fail "a spend was sent"
ok "Escape goes back to the list, nothing sent"
# 5. Escape collapses the list.
escape; shot 05-escape-collapses
[ "$(uses 05-escape-collapses)" = 0 ] || fail "Escape did not collapse the list"
# 6. Escape again: the drawer closes and the row has keyboard focus (its ring, screenshot 06).
escape; shot 06-drawer-closed-row-focused
# The ring's left edge, left of the row's text and bars.
ring=$(python3 scripts/region.py blue "$out/06-drawer-closed-row-focused.png" 14 310 30 356)
[ "$ring" -gt 20 ] || fail "no focus ring on the 5-hour row after Escape ($ring blue pixels)"
ok "Escape closed the drawer; focus ring on the 5-hour row ($ring blue pixels)"
# 7. Reset now: one spend naming the second row's credit; the pending spend is cleared on the answer.
click 300 $ROW; expand; shot 07-credit-list-again
press_shot use2 07-credit-list-again; shot 08-confirm-again
primary 08-confirm-again || fail "no confirm panel the second time"
press_shot primary 08-confirm-again; sleep 4; shot 09-reset-done
[ "$(posts)" = 1 ] || fail "spends sent: $(posts)"
python3 -c 'import json,sys; b=json.loads(open(sys.argv[1]).readline())["body"]; assert b["credit_id"] == "credit_0", b' "$tmp/srv/spends.log" \
  || fail "the spend did not name the second row's credit (credit_0): $(cat "$tmp/srv/spends.log")"
[ "$(sqlite3 "$db" "select count(*) from pending_spend")" = 0 ] || fail "pending spend left in the store"
awk '/POST/ {p = NR} /wham\/usage/ {u = NR} END {exit !(p && u > p)}' "$tmp/srv/requests.log" || fail "the Account was not read again after the spend"
ok "Reset now: one spend of credit_0, pending spend cleared, Account read again"
kill "$HR_PID"; wait "$HR_PID" 2>/dev/null || true
cp "$log" "$out/app.log"
echo "e2e: all steps passed; screenshots in $out"

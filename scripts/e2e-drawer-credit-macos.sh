#!/usr/bin/env bash
# Dashboard row drawer: "Use reset credit" (docs/design.md, Row detail) on macOS, against the fake
# Codex server only (never a real spend endpoint). The drawer reuses the popup's Reset Credit panel
# and worker (crates/app/src/reset_spend.rs): same confirm question, Cancel, Escape, Reset now, and
# the same stored pending spend. Steps: 1. Click the 5-hour row → the drawer shows "Use reset
# credit". 2. Use reset credit → the confirm panel. 3. Escape → the panel is cancelled, the drawer
# stays, nothing sent. 4. Escape again → the drawer closes and focus returns to the row (keyboard
# focus ring). 5. Row → Use reset credit → Reset now → one spend sent, the stored pending spend
# cleared, the Account read again. Screenshots per step into <out-dir>.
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
for t in window-list click key; do swiftc -O -o "$bin/$t" "scripts/$t.swift" 2>/dev/null; done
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
ROW=332; USE="1100 720"; RESET="1103 776"
# 1. The 5-hour row opens the drawer with "Use reset credit".
click 300 $ROW; shot 01-drawer
# 2. Use reset credit: the credits are listed (a read), then the confirm panel.
click $USE; shot 02-confirm
primary 02-confirm || fail "no confirm panel (Reset now) after Use reset credit"
grep -q 'rate-limit-reset-credits' "$tmp/srv/requests.log" || fail "credits not listed"
ok "Use reset credit opens the confirm panel"
# 3. Escape cancels the panel; the drawer stays; nothing was sent.
escape; shot 03-escape-cancels-panel
primary 03-escape-cancels-panel && fail "Escape did not cancel the panel"
[ "$(posts)" = 0 ] || fail "a spend was sent"
ok "Escape cancels the panel, nothing sent"
# 4. Escape again: the drawer closes and the row has keyboard focus (its ring, screenshot 04).
escape; shot 04-drawer-closed-row-focused
python3 scripts/find-button.py "$out/04-drawer-closed-row-focused.png" use >/dev/null 2>&1 && fail "the drawer is still open"
# The ring's left edge, left of the row's text and bars.
ring=$(python3 scripts/region.py blue "$out/04-drawer-closed-row-focused.png" 14 310 30 356)
[ "$ring" -gt 20 ] || fail "no focus ring on the 5-hour row after Escape ($ring blue pixels)"
ok "Escape closed the drawer; focus ring on the 5-hour row ($ring blue pixels)"
# 5. Reset now: one spend, the pending spend stored during the request is cleared on the answer.
click 300 $ROW; click $USE; shot 05-confirm-again
primary 05-confirm-again || fail "no confirm panel the second time"
click $RESET; sleep 4; shot 06-reset-done
[ "$(posts)" = 1 ] || fail "spends sent: $(posts)"
[ "$(sqlite3 "$db" "select count(*) from pending_spend")" = 0 ] || fail "pending spend left in the store"
awk '/POST/ {p = NR} /wham\/usage/ {u = NR} END {exit !(p && u > p)}' "$tmp/srv/requests.log" || fail "the Account was not read again after the spend"
ok "Reset now: one spend, pending spend cleared, Account read again"
kill "$HR_PID"; wait "$HR_PID" 2>/dev/null || true
cp "$log" "$out/app.log"
echo "e2e: all steps passed; screenshots in $out"

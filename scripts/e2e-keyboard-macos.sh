#!/usr/bin/env bash
# Keyboard and pointer affordances in the Settings window (docs/design.md, Buttons and Account row)
# on macOS: 1. Focus an Account row's grip and press Down → the row moves one place, the order is
# stored, and the grip it moved with shows the 2 px `fill` focus ring. 2. Up → back. 3. The pointer
# over a default button (an Add account sheet tile) → its fill changes to `btn-h`.
# Test-endpoints build against a fake Codex server and a fake OpenRouter server. Empty HOME, temp
# RUNE_DIRS_ROOT, RUNE_CREDENTIALS=memory, RUNE_LOGIN_ITEM=memory. Screenshots into <out-dir>.
#   scripts/e2e-keyboard-macos.sh <out-dir>
set -euo pipefail
out=${1:?usage: scripts/e2e-keyboard-macos.sh <out-dir>}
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
db="$tmp/root/data/io.github.fasalzein.headroom/state.sqlite3"
log="$tmp/app.log"
q() { sqlite3 "$db" "$1"; }
fail() { echo "e2e: FAIL $*"; cp "$log" "$out/app.log"; exit 1; }
ok() { echo "e2e: ok $*"; }
missed=0
miss() { echo "e2e: FAIL $*"; missed=$((missed + 1)); }  # a check that fails; the run goes on
isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$cport" \
  HEADROOM_OPENROUTER_BASE_URL="http://127.0.0.1:$oport" HEADROOM_APPEARANCE=light \
  HEADROOM_TEST_SETTINGS=add RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" \
  ./target/debug/headroom >>"$log" 2>&1 &
HR_PID=$!; pids+=("$HR_PID")
S=720
win() { "$bin/window-list" "$HR_PID" | awk -v w="$S" '$4 == w { print; exit }'; }
for _ in $(seq 1 50); do [ -n "$(win)" ] && break; sleep 0.2; done
sleep 4
shot() { local id; id=$(win | cut -d' ' -f1); screencapture -x -o -l "$id" "$out/$1.png"; echo "shot $out/$1.png"; }
front() { osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $HR_PID) to true" >/dev/null; }
click() {  # click <x> <y>: Settings-window points; a first click on the title bar makes it key
  local id x y w h; read -r id x y w h < <(win); [ -n "$id" ] || fail "no Settings window"
  front; "$bin/click" "$((x + w / 2))" "$((y + 8))"; sleep 0.3
  "$bin/click" "$((x + $1))" "$((y + $2))"; sleep 1
}
move() { local id x y w h; read -r id x y w h < <(win); "$bin/move" "$((x + $1))" "$((y + $2))"; sleep 0.8; }
key() { front; "$bin/key" "$HR_PID" "$1"; sleep 1.5; }
type_text() { osascript -e "tell application \"System Events\" to keystroke \"$1\""; sleep 0.5; }
order() { q "select group_concat(id, ' ') from (select id from accounts order by position is null, position, id)"; }
# 3 first, while the sheet is open: the pointer away from, then over, the OpenRouter tile.
move 360 30; shot 01-tile-rest
# The OpenRouter tile (row 2, column 3 of the Add account sheet's tiles): 440-580 x 231-265 points.
move 509 248; shot 02-tile-hover
changed=$(python3 scripts/region.py diff "$out/01-tile-rest.png" "$out/02-tile-hover.png" 550 236 576 260)
if [ "$changed" -gt 200 ]; then ok "hover: the tile's fill changes under the pointer ($changed pixels)"; else miss "hover did not change the tile fill ($changed pixels)"; fi
# Two Accounts: add an OpenRouter key (the field and Add found in a screenshot, as e2e-uifix-macos.sh), then Done.
click 509 248; shot 02a-key-row
read -r fx fy < <(python3 scripts/find-button.py "$out/02a-key-row.png" keyfield) || fail "no API-key row after the OpenRouter tile"
read -r ax ay < <(python3 scripts/find-button.py "$out/02a-key-row.png" primary)
click "$fx" "$fy"; type_text "sk-or-v1-e2e-not-a-real-key"; click "$ax" "$ay"; sleep 5
click 553 440; sleep 1   # Done, bottom right of the sheet once the key row is gone
shot 02b-two-accounts
before=$(order); echo "e2e: order $before"
[ "$(echo "$before" | wc -w)" -eq 2 ] || fail "want two Accounts after adding the OpenRouter key: $before"
[ "$(echo "$before" | cut -d' ' -f1)" = codex:acct-e2e ] || fail "Codex is not first: $before"
# 1. Focus row 1's grip with a click, then Down.
click 49 133; shot 03-grip-focused
key 125; shot 04-moved-down
after=$(order); echo "e2e: order $after"
if [ "$(echo "$after" | cut -d' ' -f2)" = codex:acct-e2e ]; then ok "Down moved Codex to row 2 (stored)"
  ring=$(python3 scripts/region.py blue "$out/04-moved-down.png" 36 162 62 204)
  if [ "$ring" -gt 20 ]; then ok "focus ring on the moved grip ($ring blue pixels)"; else miss "no focus ring around row 2's grip ($ring blue pixels)"; fi
  # 2. Up moves it back.
  key 126; shot 05-moved-up
  if [ "$(order)" = "$before" ]; then ok "Up restored the order"; else miss "Up did not restore the order: $(order)"; fi
else
  miss "Down did not move Codex to row 2: $after"
  ring=$(python3 scripts/region.py blue "$out/03-grip-focused.png" 36 113 62 155)
  if [ "$ring" -gt 20 ]; then ok "focus ring on the focused grip ($ring blue pixels)"; else miss "no focus ring around row 1's grip ($ring blue pixels)"; fi
fi
kill "$HR_PID"; wait "$HR_PID" 2>/dev/null || true
cp "$log" "$out/app.log"
[ "$missed" = 0 ] || { echo "e2e: $missed checks failed; screenshots in $out"; exit 1; }
echo "e2e: all steps passed; screenshots in $out"

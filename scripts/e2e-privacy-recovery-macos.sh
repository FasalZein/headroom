#!/usr/bin/env bash
# Privacy Mode in Settings and the Priority tab's recovery button on macOS, against the fake Codex
# server (one Detected Account whose label is its login e-mail, e2e@example.com).
#  1. Privacy Mode off: Settings > Accounts shows the e-mail (Vision OCR of the window: the control
#     that proves OCR reads the name).
#  2. Privacy Mode on (display_prefs row): Settings > Accounts and Settings > General (Menu bar chips)
#     show no "e2e" and no "@" anywhere in the window.
#  3. The server answers 401 (login expired): the popup opens on Priority with one Needs attention
#     notice; "Fix in All usage" switches it to All usage (the test build's "headroom: test popup"
#     line), still with no e-mail in the window.
# Screenshots per step into <out-dir>. CI only (e2e-env.sh).
#   scripts/e2e-privacy-recovery-macos.sh <out-dir>
set -euo pipefail
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-privacy-recovery-macos.sh <out-dir>}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
bin=$tmp/bin
mkdir -p "$bin"
for t in window-id window-bounds click ocr ocr-find; do swiftc -O -o "$bin/$t" "scripts/$t.swift" 2>/dev/null; done
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
app=
fail() { echo "e2e: FAIL $*"; cp "$tmp/app.log" "$out/app.log" 2>/dev/null || true
  [ -n "$app" ] && screencapture -x -o -l "$("$bin/window-id" "$app")" "$out/fail.png" 2>/dev/null || true
  exit 1; }
ok() { echo "e2e: ok $*"; }

now=$(date +%s)
mkdir -p "$tmp/srv" "$tmp/codex" "$tmp/home" "$tmp/root"
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
printf '{"status":200,"used":40,"weekly":20}' > "$tmp/srv/control.json"
port=$((20000 + RANDOM % 20000))
python3 scripts/fake-codex-server.py "$port" "$tmp/srv" & pids+=($!)
sleep 1
db="$tmp/root/data/io.github.fasalzein.headroom/state.sqlite3"
q() { sqlite3 "$db" "$1"; }
# The stored-read count; 0 before the app wrote its log (review chunk B closure P2 :57).
reads() { local c; c=$(grep -c 'stored Snapshot taken at' "$tmp/app.log" 2>/dev/null) || true; echo "${c:-0}"; }

# start [settings page]: with a page, Settings opens at launch; without, the popup is kept open.
start() {
  local page=${1:-} n; n=$(reads)
  isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$port" \
    HEADROOM_APPEARANCE=light HEADROOM_TEST_KEEP_POPUP=1 ${page:+HEADROOM_TEST_SETTINGS=$page} \
    RUNE_CREDENTIALS=memory RUNE_LOGIN_ITEM=memory RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" \
    ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!; pids+=("$app")
  for _ in $(seq 1 60); do [ "$(reads)" -gt "$n" ] && break; sleep 0.5; done
  [ "$(reads)" -gt "$n" ] || fail "no stored Snapshot within 30 s of launch (reads $(reads), before $n)"
  if [ -n "$page" ]; then
    for _ in $(seq 1 50); do [ -n "$("$bin/window-id" "$app")" ] && break; sleep 0.2; done
    sleep 3
    osascript -e "tell application \"System Events\" to tell (first process whose unix id is $app) to set position of window 1 to {40, 100}" >/dev/null
    sleep 1
  else
    sleep 3
  fi
}
stop() { kill "$app"; wait "$app" 2>/dev/null || true; app=; }
shot() { screencapture -x -o -l "$("$bin/window-id" "$app")" "$out/$1.png"; "$bin/ocr" "$out/$1.png" > "$out/$1.txt"; echo "e2e: $out/$1.png"; }
P() { printf 'tell application "System Events" to tell (first process whose unix id is %s)' "$app"; }
open_popup() {
  for _ in $(seq 20); do
    osascript -e "$(P) to click menu bar item 1 of menu bar 1" >/dev/null 2>&1 && { sleep 2; return; }
    sleep 0.5
  done
  fail "cannot click the tray item of pid $app"
}
no_names() { # <shot>: the OCR text holds no part of the e-mail
  if grep -Eiq 'e2e|@' "$out/$1.txt"; then fail "$1 shows a name: $(tr '\n' ' ' < "$out/$1.txt")"; fi
}
popup_line() { grep 'headroom: test popup ' "$tmp/app.log" | tail -1; }

# 1. Privacy Mode off: the Accounts row names the e-mail.
start accounts
shot 01-accounts-privacy-off
grep -q 'e2e@example.com' "$out/01-accounts-privacy-off.txt" \
  || fail "OCR does not read the Account name with Privacy Mode off: $(tr '\n' ' ' < "$out/01-accounts-privacy-off.txt")"
stop
# Positive control for step 2's General check: with Privacy Mode off the Menu bar chip names it.
start general
shot 01b-general-privacy-off
grep -q 'e2e@example.com' "$out/01b-general-privacy-off.txt" \
  || fail "OCR does not read the Menu bar chip's name with Privacy Mode off: $(tr '\n' ' ' < "$out/01b-general-privacy-off.txt")"
stop
ok "Privacy Mode off: Settings shows e2e@example.com"
# 2. Privacy Mode on.
q "INSERT OR REPLACE INTO display_prefs (id, reset_display, amount_display, default_tab, privacy_mode, unify_claude, unify_codex) VALUES (1, 'countdown', 'left', 'priority', 1, 0, 0)"
start accounts
shot 02-accounts-privacy-on
grep -q 'Codex' "$out/02-accounts-privacy-on.txt" || fail "no Codex row in Settings > Accounts"
no_names 02-accounts-privacy-on
stop
start general
shot 03-general-privacy-on
grep -q 'Privacy Mode' "$out/03-general-privacy-on.txt" || fail "Settings > General not shown"
no_names 03-general-privacy-on
stop
ok "Privacy Mode on: Settings > Accounts and General show no name or e-mail"
# 3. Login expired: Priority's Needs attention and its Fix button.
printf '{"status":401}' > "$tmp/srv/control.json"
start
open_popup
for _ in $(seq 1 20); do [[ $(popup_line) == *"notices=1"* ]] && break; sleep 0.5; done
shot 04-priority-needs-attention
echo "e2e: $(popup_line)"
[[ $(popup_line) == *"tab=priority"*"notices=1"* ]] || fail "the popup is not on Priority with one notice: $(popup_line)"
no_names 04-priority-needs-attention
xy=($("$bin/ocr-find" "$out/04-priority-needs-attention.png" "Fix in All usage")) || fail "no Fix in All usage button"
read -r x y w h < <("$bin/window-bounds" "$app")
"$bin/click" "$((x + xy[0]))" "$((y + xy[1]))"
for _ in $(seq 1 20); do [[ $(popup_line) == *"tab=all_usage"* ]] && break; sleep 0.5; done
sleep 1
shot 05-all-usage-after-fix
echo "e2e: $(popup_line)"
[[ $(popup_line) == *"tab=all_usage"* ]] || fail "Fix in All usage did not switch the tab: $(popup_line)"
no_names 05-all-usage-after-fix
stop
ok "Fix in All usage opens All usage"
cp "$tmp/app.log" "$out/app.log"
echo "e2e: PASS privacy in Settings and the Priority recovery button"

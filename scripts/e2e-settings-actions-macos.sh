#!/usr/bin/env bash
# Settings window action flow (#22, #23) on macOS: drives the running window by clicks against fake
# Codex and OpenRouter servers and checks the state store, the notification ledger, the Usage Feed
# and the fake server's request log after each step. Empty HOME, temp RUNE_DIRS_ROOT,
# RUNE_CREDENTIALS=memory, RUNE_LOGIN_ITEM=memory: no real login, keychain item or login item.
# Steps: API-key sign-in (OpenRouter) · drag OpenRouter above Codex · thresholds 50/90 fire at 55% ·
# Renewal Date in 2 days → renewal reminder, kept after restart, Clear · 1 min interval → reads 60 s
# apart · Tightest limit live · Appearance Light then Dark live · Hide Codex (popup/feed/tray, kept
# after restart) and Show · Remove OpenRouter. Screenshots per step into <out-dir>.
# Needs Accessibility and Screen Recording for the terminal.
#   scripts/e2e-settings-actions-macos.sh <out-dir>
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-settings-actions-macos.sh <out-dir>}
mkdir -p "$out"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
for t in window-id window-bounds click drag; do swiftc -O -o "$TMPDIR/hr-$t" "scripts/$t.swift" 2>/dev/null; done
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
printf '{"status":200,"used":40,"weekly":20}' > "$tmp/srv/control.json"
cp crates/providers/tests/fixtures/openrouter/key-standard.json "$tmp/or/api/v1/key"
cp crates/providers/tests/fixtures/openrouter/credits.json "$tmp/or/api/v1/credits"
python3 scripts/fake-codex-server.py "$cport" "$tmp/srv" & pids+=($!)
python3 -m http.server "$oport" --bind 127.0.0.1 --directory "$tmp/or" >/dev/null 2>&1 & pids+=($!)
sleep 1
data="$tmp/root/data/io.github.fasalzein.headroom"; db="$data/state.sqlite3"; feed="$data/usage-feed.json"
q() { sqlite3 "$db" "$1"; }
fail() { echo "e2e: FAIL $*"; tail -20 "$tmp/app.log"; exit 1; }
ok() { echo "e2e: ok $*"; }
start() {
  isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$cport" \
    HEADROOM_OPENROUTER_BASE_URL="http://127.0.0.1:$oport" HEADROOM_TEST_SETTINGS=accounts \
    RUNE_CREDENTIALS=memory RUNE_LOGIN_ITEM=memory RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" \
    ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  HR_PID=$!; pids+=("$HR_PID")
  for _ in $(seq 1 50); do [ -n "$("$TMPDIR/hr-window-id" "$HR_PID")" ] && break; sleep 0.2; done
  sleep 3
  # Other Headroom runs' windows may sit where ours opens: move ours to a known free place.
  osascript -e "tell application \"System Events\" to tell (first process whose unix id is $HR_PID) to set position of window 1 to {40, 100}" >/dev/null
}
stop() { kill "$HR_PID"; wait "$HR_PID" 2>/dev/null || true; }
bounds() { "$TMPDIR/hr-window-bounds" "$HR_PID"; }
# click_at <x> <y>: window-relative points (the title bar is 32 pt). The first click on the title
# bar makes the window key so the next one is not eaten as a focus click.
click_at() {
  local x y w h; read -r x y w h < <(bounds)
  osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $HR_PID) to true" >/dev/null
  "$TMPDIR/hr-click" "$((x + 600))" "$((y + 12))"; sleep 0.3
  "$TMPDIR/hr-click" "$((x + $1))" "$((y + $2))"; sleep 1
}
# more <row y> <dy>: opens a row's More menu and clicks the item <dy> below the button. The window
# is measured before the menu opens (the open menu is a window of this pid too).
more() {
  local x y w h; read -r x y w h < <(bounds)
  click_at 663 "$1"; "$TMPDIR/hr-click" "$((x + 683))" "$((y + $1 + $2))"; sleep 3
}
type_text() { osascript -e "tell application \"System Events\" to keystroke \"$1\""; sleep 0.5; }
shot() { screencapture -x -o -l "$("$TMPDIR/hr-window-id" "$HR_PID")" "$out/$1.png"; echo "shot $out/$1.png"; }
ROW1=133; ROW2=182  # Account rows' centres; tabs at y 64 (Accounts 272, Alerts 360, General 448)

start
shot 01-accounts
# 1. API-key sign-in: Add account → OpenRouter → key → Add.
# (Sheet: Sign in grid rows at 304/344/384/424, OpenRouter row 2 col 3; its key field row at 461.)
click_at 640 184; click_at 580 344; click_at 275 461; type_text "sk-or-v1-e2e-not-a-real-key"; click_at 425 461; sleep 4
shot 02-api-key-added
[ "$(q "select source from accounts where id like 'openrouter:%'")" = signed_in ] || fail "OpenRouter Account not stored"
grep -q '"openrouter:' "$feed" && ok "API-key Account stored and in the Usage Feed"
click_at 660 154; sleep 1   # Done
# 2. Drag OpenRouter (row 2) above Codex.
read -r x y w h < <(bounds); "$TMPDIR/hr-drag" "$((x + 49))" "$((y + ROW2))" "$((x + 49))" "$((y + ROW1 - 10))"; sleep 2
shot 03-dragged
[ "$(q "select id from accounts order by position is null, position, id limit 1")" != codex:acct-e2e ] || fail "drag did not reorder"
ok "drag stored the order: $(q "select group_concat(id, ' ') from (select id from accounts order by position is null, position, id)")"
# 3. Thresholds 50/90: Alerts, Warn − ×6, Critical − ×1; then 55% fires the 50% threshold.
click_at 360 64; for _ in 1 2 3 4 5 6; do click_at 597 131; done; click_at 597 176; sleep 2
shot 04-alerts-50-90
[ "$(q "select thresholds from settings")" = "[50.0,90.0]" ] || fail "thresholds $(q "select thresholds from settings")"
printf '{"status":200,"used":55,"weekly":20}' > "$tmp/srv/control.json"
click_at 597 176; click_at 657 176; sleep 4   # Critical − then + : a save, which refreshes
q "select event_key from notification_ledger" | grep -q '^threshold|codex:acct-e2e|codex:primary|50|' || fail "no 50% alert"
ok "50% threshold alert at 55% used"
# 4. Renewal Date two days ahead on Codex (now row 2), then restart, then Clear.
click_at 272 64; click_at 574 $ROW2; sleep 1
shot 05-renewal-picker
# Pick the day two days ahead in the calendar when it is in this month, else type it.
day=$(date -v+2d +%d); due=$(date -v+2d +%Y-%m-%d)
if [ "$(date -v+2d +%m)" = "$(date +%m)" ]; then
  # Calendar cells: 30 pt columns from x 59 (Monday first), 26 pt rows from y 266 (window points).
  first_dow=$(( ($(date -j -f %Y-%m-%d "$(date +%Y-%m-01)" +%u) - 1) ))
  cell=$(( first_dow + 10#$day - 1 ))
  click_at $((59 + (cell % 7) * 30)) $((266 + (cell / 7) * 26))
else
  click_at 374 228; type_text "$due"
fi
shot 05b-renewal-picked
click_at 288 264; sleep 4   # Save
shot 06-renewal-set
[ "$(q "select date || ' ' || recurrence from renewal_dates")" = "$due monthly" ] || fail "renewal $(q "select * from renewal_dates")"
q "select event_key from notification_ledger" | grep -q "^renewal-soon|codex:acct-e2e|$due" || fail "no renewal reminder"
ok "Renewal Date $due monthly stored; renewal-soon reminder recorded"
stop; start
[ "$(q "select date from renewal_dates")" = "$due" ] || fail "renewal lost on restart"
shot 07-renewal-after-restart
ok "Renewal Date kept across a restart"
click_at 574 $ROW2; click_at 347 262; sleep 3   # Clear
[ "$(q "select count(*) from renewal_dates")" = 0 ] || fail "renewal not cleared"
q "delete from notification_ledger where event_key like 'renewal%'"
click_at 360 64; click_at 597 176; click_at 657 176; sleep 4   # a save → a new read
[ "$(q "select count(*) from notification_ledger where event_key like 'renewal%'")" = 0 ] || fail "reminder after Clear"
ok "cleared Renewal Date: no reminder on the next read"
# 5. General: 1 min, Tightest limit, then Appearance Light and Dark (applied live).
click_at 448 64; click_at 434 131; set_at=$(date +%s); click_at 520 221; sleep 3
[ "$(q "select refresh_interval_secs || ' ' || tray_mode from settings")" = "60 tightest_limit" ] || fail "general $(q "select refresh_interval_secs, tray_mode from settings")"
grep -q "tray mode TightestLimit, items \[Tightest\]" "$tmp/app.log" && ok "tray mode applied live"
click_at 612 311; sleep 2; shot 08-appearance-light
[ "$(q "select appearance from settings")" = light ] || fail "appearance"
click_at 662 311; sleep 2; shot 09-appearance-dark
[ "$(q "select appearance from settings")" = dark ] || fail "appearance dark"
ok "appearance saved and redrawn (screenshots 08, 09)"
sleep 70
last=$(tail -1 "$tmp/srv/requests.log" | cut -d' ' -f1)
[ $((last - set_at)) -ge 45 ] && [ $((last - set_at)) -le 75 ] || fail "no read about 60 s after the change (last $last, set $set_at)"
ok "1-minute interval: scheduled read $((last - set_at)) s after the change"
# 6. Hide Codex (row 2): leaves the Usage Feed and the tray text, kept after a restart; then Show.
click_at 272 64; more $ROW2 49
[ "$(q "select hidden from accounts where id = 'codex:acct-e2e'")" = 1 ] || fail "not hidden"
sleep 3; grep -q codex "$feed" && fail "hidden Account in the feed"
shot 10-hidden
stop; start; sleep 3
[ "$(q "select hidden from accounts where id = 'codex:acct-e2e'")" = 1 ] || fail "hidden lost on restart"
grep -q codex "$feed" && fail "hidden Account in the feed after restart"
ok "hidden Codex: out of the feed, kept after a restart"
more $ROW2 49
[ "$(q "select hidden from accounts where id = 'codex:acct-e2e'")" = 0 ] || { shot 10b-show-failed; fail "Show did not unhide"; }
for _ in $(seq 1 10); do grep -q codex "$feed" && break; sleep 1; done
grep -q codex "$feed" || fail "shown Account missing from the feed"
ok "Show brings Codex back"
# 7. Remove OpenRouter (row 1): More → Remove… → confirm.
more $ROW1 60; shot 11-remove-confirm
click_at 641 207; sleep 3
[ "$(q "select count(*) from accounts where id like 'openrouter:%'")" = 0 ] || fail "not removed"
grep -q '"openrouter:' "$feed" && fail "removed Account in the feed"
shot 12-removed
ok "Remove: Account gone from the store and the feed"
stop
cp "$tmp/app.log" "$out/app.log"
echo "e2e: all steps passed; screenshots in $out"

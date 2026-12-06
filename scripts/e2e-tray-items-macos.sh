#!/usr/bin/env bash
# Tray items and titles without a restart (#6 report): a first run with an empty store shows one
# Tightest item; after the first read stores the Codex Account, the default Pinned providers mode
# rebuilds the items to one Codex item at once. The fake server's session window (90 %) resets
# 25 s after the read and the weekly one is 30 %: with a 5-minute interval no second read comes,
# yet the title must go from 90% to 30% when the Window Reset passes.
# Usage: scripts/e2e-tray-items-macos.sh <out-dir>
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?out dir}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
port=$((20000 + RANDOM % 20000))
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
fail() { echo "e2e: FAIL $*"; tail -40 "$tmp/app.log"; exit 1; }

now=$(date +%s)
mkdir -p "$tmp/srv" "$tmp/codex"
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
printf '%s' '{"status":200,"used":90,"weekly":30,"primary_reset_in":25}' > "$tmp/srv/control.json"
python3 scripts/fake-codex-server.py "$port" "$tmp/srv" >"$tmp/srv.log" 2>&1 &
pids+=($!)
sleep 1

isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$port" \
  RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" ./target/debug/headroom >"$tmp/app.log" 2>&1 &
app=$!
pids+=("$app")
shot() { # <name>: the menu bar band where this run's items sit
  local pos x
  pos=$(osascript -e "tell application \"System Events\" to tell (first process whose unix id is $app) to get position of menu bar item 1 of menu bar 1" 2>/dev/null) || return 0
  x=${pos%%,*}
  screencapture -x -R "$((x > 300 ? x - 300 : 0)),0,600,30" "$out/$1.png" && echo "e2e: screenshot $out/$1.png"
}
for _ in $(seq 1 40); do grep -q 'tray Provider(Codex) title 90%' "$tmp/app.log" && break; sleep 0.5; done
grep -q 'tray item Tightest shown' "$tmp/app.log" || fail "no Tightest item at first launch"
grep -q 'tray items \[Provider(Codex)\]' "$tmp/app.log" || fail "items not rebuilt to the pinned Codex item"
grep -q 'tray Provider(Codex) title 90%' "$tmp/app.log" || fail "Codex item title is not 90%"
echo "e2e: ok first launch: Tightest item, rebuilt to Provider(Codex) after the first read, title 90%"
shot tray-pinned-90
reads=$(grep -c 'wham/usage' "$tmp/srv/requests.log" || true)
for _ in $(seq 1 60); do grep -q 'tray Provider(Codex) title 30%' "$tmp/app.log" && break; sleep 0.5; done
grep -q 'tray Provider(Codex) title 30%' "$tmp/app.log" || fail "title did not follow the Window Reset"
[ "$(grep -c 'wham/usage' "$tmp/srv/requests.log")" = "$reads" ] || fail "a read came in; the title change must not need one"
echo "e2e: ok the title went 90% -> 30% at the Window Reset with no new read ($reads read(s))"
shot tray-pinned-after-reset
grep 'tray' "$tmp/app.log" > "$out/tray.log"

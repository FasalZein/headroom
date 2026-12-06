#!/usr/bin/env bash
# Global shortcut (docs/design.md, General): with Finder frontmost, ⌘⇧U posted to the HID event
# stream opens the popup under the tray item; a second ⌘⇧U closes it. Fake Codex server, empty
# HOME, temp RUNE_DIRS_ROOT. It posts real key events system-wide: CI only (CI=true), never on a
# Mac someone is using.
#   scripts/e2e-hotkey-macos.sh <out-dir>
set -euo pipefail
[ "${CI:-}" = true ] || { echo "e2e-hotkey: posts system-wide keys; runs in CI only (CI=true)" >&2; exit 2; }
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-hotkey-macos.sh <out-dir>}
mkdir -p "$out"; out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
for t in window-list hotkey; do swiftc -O -o "$TMPDIR/hr-$t" "scripts/$t.swift"; done
tmp=$(mktemp -d); pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT
log="$tmp/app.log"
fail() { echo "e2e: FAIL $*"; tail -40 "$log"; cp "$log" "$out/app.log"; exit 1; }
port=$((20000 + RANDOM % 20000))
now=$(date +%s)
mkdir -p "$tmp/srv" "$tmp/codex"
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
printf '{"status":200,"used":55,"weekly":20}' > "$tmp/srv/control.json"
python3 scripts/fake-codex-server.py "$port" "$tmp/srv" >"$tmp/srv.log" 2>&1 & pids+=($!)
sleep 1
isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$port" \
  RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" ./target/debug/headroom >"$log" 2>&1 &
app=$!; pids+=("$app")
for _ in $(seq 1 40); do grep -qE 'global shortcut (super\+shift|shift\+super)\+u' "$log" && break; sleep 0.5; done
grep -qE 'global shortcut (super\+shift|shift\+super)\+u' "$log" || fail "⌘⇧U not registered"
for _ in $(seq 1 20); do grep -q 'tray title 55%' "$log" && break; sleep 0.5; done
osascript -e 'tell application "Finder" to activate' >/dev/null; sleep 1
front=$(osascript -e 'tell application "System Events" to get unix id of first process whose frontmost is true')
[ "$front" != "$app" ] || fail "Headroom is frontmost; the shortcut must work from another app"
"$TMPDIR/hr-hotkey" 32
for _ in $(seq 1 20); do grep -q 'global shortcut: open popup' "$log" && break; sleep 0.5; done
grep -q 'global shortcut: open popup' "$log" || fail "⌘⇧U did not open the popup"
sleep 2
"$TMPDIR/hr-window-list" "$app" | awk '$4 == 360' | grep -q . || fail "no 360-wide popup window"
screencapture -x "$out/hotkey-open.png" && echo "e2e: screenshot $out/hotkey-open.png"
echo "e2e: ok ⌘⇧U from Finder opened the popup"
"$TMPDIR/hr-hotkey" 32
for _ in $(seq 1 20); do grep -q 'global shortcut: close popup' "$log" && break; sleep 0.5; done
grep -q 'global shortcut: close popup' "$log" || fail "the second ⌘⇧U did not close the popup"
sleep 1
screencapture -x "$out/hotkey-closed.png" && echo "e2e: screenshot $out/hotkey-closed.png"
echo "e2e: ok the second ⌘⇧U closed it"
cp "$log" "$out/app.log"

#!/usr/bin/env bash
# End-to-end check of the Usage Feed on macOS (ticket #5), without a live Provider: starts the app
# with the test-only endpoint override, a fake Codex login and RUNE_DIRS_ROOT (so the real app data
# directory is untouched), polls the feed file in a tight loop while the tray icon is clicked
# several times (each popup open is a refresh), then screenshots the popup and prints the feed.
#
#   scripts/e2e-feed-macos.sh <out-dir>
#
# Writes <out-dir>/popup.png, <out-dir>/usage-feed.json and <out-dir>/reader.txt. Needs
# Accessibility and Screen Recording permission for the terminal. The fake token is not real.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-feed-macos.sh <out-dir>}
mkdir -p "$out"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT

now=$(date +%s)
mkdir -p "$tmp/srv/backend-api/wham" "$tmp/codex" "$tmp/root"
cat > "$tmp/srv/backend-api/wham/usage" <<EOF
{"plan_type":"plus","rate_limit":{"allowed":true,"limit_reached":false,
 "primary_window":{"used_percent":42,"limit_window_seconds":18000,"reset_at":$((now + 3 * 3600 + 12 * 60))},
 "secondary_window":{"used_percent":7,"limit_window_seconds":604800,"reset_at":$((now + 4 * 86400))}}}
EOF
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
python3 -m http.server 8765 --bind 127.0.0.1 --directory "$tmp/srv" >"$tmp/srv.log" 2>&1 &
pids+=($!)

feed="$tmp/root/data/io.github.fasalzein.headroom/usage-feed.json"
# The reader: parses the feed as fast as it can until told to stop; any invalid read is a failure.
cat > "$tmp/reader.py" <<'EOF'
import json, os, sys, time
path, stop, version = sys.argv[1], sys.argv[2], int(sys.argv[3])
reads = bad = 0
mtimes = set()
while not os.path.exists(stop):
    try:
        with open(path) as f:
            text = f.read()
    except FileNotFoundError:
        continue
    try:
        doc = json.loads(text)
        assert doc["schema_version"] == version, doc["schema_version"]
        reads += 1
        mtimes.add(doc["generated_at"])
    except Exception as e:
        bad += 1
        print("invalid read:", repr(e), len(text))
print(f"reader: {reads} valid reads, {bad} invalid, {len(mtimes)} distinct generated_at values")
sys.exit(1 if bad or reads == 0 else 0)
EOF
# The schema version the app writes (headroom-feed SCHEMA_VERSION; docs/usage-feed.md).
schema=$(sed -n 's/^pub const SCHEMA_VERSION: u32 = \([0-9]*\);/\1/p' crates/feed/src/lib.rs)
[ -n "$schema" ] || { echo "e2e: FAIL no SCHEMA_VERSION in crates/feed/src/lib.rs"; exit 1; }
python3 "$tmp/reader.py" "$feed" "$tmp/stop" "$schema" >"$out/reader.txt" 2>&1 &
reader=$!

isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL=http://127.0.0.1:8765 RUNE_PERF_WARN=0 \
  RUNE_DIRS_ROOT="$tmp/root" ./target/debug/headroom >"$tmp/app.log" 2>&1 &
app=$!
pids+=("$app")
sleep 4
click() { osascript -e 'tell application "System Events" to tell process "headroom" to click menu bar item 1 of menu bar 1' >/dev/null; }
pos=$(osascript -e 'tell application "System Events" to tell process "headroom" to get position of menu bar item 1 of menu bar 1')
x=${pos%%,*}
click
sleep 1.5
screencapture -x -R "$((x + 20 - 190)),0,380,200" "$out/popup.png"
# More refreshes while the reader polls: close the popup (Escape), open it again.
for _ in 1 2 3 4; do osascript -e 'tell application "System Events" to key code 53' >/dev/null; sleep 1; click; sleep 1.2; done
touch "$tmp/stop"
wait "$reader" && reader_ok=1 || reader_ok=0
cat "$out/reader.txt"
cat "$tmp/app.log"
kill "$app"; wait "$app" 2>/dev/null || true
cp "$feed" "$out/usage-feed.json"
echo "e2e: feed mode $(stat -f %Lp "$feed") at <RUNE_DIRS_ROOT>/data/io.github.fasalzein.headroom/usage-feed.json"
cat "$out/usage-feed.json"
[ "$reader_ok" = 1 ] && [ "$(stat -f %Lp "$feed")" = 600 ] && echo "e2e: feed OK"

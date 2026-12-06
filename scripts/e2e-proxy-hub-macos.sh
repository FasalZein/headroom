#!/usr/bin/env bash
# End-to-end check of the Proxy Hub Account Source on macOS (ticket #17), against a fake
# CLIProxyAPI (scripts/fake-cliproxy-server.py on port 8327, never the owner's hub on 8317): a
# test-endpoints build connects the hub at launch (HEADROOM_TEST_PROXY_HUB_URL/_KEY, in-memory
# keychain), the popup shows the hub's Claude, Codex and Grok Accounts and the disabled one; then
# the hub's key changes and a popup open shows the hub's login broken.
#
#   scripts/e2e-proxy-hub-macos.sh <out-dir>
#
# States: proxy-hub-connected.png, proxy-hub-key-refused.png; copies the Usage Feed after each
# state and the fake hub's request log. Needs Accessibility and Screen Recording permission.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-proxy-hub-macos.sh <out-dir>}
mkdir -p "$out"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT

mkdir -p "$tmp/hub" "$tmp/empty"
echo e2e-management-key >"$tmp/hub/key"
python3 scripts/fake-cliproxy-server.py 8327 "$tmp/hub" &
pids+=($!)
sleep 1

# An empty HOME and config dirs keep the owner's own logins out, so no Detected Account is read
# (Cursor's endpoint points nowhere in case its Keychain item exists). The Claude, Codex and Grok
# endpoints stay the real URLs: the hub relays them, and the fake hub answers by that URL.
isolated "$tmp/empty" CODEX_HOME="$tmp/empty" GROK_HOME="$tmp/empty" CLAUDE_CONFIG_DIR="$tmp/empty" \
  HEADROOM_CURSOR_BASE_URL=http://127.0.0.1:9 \
  HEADROOM_TEST_PROXY_HUB_URL=http://127.0.0.1:8327 HEADROOM_TEST_PROXY_HUB_KEY=e2e-management-key \
  RUNE_CREDENTIALS=memory RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" ./target/debug/headroom >"$tmp/app.log" 2>&1 &
app=$!
pids+=("$app")
# Wait for the launch read to publish the hub's Accounts (the popup shows that Snapshot).
for _ in $(seq 60); do
  f=$(find "$tmp/root" -name usage-feed.json 2>/dev/null | head -1 || true)
  [ -n "$f" ] && grep -q '"proxy_hub"' "$f" && break
  sleep 0.5
done
sleep 2
proc="(first process whose unix id is $app)"
shoot() { # <png>
  local pos x
  pos=$(osascript -e "tell application \"System Events\" to tell $proc to get position of menu bar item 1 of menu bar 1")
  osascript -e "tell application \"System Events\" to tell $proc to click menu bar item 1 of menu bar 1" >/dev/null
  sleep 4
  x=${pos%%,*}
  screencapture -x -R "$((x + 20 - 190)),0,380,900" "$1"
  osascript -e "tell application \"System Events\" to key code 53" >/dev/null || true
  sleep 1
}
feed() { find "$tmp/root" -name usage-feed.json | head -1; }
shoot "$out/proxy-hub-connected.png"
cp "$(feed)" "$out/usage-feed-connected.json"
python3 - "$out/usage-feed-connected.json" <<'PY'
import json, sys
feed = json.load(open(sys.argv[1]))
hub = {a["id"]: a for a in feed["accounts"] if a["source"] == "proxy_hub"}
print("e2e: hub accounts", {k: (v["status"], len(v["windows"])) for k, v in hub.items()})
for want in ["claude:claude-hub@example.com", "codex:acct-e2e", "grok:xai-hub@example.com"]:
    assert hub[want]["status"] == "ok" and hub[want]["windows"], want
assert hub["codex:codex-off@example.com"]["status"] == "disabled"
PY
echo wrong-now >"$tmp/hub/key"
shoot "$out/proxy-hub-key-refused.png"
sleep 2
cp "$(feed)" "$out/usage-feed-key-refused.json"
python3 - "$out/usage-feed-key-refused.json" <<'PY'
import json, sys
feed = json.load(open(sys.argv[1]))
hub = {a["id"]: a["status"] for a in feed["accounts"] if a["source"] == "proxy_hub"}
print("e2e: after the key changed", hub)
assert hub and all(s == "login_broken" for s in hub.values()), hub
PY
cp "$tmp/hub/requests.log" "$out/hub-requests.log"
python3 - "$out/hub-requests.log" <<'PY'
import json, sys
calls = [json.loads(l) for l in open(sys.argv[1])]
relayed = [c for c in calls if c["path"].endswith("/api-call")]
assert relayed and all("$TOKEN$" in c["body"] for c in relayed)
assert not any("e2e-management-key" in c["body"] for c in calls)
print(f"e2e: {len(relayed)} api-calls, all with $TOKEN$, the key in no body")
PY
grep -i "proxy hub" "$tmp/app.log" | head -5
if grep -q "e2e-management-key" "$tmp/app.log" "$out"/usage-feed-*.json; then echo "e2e: FAIL the key was logged"; exit 1; fi
echo "e2e: screenshots in $out"

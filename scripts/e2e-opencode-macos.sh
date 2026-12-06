#!/usr/bin/env bash
# End-to-end check of the OpenCode Detected Account on macOS (ticket #15). Builds the app with the
# test-only endpoint override and runs it twice with an empty HOME that holds only an OpenCode
# auth.json:
#   opencode-fake.png  the fixture key, usage served by a local fake server (Session, Weekly, Monthly)
#   opencode-live.png  the owner's own ~/.local/share/opencode/auth.json (linked, read only) against
#                      opencode.ai itself; skipped when that file does not exist
# Copies each run's Usage Feed to <out-dir>/usage-feed-<state>.json and fails when a key appears in
# it. Needs Accessibility and Screen Recording permission for the terminal.
#
#   scripts/e2e-opencode-macos.sh <out-dir>
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-opencode-macos.sh <out-dir>}
mkdir -p "$out"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT

# Fake usage with resets in the future: Session 12 % (2 h left), Weekly 48 %, Monthly 100 %.
mkdir -p "$tmp/srv/zen/go/v1"
python3 - "$tmp/srv/zen/go/v1/usage" <<'PY'
import json, sys, time, datetime
def at(s): return datetime.datetime.fromtimestamp(time.time() + s, datetime.timezone.utc).isoformat().replace("+00:00", "Z")
json.dump({"usage": {"rolling": {"status": "ok", "percent": 12, "resetsAt": at(2 * 3600)},
                     "weekly": {"status": "ok", "percent": 48, "resetsAt": at(3 * 86400)},
                     "monthly": {"status": "rate-limited", "percent": 100, "resetsAt": at(20 * 86400)}}}, open(sys.argv[1], "w"))
PY
python3 -m http.server 8767 --bind 127.0.0.1 --directory "$tmp/srv" >"$tmp/srv.log" 2>&1 &
pids+=($!)
sleep 1

shoot() { # <state> <auth.json to link> [VAR=value...]
  local state=$1 auth=$2
  shift 2
  local home="$tmp/home-$state"
  mkdir -p "$home/.local/share/opencode"
  ln -s "$auth" "$home/.local/share/opencode/auth.json"
  isolated "$home" "$@" CODEX_HOME="$home" RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root-$state" \
    ./target/debug/headroom >"$tmp/app-$state.log" 2>&1 &
  local app=$!
  pids+=("$app")
  sleep 7
  # Address this run's process by pid: another headroom (a parallel e2e run) may be up too.
  local pos proc="(first process whose unix id is $app)"
  pos=$(osascript -e "tell application \"System Events\" to tell $proc to get position of menu bar item 1 of menu bar 1")
  osascript -e "tell application \"System Events\" to tell $proc to click menu bar item 1 of menu bar 1" >/dev/null
  sleep 4
  local x=${pos%%,*}
  # Two tray items share the process; the popup opens under the one clicked, so take a wide band.
  screencapture -x -R "$((x > 500 ? x - 500 : 0)),0,1000,520" "$out/opencode-$state.png"
  cat "$tmp/app-$state.log"
  kill "$app"
  wait "$app" 2>/dev/null || true
  local feed
  feed=$(find "$tmp/root-$state" -name usage-feed.json | head -1)
  cp "$feed" "$out/usage-feed-$state.json"
  grep -q '"opencode:' "$out/usage-feed-$state.json" && echo "e2e: $state feed lists the OpenCode Detected Account"
  local key
  key=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["opencode-go"]["key"])' "$auth")
  if grep -qF "$key" "$out/usage-feed-$state.json" "$tmp/app-$state.log"; then echo "e2e: FAIL the key is in the feed or log"; exit 1; fi
}
shoot fake "$PWD/crates/providers/tests/fixtures/opencode/auth.json" HEADROOM_OPENCODE_BASE_URL=http://127.0.0.1:8767
grep -q 'GET /zen/go/v1/usage' "$tmp/srv.log" && echo "e2e: fake server answered /zen/go/v1/usage"
# The live state reads the owner's real OpenCode login: only on request (HEADROOM_E2E_LIVE=1).
real="$HOME/.local/share/opencode/auth.json"
if [ "${HEADROOM_E2E_LIVE:-}" != 1 ]; then
  echo "e2e: live state skipped (HEADROOM_E2E_LIVE=1 reads $real)"
elif [ -f "$real" ]; then shoot live "$real"; else echo "e2e: no $real, live state skipped"; fi
echo "e2e: screenshots in $out"

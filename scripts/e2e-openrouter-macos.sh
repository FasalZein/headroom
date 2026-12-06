#!/usr/bin/env bash
# End-to-end check of the OpenRouter Detected Account on macOS (ticket #10), without a live
# Provider: builds the app with the test-only endpoint override, serves /api/v1/key and
# /api/v1/credits from a local fake server, starts the app with OPENROUTER_API_KEY set (and no
# Codex login), clicks the tray icon through System Events and screenshots the popup.
#
#   scripts/e2e-openrouter-macos.sh <out-dir>
#
# States captured: openrouter-detected.png (OPENROUTER_API_KEY set: the OpenRouter Account with
# its Usage Windows and credit balance), openrouter-unset.png (variable unset: no Account).
# Copies the Usage Feed of the first run to <out-dir>/usage-feed.json. Needs Accessibility and
# Screen Recording permission for the terminal. The key is not a real key.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-openrouter-macos.sh <out-dir>}
mkdir -p "$out"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT

mkdir -p "$tmp/srv/api/v1" "$tmp/empty"
cp crates/providers/tests/fixtures/openrouter/key-standard.json "$tmp/srv/api/v1/key"
cp crates/providers/tests/fixtures/openrouter/credits.json "$tmp/srv/api/v1/credits"
python3 -m http.server 8766 --bind 127.0.0.1 --directory "$tmp/srv" >"$tmp/srv.log" 2>&1 &
pids+=($!)
sleep 1

shoot() { # <png> [VAR=value...]
  local png=$1
  shift
  # An empty HOME keeps the owner's own logins (Copilot via gh, Cursor) out of the popup.
  isolated "$tmp/empty" "$@" CODEX_HOME="$tmp/empty" \
    HEADROOM_OPENROUTER_BASE_URL=http://127.0.0.1:8766 \
    RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root-$(basename "$png" .png)" ./target/debug/headroom >"$tmp/app.log" 2>&1 &
  local app=$!
  pids+=("$app")
  sleep 6
  # Address this run's process by pid: another headroom (a parallel e2e run) may be up too.
  local pos proc="(first process whose unix id is $app)"
  pos=$(osascript -e "tell application \"System Events\" to tell $proc to get position of menu bar item 1 of menu bar 1")
  osascript -e "tell application \"System Events\" to tell $proc to click menu bar item 1 of menu bar 1" >/dev/null
  sleep 4
  local x=${pos%%,*}
  screencapture -x -R "$((x + 20 - 190)),0,380,280" "$png"
  cat "$tmp/app.log"
  kill "$app"
  wait "$app" 2>/dev/null || true
}
shoot "$out/openrouter-detected.png" OPENROUTER_API_KEY=sk-or-v1-e2e-not-a-real-key
grep -q 'GET /api/v1/key' "$tmp/srv.log" && echo "e2e: fake server answered /api/v1/key"
grep -q 'GET /api/v1/credits' "$tmp/srv.log" && echo "e2e: fake server answered /api/v1/credits"
feed=$(find "$tmp/root-openrouter-detected" -name usage-feed.json | head -1)
cp "$feed" "$out/usage-feed.json"
grep -q '"openrouter:OPENROUTER_API_KEY"' "$out/usage-feed.json" && echo "e2e: feed lists the OpenRouter Detected Account"
if grep -q 'sk-or-v1-e2e' "$out/usage-feed.json"; then echo "e2e: FAIL the key is in the feed"; exit 1; fi
shoot "$out/openrouter-unset.png"
echo "e2e: screenshots in $out"

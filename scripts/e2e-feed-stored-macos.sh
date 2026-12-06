#!/usr/bin/env bash
# End-to-end check of the Usage Feed's stored fields on macOS (ticket #28), without a live Provider:
# 1. launches the app (test-only endpoint override, fake Codex login, RUNE_DIRS_ROOT so the real
#    app data directory is untouched) against a fake Codex server that reports 2 Reset Credits, and
#    waits for a feed with status ok;
# 2. quits, stores a Renewal Date for the Account in the state store, stops the fake server;
# 3. launches again: the read fails (network), and the feed must keep the first launch's
#    last_read_at, show the Renewal Date, and say stale.
# No clicks: the app reads once at launch. HOME is an empty directory and every other Provider's
# endpoint override points at a closed local port, so no real login on this machine is read from a
# live server.
#
#   scripts/e2e-feed-stored-macos.sh <out-dir>
#
# Writes <out-dir>/feed-ok.json and <out-dir>/feed-failed.json. The fake token is not real.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-feed-stored-macos.sh <out-dir>}
mkdir -p "$out"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT

port=8767
now=$(date +%s)
mkdir -p "$tmp/srv/backend-api/wham" "$tmp/codex" "$tmp/root" "$tmp/home" "$tmp/claude"
cat > "$tmp/srv/backend-api/wham/usage" <<EOF
{"plan_type":"plus","rate_limit":{"allowed":true,"limit_reached":false,
 "primary_window":{"used_percent":42,"limit_window_seconds":18000,"reset_at":$((now + 3 * 3600))}},
 "rate_limit_reset_credits":{"available_count":2}}
EOF
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
python3 -m http.server $port --bind 127.0.0.1 --directory "$tmp/srv" >"$tmp/srv.log" 2>&1 &
server=$!
pids+=("$server")

data="$tmp/root/data/io.github.fasalzein.headroom"
feed="$data/usage-feed.json"
# Field $1 of the fake Codex Account in feed file $2 (default: the live feed).
field() {
  python3 -c 'import json,sys; a=[a for a in json.load(open(sys.argv[1]))["accounts"] if a["id"]=="codex:acct-e2e"][0]; print(a.get(sys.argv[2]))' "${2:-$feed}" "$1"
}
dead=http://127.0.0.1:9
launch() {
  isolated "$tmp/home" CLAUDE_CONFIG_DIR="$tmp/claude" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL=http://127.0.0.1:$port \
    HEADROOM_CLAUDE_BASE_URL=$dead HEADROOM_CURSOR_BASE_URL=$dead HEADROOM_OPENROUTER_BASE_URL=$dead \
    HEADROOM_GROK_BILLING_URL=$dead HEADROOM_OPENCODE_BASE_URL=$dead HEADROOM_DEVIN_BASE_URL=$dead RUNE_PERF_WARN=0 \
    RUNE_DIRS_ROOT="$tmp/root" ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!
  pids+=("$app")
}
# Waits up to 30 s for a feed whose fake Codex Account has status $1.
wait_status() {
  for _ in $(seq 60); do
    if [ -f "$feed" ] && [ "$(field status 2>/dev/null)" = "$1" ]; then return 0; fi
    sleep 0.5
  done
  echo "e2e: FAIL no feed with status $1"; cat "$tmp/app.log"; exit 1
}

launch
wait_status ok
cp "$feed" "$out/feed-ok.json"
first_read=$(field last_read_at)
kill "$app"; wait "$app" 2>/dev/null || true

renewal=$(python3 -c 'import datetime; print(datetime.date.today() + datetime.timedelta(days=10))')
sqlite3 "$data/state.sqlite3" "INSERT INTO renewal_dates (account_id, date, recurrence) VALUES ('codex:acct-e2e', '$renewal', 'once')"
kill "$server"; wait "$server" 2>/dev/null || true
rm "$feed"
sleep 1

launch
wait_status stale
cp "$feed" "$out/feed-failed.json"
kill "$app"; wait "$app" 2>/dev/null || true
cat "$out/feed-ok.json" "$out/feed-failed.json"

ok=1
[ "$(field reset_credits "$out/feed-ok.json")" = 2 ] \
  && echo "e2e: Reset Credits 2 in the feed" || { echo "e2e: FAIL reset_credits"; ok=0; }
[ "$(field last_read_at)" = "$first_read" ] && [ "$first_read" != None ] \
  && echo "e2e: failed read kept last_read_at $first_read" || { echo "e2e: FAIL last_read_at $(field last_read_at) != $first_read"; ok=0; }
[ "$(field renewal_date)" = "$renewal" ] \
  && echo "e2e: renewal_date $renewal" || { echo "e2e: FAIL renewal_date $(field renewal_date) != $renewal"; ok=0; }
[ "$ok" = 1 ] && echo "e2e: feed stored fields OK"

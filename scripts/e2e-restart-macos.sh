#!/usr/bin/env bash
# End-to-end check of the local state store on macOS (ticket #4), without a live Provider:
# a first run reads usage from a local fake server and stores it; the second run starts against
# a fake server that answers only after a delay, and the popup must show the stored Snapshot
# (marked with its last read time) at once, then the new reading. The stored rows are dumped.
#
#   scripts/e2e-restart-macos.sh <out-dir>
#
# States captured: first-read.png (run 1 after its read), restart-before-read.png (run 2, previous
# Snapshot while the delayed read runs), restart-after-read.png (run 2, new reading). Needs
# Accessibility and Screen Recording permission. The token in the fake login is not a real token.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-restart-macos.sh <out-dir>}
mkdir -p "$out"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT

now=$(date +%s)
mkdir -p "$tmp/codex" "$tmp/root"
usage() { # <primary percent>
  cat > "$tmp/usage.json" <<EOF
{"plan_type":"plus","rate_limit":{"allowed":true,"limit_reached":false,
 "primary_window":{"used_percent":$1,"limit_window_seconds":18000,"reset_at":$((now + 3 * 3600 + 12 * 60))},
 "secondary_window":{"used_percent":7,"limit_window_seconds":604800,"reset_at":$((now + 4 * 86400))}}}
EOF
}
b64() { printf '%s' "$1" | base64 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat > "$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
# Fake wham/usage server: sleeps the seconds in $tmp/delay before answering.
cat > "$tmp/server.py" <<'EOF'
import http.server, sys, time, os
d = sys.argv[1]
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        time.sleep(float(open(os.path.join(d, "delay")).read()))
        body = open(os.path.join(d, "usage.json"), "rb").read()
        self.send_response(200); self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
        sys.stderr.write(f"{time.strftime('%H:%M:%S')} GET {self.path}\n"); sys.stderr.flush()
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(("127.0.0.1", 8766), H).serve_forever()
EOF
echo 0 > "$tmp/delay"
usage 42
python3 "$tmp/server.py" "$tmp" 2>"$tmp/srv.log" &
pids+=($!)
db="$tmp/root/data/io.github.fasalzein.headroom/state.sqlite3"

start_app() {
  isolated "$tmp/home" CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL=http://127.0.0.1:8766 RUNE_DIRS_ROOT="$tmp/root" RUNE_PERF_WARN=0 \
    ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!
  pids+=("$app")
  sleep 4
}
click() {
  pos=$(osascript -e 'tell application "System Events" to tell process "headroom" to get position of menu bar item 1 of menu bar 1')
  osascript -e 'tell application "System Events" to tell process "headroom" to click menu bar item 1 of menu bar 1' >/dev/null
  echo "$(date +%H:%M:%S) clicked tray icon"
}
shot() { local x=${pos%%,*}; screencapture -x -R "$((x + 20 - 190)),0,380,260" "$1"; echo "$(date +%H:%M:%S) screenshot $1"; }
stop_app() { kill "$app"; wait "$app" 2>/dev/null || true; }
rows() {
  echo "-- rows ($1)"
  sqlite3 "$db" "PRAGMA user_version; SELECT 'account', id, provider, source, label, hidden FROM accounts;
    SELECT 'history', account_id, window_id, at, percent_used FROM usage_history ORDER BY at, window_id;
    SELECT 'last_snapshot', taken_at FROM last_snapshot;"
}

echo "== run 1: fast server, primary 42%"
start_app
click
sleep 2
shot "$out/first-read.png"
stop_app
rows "after run 1"

echo "== run 2: server delayed 10s, primary 55%"
echo 10 > "$tmp/delay"
usage 55
sleep 1
start_app
click
sleep 1.5
shot "$out/restart-before-read.png"
sleep 11
shot "$out/restart-after-read.png"
stop_app
rows "after run 2"
echo "-- app log"; cat "$tmp/app.log"
echo "-- server log"; cat "$tmp/srv.log"
echo "-- token scan"
tok=$(sed -n 's/.*"access_token":"\([^"]*\)".*/\1/p' "$tmp/codex/auth.json")
if grep -rqF "$tok" "$(dirname "$db")"; then echo "FAIL: token found in state store"; exit 1; else echo "no token in state store files"; fi
echo "e2e: screenshots in $out"

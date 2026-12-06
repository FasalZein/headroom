#!/usr/bin/env bash
# End-to-end check of the Devin Detected Account on macOS (ticket #16), without a live Provider:
# builds the app with the test-only endpoint override, answers GetUserStatus from a local fake
# server with the recorded fixture, starts the app with an empty HOME holding only a Devin CLI
# credentials.toml, clicks the tray icon through System Events and screenshots the popup.
#
#   scripts/e2e-devin-macos.sh <out-dir> [port]
#
# States captured: devin-detected.png (credentials.toml present: the Devin Account with Daily and
# Weekly windows, resets moved to the future), devin-absent.png (no file: no Devin Account). Copies the Usage Feed of the first
# run to <out-dir>/usage-feed.json and the fake server's request log. Needs Accessibility and Screen
# Recording permission for the terminal. The key is not a real key.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-devin-macos.sh <out-dir> [port]}
port=${2:-8772}
mkdir -p "$out"
cd "$(dirname "$0")/.."
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; rm -rf "$tmp"; }
trap cleanup EXIT

fixture=crates/providers/tests/fixtures/devin/full.json
python3 - "$port" "$fixture" "$tmp/requests.log" >"$tmp/srv.log" 2>&1 <<'PY' &
import http.server, json, sys, time
port, fixture, log = int(sys.argv[1]), sys.argv[2], sys.argv[3]
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        key_ok = body["metadata"]["apiKey"] == "devin-session-token$e2e-not-a-real-key"
        with open(log, "a") as f:
            f.write(f"POST {self.path} key_ok={key_ok}\n")
        # The recorded resets are past; move them to tomorrow and next week so the popup shows percents.
        now = int(time.time())
        data = (open(fixture).read().replace("1774080000", str(now + 86400)).replace("1774166400", str(now + 6 * 86400)).encode()
                if key_ok else b"{}")
        self.send_response(200 if key_ok else 401)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
http.server.HTTPServer(("127.0.0.1", port), H).serve_forever()
PY
pids+=($!)
sleep 1

shoot() { # <png> <home>
  local png=$1 home=$2
  # An empty HOME keeps the owner's own logins out of the popup.
  isolated "$home" CODEX_HOME="$home" \
    HEADROOM_DEVIN_BASE_URL=http://127.0.0.1:$port \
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
mkdir -p "$tmp/with/.local/share/devin" "$tmp/empty"
printf 'windsurf_api_key = "devin-session-token$e2e-not-a-real-key"\n' >"$tmp/with/.local/share/devin/credentials.toml"
shoot "$out/devin-detected.png" "$tmp/with"
cp "$tmp/requests.log" "$out/requests.log"
grep -q 'GetUserStatus key_ok=True' "$out/requests.log" && echo "e2e: fake server answered GetUserStatus with the CLI key"
feed=$(find "$tmp/root-devin-detected" -name usage-feed.json | head -1)
cp "$feed" "$out/usage-feed.json"
grep -q '"devin:Devin CLI login"' "$out/usage-feed.json" && echo "e2e: feed lists the Devin Detected Account"
if grep -q 'e2e-not-a-real-key' "$out/usage-feed.json"; then echo "e2e: FAIL the key is in the feed"; exit 1; fi
shoot "$out/devin-absent.png" "$tmp/empty"
echo "e2e: screenshots in $out"

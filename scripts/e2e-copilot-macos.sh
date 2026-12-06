#!/usr/bin/env bash
# Live end-to-end check of the GitHub Copilot Provider on macOS (ticket #8). Uses this Mac's real
# Copilot logins (apps.json, gh) and the real GitHub API; Codex is pointed at an empty home so no
# Codex e-mail lands in a screenshot. App data goes to a temporary RUNE_DIRS_ROOT.
#
#   scripts/e2e-copilot-macos.sh <out-dir> [sign-in-wait-seconds]
#
# detected.png: the popup listing the Copilot Detected Accounts with their Usage Windows.
# With sign-in-wait-seconds > 0 a person then picks tray menu → "Add account: GitHub Copilot"
# (right click the Headroom ring), sees the code beside the icon and in the popup, approves it in
# the browser that opens; the script waits for the result and captures signed-in.png. An approved
# sign-in writes the token to the real keychain under io.github.fasalzein.headroom/copilot:<host>/<login>.
# Needs Accessibility and Screen Recording permission for the terminal.
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
# Live only: it reads this Mac's real Copilot logins and the real GitHub API, which a CI runner does
# not have. Exit 77 is "skipped" in .github/workflows/e2e.yml.
if [ "${CI:-}" = true ]; then
  echo "e2e-copilot: SKIP in CI: needs real Copilot logins (apps.json / gh) and the live GitHub API; run by the owner only"
  exit 77
fi
out=${1:?usage: scripts/e2e-copilot-macos.sh <out-dir> [sign-in-wait-seconds]}
wait_sign_in=${2:-0}
mkdir -p "$out"
cd "$(dirname "$0")/.."
cargo build -q -p headroom
tmp=$(mktemp -d)
app=
cleanup() { [ -n "$app" ] && kill "$app" 2>/dev/null || true; rm -rf "$tmp"; }
trap cleanup EXIT
mkdir -p "$tmp/codex"

isolated "$tmp/home" CODEX_HOME="$tmp/codex" RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$tmp/root" ./target/debug/headroom >"$out/app.log" 2>&1 &
app=$!
sleep 6
# Address this run's process by pid: other Headroom builds may be running.
proc="first process whose unix id is $app"
item='menu bar item 1 of menu bar 1'
pos=$(osascript -e "tell application \"System Events\" to tell ($proc) to get position of $item")
x=${pos%%,*}
shot() { screencapture -x -R "$((x + 20 - 190)),0,380,260" "$1"; }
open_popup() { osascript -e "tell application \"System Events\" to tell ($proc) to click $item" >/dev/null; }

open_popup
sleep 4
shot "$out/detected.png"
grep 'GitHub Copilot account' "$out/app.log"

if [ "$wait_sign_in" -gt 0 ]; then
  echo "e2e: right click the Headroom ring at x=$x, choose Add account: GitHub Copilot, approve the code"
  for _ in $(seq "$wait_sign_in"); do
    grep -q 'GitHub Copilot: added\|No Account was added' "$out/app.log" && break
    sleep 1
  done
  grep 'GitHub Copilot: enter\|GitHub Copilot: added\|No Account was added' "$out/app.log" \
    || echo "e2e: no sign-in result within ${wait_sign_in}s"
  sleep 5
  open_popup
  sleep 4
  shot "$out/signed-in.png"
fi
echo "e2e: screenshots in $out"

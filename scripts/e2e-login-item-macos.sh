#!/usr/bin/env bash
# Launch at login, live (owner bug 2026-12-06: Settings showed "NotFound"). Wraps the test-endpoints
# binary in a minimal ad-hoc signed Headroom.app (bundle id io.github.fasalzein.headroom, what
# SMAppService.mainAppService needs) in a temp directory, opens Settings → General, screenshots the
# row, turns the switch on, checks that `sfltool dumpbtm` lists the bundle as enabled, turns it off and checks the record is disabled.
# This touches the real login items (RUNE_LOGIN_ITEM=native), keyed by the bundle id, and sfltool asks
# for an admin password without sudo: it runs in CI (passwordless sudo), not on a person's Mac.
# Usage: scripts/e2e-login-item-macos.sh <out-dir>
set -euo pipefail
source "$(dirname "$0")/e2e-env.sh"
out=${1:?out dir}
sudo -n true 2>/dev/null || { echo 'e2e-login-item: needs passwordless sudo (CI) for sfltool dumpbtm' >&2; exit 1; }
mkdir -p "$out"
cargo build -q -p headroom --features test-endpoints
for n in window-id window-bounds click; do swiftc -O -o "$TMPDIR/hr-$n" "scripts/$n.swift" 2>/dev/null; done
tmp=$(mktemp -d)
mkdir -p "$tmp/Headroom.app/Contents/MacOS"
cp target/debug/headroom "$tmp/Headroom.app/Contents/MacOS/Headroom"
cat >"$tmp/Headroom.app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Headroom</string>
<key>CFBundleIdentifier</key><string>io.github.fasalzein.headroom</string>
<key>CFBundleExecutable</key><string>Headroom</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSUIElement</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$tmp/Headroom.app"
mkdir -p "$tmp/home" "$tmp/root"
(isolated "$tmp/home" RUNE_DIRS_ROOT="$tmp/root" RUNE_LOGIN_ITEM=native HEADROOM_TEST_SETTINGS=general \
  RUNE_PERF_WARN=0 "$tmp/Headroom.app/Contents/MacOS/Headroom" >"$tmp/app.log" 2>&1 &)
HR_PID=
for _ in $(seq 1 50); do HR_PID=$(pgrep -f "$tmp/Headroom.app/Contents/MacOS/Headroom" || true); [ -n "$HR_PID" ] && break; sleep 0.2; done
# Without a pid settings-driver.sh stopped the script with a status that passed in CI (run 47635752082).
[ -n "$HR_PID" ] || { echo "e2e-login-item: FAIL the app did not start"; cat "$tmp/app.log"; exit 1; }
for _ in $(seq 1 50); do [ -n "$("$TMPDIR/hr-window-id" "$HR_PID")" ] && break; sleep 0.2; done
sleep 1.5
HR_OUT=$out
export HR_PID HR_OUT
trap 'kill $HR_PID 2>/dev/null || true; rm -rf "$tmp"' EXIT
source "$(dirname "$0")/settings-driver.sh"
btm() { sudo -n sfltool dumpbtm 2>/dev/null | grep -A9 'Name: Headroom' | grep Disposition || true; }
# BTM lags the register call by a few seconds: poll until the Disposition matches <regex>.
btm_until() { for _ in $(seq 1 15); do btm | grep -q "$1" && return 0; sleep 2; done; return 1; }
# The Launch at login switch in the 720-wide General page. The title-bar click first makes the window
# key: a click on a window that is not key only activates it.
switch() { click_at 360 15; sleep 1; click_at 670 176; sleep 1; }
# Presses the switch until BTM shows <enabled|disabled>; a press that only activated the window is
# pressed again (each try waits up to 30 s for BTM first, so a slow BTM is not pressed twice).
turn() { for _ in 1 2 3; do switch; btm_until "\\[$1" && return 0; done; return 1; }
btm | grep -q '\[enabled' && { echo 'Headroom is already a login item (any bundle with its id): turn it off first'; exit 1; }
shot login-1-initial
on_ok=1; turn enabled || on_ok=0
shot login-2-on
turn disabled || { echo 'login item still enabled after turning it off'; exit 1; } # also after a failed on
shot login-3-off
[ $on_ok -eq 1 ] || { echo 'login item not enabled after turning it on'; exit 1; }
echo 'login item: on then off, checked with sfltool dumpbtm'

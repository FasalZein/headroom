#!/usr/bin/env bash
# In-app update end to end on macOS (ADR 0005), against a fake GitHub release server and a throwaway minisign
# key made here (never the release key). Two packaged test builds (Headroom.app bundles of the test-endpoints
# binary built with the packaged marker, versions <crate>-e2e.1 and <crate>-e2e.2); the app runs through scripts/e2e-env.sh isolated.
# Proves, in order:
#   1. placeholder key: the update row shows without Install (log: blocker PlaceholderKey); popup and
#      Settings → General screenshots, light and dark;
#   2. test key: the row offers Install (screenshots, light and dark);
#   (versions <crate>-e2e.1 → <crate>-e2e.2 on the Beta channel: neither is a prefix of the other, and the
#   relaunch checks match the release-list request's User-Agent exactly, after a mark taken once the app under
#   test has made its own first request)
#   3. a tampered asset is refused with "does not match its SHA256SUMS line"; the .app is unchanged;
#   4. a new app that cannot launch (its executable is not executable) is rolled back: the old version is in
#      place again and relaunched; update.log says "rolling back";
#   5. Install swaps the .app and the new version relaunches: the bundle prints the new version and the
#      relaunched app's release-list request names it (User-Agent Headroom-updater/<version>).
#   scripts/e2e-update-macos.sh <out-dir>
set -euo pipefail
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-update-macos.sh <out-dir>}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
for t in window-id window-bounds click; do swiftc -O -o "$TMPDIR/hr-$t" "scripts/$t.swift" 2>/dev/null; done
command -v minisign >/dev/null || brew install -q minisign >/dev/null
tmp=$(mktemp -d)
apps="$tmp/apps"
ulog="$tmp/home/Library/Logs/Headroom/update.log"
pids=()
cleanup() {
  for p in ${pids[@]+"${pids[@]}"}; do kill "$p" 2>/dev/null || true; done
  pkill -f "$apps/" 2>/dev/null || true
  cp "$tmp"/app.log "$tmp"/requests.log "$out/" 2>/dev/null || true
  cp "$ulog" "$out/update.log" 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup EXIT
fail() { echo "e2e: FAIL $*"; tail -30 "$tmp/app.log.cur" 2>/dev/null || true; cat "$ulog" 2>/dev/null || true; exit 1; }
ok() { echo "e2e: ok $*"; }

crate=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
old="$crate-e2e.1" new="$crate-e2e.2"
build() { # <version> <out-binary>
  HEADROOM_PACKAGED=1 HEADROOM_RELEASE_VERSION=$1 cargo build -q -p headroom --features test-endpoints --locked
  cp target/debug/headroom "$2"
  [ "$("$2" --version)" = "headroom $1" ] || fail "built binary is not $1: $("$2" --version)"
}
bundle() { # <app-dir> <binary> <version>
  mkdir -p "$1/Contents/MacOS"
  cp "$2" "$1/Contents/MacOS/Headroom"
  cat >"$1/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Headroom</string>
<key>CFBundleIdentifier</key><string>io.github.fasalzein.headroom</string>
<key>CFBundleExecutable</key><string>Headroom</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$3</string>
<key>LSUIElement</key><true/>
</dict></plist>
PLIST
  codesign --force --sign - "$1"
}
mkdir -p "$tmp/bin" "$tmp/b-new" "$tmp/b-bad" "$tmp/home" "$tmp/root" "$tmp/srv/dl" "$apps"
build "$new" "$tmp/bin/new"
build "$old" "$tmp/bin/old"
# Leave target/debug as the unpackaged test build the other scripts of this runner expect.
cargo build -q -p headroom --features test-endpoints --locked
bundle "$tmp/b-new/Headroom.app" "$tmp/bin/new" "$new"
bundle "$tmp/b-bad/Headroom.app" "$tmp/bin/new" "$new"
chmod 644 "$tmp/b-bad/Headroom.app/Contents/MacOS/Headroom" # LaunchServices cannot start it
install_old() { /bin/rm -rf "$apps/Headroom.app"; bundle "$apps/Headroom.app" "$tmp/bin/old" "$old"; }
installed() { "$apps/Headroom.app/Contents/MacOS/Headroom" --version 2>/dev/null || echo "not runnable"; }

# The throwaway signing key (unencrypted) and the release server.
minisign -G -W -p "$tmp/test.pub" -s "$tmp/test.key" >/dev/null
pub=$(sed -n 2p "$tmp/test.pub")
asset="Headroom-$new-macos-universal.zip"
port=$((20000 + RANDOM % 20000))
base="http://127.0.0.1:$port"
release() { # <name> <bundle-dir> [tamper]: publishes v<new> with that app as the asset, signed by the test key
  local d="$tmp/srv/dl/$1"
  mkdir -p "$d"
  ditto -c -k --keepParent "$2/Headroom.app" "$d/$asset"
  (cd "$d" && shasum -a 256 "$asset" >SHA256SUMS)
  minisign -S -s "$tmp/test.key" -m "$d/SHA256SUMS" -x "$d/SHA256SUMS.minisig" >/dev/null
  if [ "${3:-}" = tamper ]; then printf 'tampered' >>"$d/$asset"; fi
  cat >"$tmp/srv/releases.json" <<JSON
[{"tag_name":"v$new","html_url":"$base/notes","draft":false,"prerelease":true,"assets":[
 {"name":"$asset","browser_download_url":"$base/dl/$1/$asset"},
 {"name":"SHA256SUMS","browser_download_url":"$base/dl/$1/SHA256SUMS"},
 {"name":"SHA256SUMS.minisig","browser_download_url":"$base/dl/$1/SHA256SUMS.minisig"}]}]
JSON
}
cat >"$tmp/server.py" <<'PY'
import http.server, sys, functools
class H(http.server.SimpleHTTPRequestHandler):
    def log_message(self, fmt, *args):
        with open(sys.argv[3], "a") as f:
            f.write(f"{self.path} {self.headers.get('User-Agent')}\n")
http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), functools.partial(H, directory=sys.argv[2])).serve_forever()
PY
python3 "$tmp/server.py" "$port" "$tmp/srv" "$tmp/requests.log" &
pids+=($!)

app=
start() { # <appearance> <settings page or -> [key]
  local extra=()
  if [ "$2" != - ]; then extra+=(HEADROOM_TEST_SETTINGS="$2"); fi
  extra+=(HEADROOM_TEST_UPDATE_PUBKEY="$3")
  : >"$tmp/app.log.cur"
  isolated "$tmp/home" RUNE_DIRS_ROOT="$tmp/root" RUNE_PERF_WARN=0 HEADROOM_APPEARANCE="$1" \
    HEADROOM_TEST_RELEASES_URL="$base/releases.json" ${extra[@]+"${extra[@]}"} \
    "$apps/Headroom.app/Contents/MacOS/Headroom" >"$tmp/app.log.cur" 2>&1 &
  app=$!
  pids+=("$app")
  for _ in $(seq 60); do grep -qE 'updates: (offer|failed|no update)' "$tmp/app.log.cur" && break; sleep 0.5; done
  cat "$tmp/app.log.cur" >>"$tmp/app.log"
  grep -q 'updates: offer' "$tmp/app.log.cur" || fail "no update offered ($1 $2)"
  sleep 2
  if [ "$2" != - ]; then
    osascript -e "tell application \"System Events\" to tell (first process whose unix id is $app) to set position of window 1 to {40, 60}" >/dev/null
    sleep 1
  fi
}
stop() { kill "$app" 2>/dev/null || true; wait "$app" 2>/dev/null || true; }
shot() { # <png>
  local id=
  for _ in $(seq 10); do id=$("$TMPDIR/hr-window-id" "$app"); [ -n "$id" ] && break; sleep 0.3; done
  [ -n "$id" ] || fail "no window for $1"
  screencapture -x -o -l "$id" "$out/$1"
  echo "e2e: shot $out/$1"
}
open_popup() { osascript -e "tell application \"System Events\" to tell (first process whose unix id is $app) to click menu bar item 1 of menu bar 1" >/dev/null; sleep 1.5; }
click_install() { # <png>: in the Settings window
  local xy bx by x y w _h
  shot "$1"
  xy=$(python3 scripts/find-button.py "$out/$1" lowest-primary) || fail "no Install button in $1"
  read -r bx by <<<"$xy"
  read -r x y w _h < <("$TMPDIR/hr-window-bounds" "$app")
  osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $app) to true" >/dev/null
  "$TMPDIR/hr-click" "$((x + w / 2))" "$((y + 12))"
  sleep 0.5
  "$TMPDIR/hr-click" "$((x + bx))" "$((y + by))"
  echo "e2e: clicked Install at $bx $by in $1"
}

# requests after the mark (a line count of requests.log): the exact release-list request of <version>.
requested_since() { # <mark> <version>
  tail -n +"$(($1 + 1))" "$tmp/requests.log" | grep -qx "/releases.json Headroom-updater/$2"
}
mark() { wc -l <"$tmp/requests.log" | tr -d ' '; }

install_old
[ "$(installed)" = "headroom $old" ] || fail "installed app is $(installed)"
release good "$tmp/b-new"
# The store's first launch, on Stable: the pre-release is not offered. Then the Beta channel for the rest.
: >"$tmp/app.log.cur"
isolated "$tmp/home" RUNE_DIRS_ROOT="$tmp/root" RUNE_PERF_WARN=0 HEADROOM_TEST_RELEASES_URL="$base/releases.json"   HEADROOM_TEST_UPDATE_PUBKEY="$pub" "$apps/Headroom.app/Contents/MacOS/Headroom" >"$tmp/app.log.cur" 2>&1 &
app=$!
pids+=("$app")
for _ in $(seq 60); do grep -qE 'updates: (offer|failed|no update)' "$tmp/app.log.cur" && break; sleep 0.5; done
grep -q 'updates: no update offered' "$tmp/app.log.cur" || fail "Stable offered a pre-release or did not check"
stop
sqlite3 "$tmp/root/data/io.github.fasalzein.headroom/state.sqlite3"   "INSERT INTO update_prefs (id, channel) VALUES (1, 'beta') ON CONFLICT(id) DO UPDATE SET channel = 'beta'"
ok "Stable ignores the pre-release; Beta from here on"

# 1-2. The row: placeholder key (no Install) and test key (Install), popup and Settings, light and dark.
for mode in light dark; do
  for key in placeholder test; do
    k=PLACEHOLDER-E2E # passed explicitly: the embedded key may be a real one
    if [ $key = test ]; then k=$pub; fi
    start "$mode" general "$k"
    if [ $key = placeholder ]; then
      grep -q "offer $new (blocker: Some(PlaceholderKey))" "$tmp/app.log.cur" || fail "placeholder offer not blocked"
    else
      grep -q "offer $new (blocker: None)" "$tmp/app.log.cur" || fail "test-key offer blocked"
    fi
    shot "settings-general-$key-$mode.png"
    stop
    start "$mode" - "$k"
    open_popup
    shot "popup-$key-$mode.png"
    stop
  done
done
python3 scripts/find-button.py "$out/settings-general-placeholder-light.png" lowest-primary >/dev/null 2>&1 && fail "Install shown with the placeholder key"
python3 scripts/find-button.py "$out/settings-general-test-light.png" lowest-primary >/dev/null || fail "no Install with the test key"
ok "placeholder key: row without Install; test key: row with Install (light and dark)"

# 3. Tampered asset: refused with the message, nothing replaced.
release tampered "$tmp/b-new" tamper
start light general "$pub"
click_install tamper-before.png
for _ in $(seq 60); do grep -q 'updates: failed' "$tmp/app.log.cur" && break; sleep 0.5; done
cat "$tmp/app.log.cur" >>"$tmp/app.log"
grep -q "updates: failed: $asset does not match its SHA256SUMS line" "$tmp/app.log.cur" || fail "tampered asset not refused"
sleep 1
shot settings-general-tampered-refused.png
kill -0 "$app" || fail "the app exited after a refused install"
[ "$(installed)" = "headroom $old" ] || fail "tampered install replaced the app: $(installed)"
stop
ok "tampered asset refused with its message; the app was not replaced"

# 4. The new app does not launch: rolled back to the old one, which is relaunched.
release bad "$tmp/b-bad"
start light general "$pub"
m=$(mark)
click_install rollback-before.png
for _ in $(seq 60); do kill -0 "$app" 2>/dev/null || break; sleep 0.5; done
kill -0 "$app" 2>/dev/null && fail "the app did not exit for the install"
for _ in $(seq 60); do grep -qE 'rolled back|failed' "$ulog" 2>/dev/null && break; sleep 0.5; done
grep -q 'rolling back' "$ulog" || fail "no rollback in update.log"
[ "$(installed)" = "headroom $old" ] || fail "after rollback the app is $(installed)"
for _ in $(seq 60); do requested_since "$m" "$old" && break; sleep 0.5; done
requested_since "$m" "$old" || fail "the old app was not relaunched after the rollback: $(tail -n +"$((m + 1))" "$tmp/requests.log")"
requested_since "$m" "$new" && fail "the failed new app made a request"
pkill -f "$apps/" || true
sleep 2
ok "failed launch rolled back to $old and relaunched it"

# 5. Install: the .app is swapped and the new version relaunches.
release good "$tmp/b-new"
start light general "$pub"
m=$(mark)
click_install install-before.png
for _ in $(seq 60); do kill -0 "$app" 2>/dev/null || break; sleep 0.5; done
kill -0 "$app" 2>/dev/null && fail "the app did not exit for the install"
for _ in $(seq 60); do [ "$(installed)" = "headroom $new" ] && break; sleep 0.5; done
[ "$(installed)" = "headroom $new" ] || fail "the app was not replaced: $(installed)"
for _ in $(seq 60); do requested_since "$m" "$new" && break; sleep 0.5; done
requested_since "$m" "$new" || fail "the relaunched app did not check as $new: $(tail -n +"$((m + 1))" "$tmp/requests.log")"
requested_since "$m" "$old" && fail "the old app was relaunched instead"
left=$(find "$apps" -mindepth 1 -maxdepth 1 ! -name Headroom.app)
[ -z "$left" ] || fail "staging left next to the app: $left"
ok "Install swapped the .app to $new, the new version relaunched (User-Agent) and the staging folder is gone"
echo "e2e-update: PASS"

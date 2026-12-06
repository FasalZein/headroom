#!/usr/bin/env bash
# In-app update end to end on Linux (ADR 0005): the AppImage path, on Xvfb with openbox and a tray host, against a
# fake GitHub release server and a throwaway minisign key made here. The new version is the Linux job's packaged
# test AppImage (HEADROOM_E2E_APPIMAGE_PACKAGED: HEADROOM_PACKAGED + test-endpoints, the crate version); the old
# one is built here from the same tree as <crate>-e2e.1 (a pre-release, so older) and packaged with the job's
# pinned AppImage tools. Proves, on Settings → General:
#   1. placeholder key: the update row shows without Install (screenshots light and dark);
#   2. test key: the row offers Install (screenshots light and dark);
#   3. a tampered asset is refused with "does not match its SHA256SUMS line"; the AppImage is unchanged;
#   4. Install replaces the AppImage (it prints the new version) and the new version relaunches: after a mark in
#      the request log, the release list is requested by exactly Headroom-updater/<new> and never by <old>.
#   scripts/e2e-update-linux.sh <out-dir>
set -euo pipefail
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-update-linux.sh <out-dir>}
mkdir -p "$out"
out=$(cd "$out" && pwd)
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
new_appimage=${HEADROOM_E2E_APPIMAGE_PACKAGED:?the Linux e2e job sets HEADROOM_E2E_APPIMAGE_PACKAGED}

if [[ ${E2E_INNER:-} != 1 ]]; then
  export DISPLAY=:98
  Xvfb "$DISPLAY" -screen 0 1280x900x24 -nolisten tcp >"$out/xvfb.log" 2>&1 &
  xvfb=$!
  trap 'kill $xvfb 2>/dev/null || true' EXIT
  for _ in $(seq 50); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.2; done
  E2E_INNER=1 dbus-run-session -- "$0" "$out"
  exit
fi

tmp=$(mktemp -d)
apps="$tmp/apps"
ulog="$tmp/home/.local/state/headroom/update.log"
pids=()
cleanup() {
  for p in ${pids[@]+"${pids[@]}"}; do kill "$p" 2>/dev/null || true; done
  pkill -f "$tmp/" 2>/dev/null || true
  pkill -f appimage_extracted_ 2>/dev/null || true
  cp "$tmp"/app.log "$tmp"/requests.log "$out/" 2>/dev/null || true
  cp "$ulog" "$out/update.log" 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup EXIT
fail() { echo "e2e: FAIL $*"; tail -30 "$tmp/app.log.cur" 2>/dev/null || true; cat "$ulog" 2>/dev/null || true; import -window root "$out/failure.png" 2>/dev/null || true; exit 1; }
ok() { echo "e2e: ok $*"; }
command -v minisign >/dev/null || sudo apt-get install -y -q minisign >/dev/null

crate=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
old="$crate-e2e.1" new="$crate"
tools="${RUNNER_TEMP:-/nonexistent}/appimage"
[[ -x $tools/appimagetool && -f $tools/runtime ]] || fail "no pinned AppImage tools at $tools (the Linux e2e job downloads them)"
HEADROOM_PACKAGED=1 HEADROOM_RELEASE_VERSION=$old CARGO_TARGET_DIR=target/e2e-packaged \
  cargo build -q --release --locked -p headroom --bin headroom --features test-endpoints
APPIMAGETOOL="$tools/appimagetool" APPIMAGE_RUNTIME="$tools/runtime" \
  scripts/package-linux.sh target/e2e-packaged/release/headroom "$old" x64 "$tmp/dist-old" >/dev/null
mkdir -p "$apps" "$tmp/home" "$tmp/root" "$tmp/srv/dl"
appimage="$apps/Headroom.AppImage"
install -m 755 "$tmp/dist-old/Headroom-$old-linux-x64.AppImage" "$appimage"
installed() { APPIMAGE_EXTRACT_AND_RUN=1 "$appimage" --version 2>/dev/null || echo "not runnable"; }
[ "$(installed)" = "headroom $old" ] || fail "installed AppImage is $(installed)"
[ "$(APPIMAGE_EXTRACT_AND_RUN=1 "$new_appimage" --version)" = "headroom $new" ] || fail "the packaged AppImage is not $new"

openbox >"$out/openbox.log" 2>&1 &
pids+=($!)
python3 scripts/sni-host.py >"$out/sni-host.log" 2>&1 &
pids+=($!)

minisign -G -W -p "$tmp/test.pub" -s "$tmp/test.key" >/dev/null
pub=$(sed -n 2p "$tmp/test.pub")
asset="Headroom-$new-linux-x64.AppImage"
port=$((20000 + RANDOM % 20000))
base="http://127.0.0.1:$port"
release() { # <name> [tamper]: publishes v<new> with the packaged AppImage as the asset, signed by the test key
  local d="$tmp/srv/dl/$1"
  mkdir -p "$d"
  cp "$new_appimage" "$d/$asset"
  (cd "$d" && sha256sum "$asset" >SHA256SUMS)
  minisign -S -s "$tmp/test.key" -m "$d/SHA256SUMS" -x "$d/SHA256SUMS.minisig" >/dev/null
  if [ "${2:-}" = tamper ]; then printf 'tampered' >>"$d/$asset"; fi
  cat >"$tmp/srv/releases.json" <<JSON
[{"tag_name":"v$new","html_url":"$base/notes","draft":false,"prerelease":false,"assets":[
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
: >"$tmp/requests.log"
python3 "$tmp/server.py" "$port" "$tmp/srv" "$tmp/requests.log" &
pids+=($!)

app=
start() { # <appearance> <key>
  : >"$tmp/app.log.cur"
  (cd "$apps" && isolated "$tmp/home" RUNE_DIRS_ROOT="$tmp/root" APPIMAGE_EXTRACT_AND_RUN=1 HEADROOM_APPEARANCE="$1" \
    HEADROOM_TEST_SETTINGS=general HEADROOM_TEST_RELEASES_URL="$base/releases.json" HEADROOM_TEST_UPDATE_PUBKEY="$2" \
    "$appimage") >"$tmp/app.log.cur" 2>&1 &
  app=$!
  pids+=("$app")
  for _ in $(seq 120); do grep -qE 'updates: (offer|failed|no update)' "$tmp/app.log.cur" && break; sleep 0.5; done
  cat "$tmp/app.log.cur" >>"$tmp/app.log"
  grep -q 'updates: offer' "$tmp/app.log.cur" || fail "no update offered ($1)"
  sleep 3
}
stop() {
  kill "$app" 2>/dev/null || true
  pkill -f appimage_extracted_ 2>/dev/null || true
  for _ in $(seq 40); do pgrep -f appimage_extracted_ >/dev/null || break; sleep 0.25; done
  wait "$app" 2>/dev/null || true
}
# The Settings window: the largest viewable top-level window.
settings_win() {
  local id info w h best='' area=0
  while read -r id; do
    info=$(xwininfo -id "$id")
    grep -q 'Map State: IsViewable' <<<"$info" || continue
    w=$(sed -n 's/.*Width: *\([0-9]*\)/\1/p' <<<"$info")
    h=$(sed -n 's/.*Height: *\([0-9]*\)/\1/p' <<<"$info")
    [ $((w * h)) -gt "$area" ] && area=$((w * h)) && best=$id
  done < <(xwininfo -root -children | sed -n 's/^ *\(0x[0-9a-f]*\) .*/\1/p')
  [ "$area" -gt 150000 ] && echo "$best"
}
shot() { # <png>
  local id=
  for _ in $(seq 20); do id=$(settings_win || true); [ -n "$id" ] && break; sleep 0.5; done
  [ -n "$id" ] || fail "no Settings window for $1"
  import -window "$id" "$out/$1"
  echo "e2e: shot $out/$1"
}
click_install() { # <png>
  local xy bx by info X Y id
  shot "$1"
  xy=$(E2E_SCALE=1 python3 scripts/find-button.py "$out/$1" lowest-primary) || fail "no Install button in $1"
  read -r bx by <<<"$xy"
  id=$(settings_win)
  info=$(xwininfo -id "$id")
  X=$(sed -n 's/.*Absolute upper-left X: *\(-*[0-9]*\)/\1/p' <<<"$info")
  Y=$(sed -n 's/.*Absolute upper-left Y: *\(-*[0-9]*\)/\1/p' <<<"$info")
  xdotool mousemove --sync "$((X + bx))" "$((Y + by))" click 1
  echo "e2e: clicked Install at $bx $by in $1"
}
requested_since() { # <mark> <version>
  tail -n +"$(($1 + 1))" "$tmp/requests.log" | grep -qx "/releases.json Headroom-updater/$2"
}
mark() { wc -l <"$tmp/requests.log" | tr -d ' '; }

# 1-2. The row: placeholder key (no Install) and test key (Install), light and dark.
release good
for mode in light dark; do
  for key in placeholder test; do
    k=PLACEHOLDER-E2E
    if [ $key = test ]; then k=$pub; fi
    start "$mode" "$k"
    if [ $key = placeholder ]; then
      grep -q "offer $new (blocker: Some(PlaceholderKey))" "$tmp/app.log.cur" || fail "placeholder offer not blocked"
    else
      grep -q "offer $new (blocker: None)" "$tmp/app.log.cur" || fail "test-key offer blocked (not seen as an AppImage?)"
    fi
    shot "settings-general-$key-$mode.png"
    stop
  done
done
E2E_SCALE=1 python3 scripts/find-button.py "$out/settings-general-placeholder-light.png" lowest-primary >/dev/null 2>&1 && fail "Install shown with the placeholder key"
E2E_SCALE=1 python3 scripts/find-button.py "$out/settings-general-test-light.png" lowest-primary >/dev/null || fail "no Install with the test key"
ok "placeholder key: row without Install; test key: row with Install (light and dark)"

# 3. Tampered asset: refused with the message, the AppImage unchanged.
before=$(sha256sum "$appimage" | cut -d' ' -f1)
release tampered tamper
start light "$pub"
click_install tamper-before.png
for _ in $(seq 120); do grep -q 'updates: failed' "$tmp/app.log.cur" && break; sleep 0.5; done
cat "$tmp/app.log.cur" >>"$tmp/app.log"
grep -q "updates: failed: $asset does not match its SHA256SUMS line" "$tmp/app.log.cur" || fail "tampered asset not refused"
sleep 1
shot settings-general-tampered-refused.png
[ "$(sha256sum "$appimage" | cut -d' ' -f1)" = "$before" ] || fail "the tampered install changed the AppImage"
stop
ok "tampered asset refused with its message; the AppImage was not replaced"

# 4. Install: the AppImage is replaced and the new version relaunches.
release good
start light "$pub"
m=$(mark)
click_install install-before.png
for _ in $(seq 120); do [ "$(installed)" = "headroom $new" ] && break; sleep 0.5; done
[ "$(installed)" = "headroom $new" ] || fail "the AppImage was not replaced: $(installed)"
[ -x "$appimage" ] || fail "the new AppImage is not executable"
for _ in $(seq 120); do requested_since "$m" "$new" && break; sleep 0.5; done
requested_since "$m" "$new" || fail "the relaunched app did not check as $new: $(tail -n +"$((m + 1))" "$tmp/requests.log")"
requested_since "$m" "$old" && fail "the old app checked again after the install"
sleep 3
shot settings-general-after-install.png
left=$(find "$apps" -mindepth 1 -maxdepth 1 ! -name Headroom.AppImage)
[ -z "$left" ] || fail "staging left next to the AppImage: $left"
ok "Install replaced the AppImage with $new, the new version relaunched (User-Agent) and nothing is left beside it"
echo "e2e-update-linux: PASS"

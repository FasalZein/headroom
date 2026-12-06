#!/usr/bin/env bash
# Linux tray end-to-end check: runs the Headroom AppImage on a virtual X display (Xvfb) with a
# StatusNotifierItem host (scripts/sni-host.py) on a private session bus, checks over D-Bus that
# Headroom registered a tray item, clicks it and checks that the popup opens at the top-right corner
# (Linux has no tray icon rect). Screenshots and logs go to <out-dir>.
# Usage: scripts/e2e-tray-linux.sh <Headroom AppImage> <out-dir>
# A window manager (openbox) runs as on a desktop: Headroom closes the popup when it loses focus, and without
# a window manager nothing gives the new popup focus.
# Needs (Ubuntu): openbox xvfb x11-utils xdotool imagemagick dbus python3-dbus python3-gi python3-tk
# mesa-vulkan-drivers libvulkan1 libegl1 libgl1-mesa-dri libxkbcommon-x11-0 libxcursor1 libxi6 libxrandr2
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
[[ $# -eq 2 ]] || { echo 'usage: scripts/e2e-tray-linux.sh <Headroom AppImage> <out-dir>' >&2; exit 2; }
appimage=$(realpath "$1") out=$2
mkdir -p "$out"
out=$(realpath "$out")
root=$(cd "$(dirname "$0")/.." && pwd)

if [[ ${E2E_TRAY_INNER:-} != 1 ]]; then
  export DISPLAY=:99
  Xvfb "$DISPLAY" -screen 0 1280x800x24 -nolisten tcp >"$out/xvfb.log" 2>&1 &
  xvfb=$!
  trap 'kill $xvfb 2>/dev/null || true' EXIT
  for _ in $(seq 50); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.2; done
  xdpyinfo >/dev/null || { echo "e2e-tray: Xvfb did not start" >&2; exit 1; }
  # A private session bus for the host and the app.
  E2E_TRAY_INNER=1 dbus-run-session -- "$0" "$appimage" "$out"
  exit
fi

pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; }
trap cleanup EXIT
fail() { echo "e2e-tray: $*" >&2
  { xwininfo -root -tree; xwininfo -root -children | sed -n 's/^ *\(0x[0-9a-f]*\) .*/\1/p' | xargs -rn1 xwininfo -id; } \
    >"$out/windows-at-failure.txt" 2>&1 || true
  import -window root "$out/failure.png" || true; exit 1; }

command -v openbox >/dev/null || fail "openbox is not installed"
openbox >"$out/openbox.log" 2>&1 &
pids+=($!)
# Map, unmap and configure events of every top-level window, for diagnosis.
xev -root -event substructure >"$out/x-events.log" 2>&1 &
pids+=($!)
python3 "$root/scripts/sni-host.py" >"$out/sni-host.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do grep -q 'sni-host: watching' "$out/sni-host.log" && break; sleep 0.2; done
grep -q 'sni-host: watching' "$out/sni-host.log" || fail "sni-host did not start: $(cat "$out/sni-host.log")"

home=$(mktemp -d)
install -m 755 "$appimage" "$home/Headroom.AppImage"  # artifact downloads drop the exec bit
# Extract-and-run: no FUSE on runners and in containers. A fresh HOME: no accounts, first launch.
(cd "$home" && isolated "$home" RUNE_DIRS_ROOT="$home/root" APPIMAGE_EXTRACT_AND_RUN=1 RUST_BACKTRACE=1 ./Headroom.AppImage) >"$out/headroom.log" 2>&1 &
pids+=($!)

watcher_get() {
  dbus-send --session --print-reply=literal --dest=org.kde.StatusNotifierWatcher /StatusNotifierWatcher \
    org.freedesktop.DBus.Properties.Get string:org.kde.StatusNotifierWatcher "string:$1"
}
items=""
for _ in $(seq 120); do
  items=$(watcher_get RegisteredStatusNotifierItems | grep -o ':[0-9.]*/[A-Za-z/]*' || true)
  [[ -n $items ]] && break
  kill -0 "${pids[3]}" 2>/dev/null || fail "headroom exited: $(tail -30 "$out/headroom.log")"
  sleep 0.5
done
[[ -n $items ]] || fail "no tray item registered in 60 s; headroom log: $(tail -30 "$out/headroom.log")"
item=$(head -1 <<<"$items")
name=${item%%/*} path=/${item#*/}
item_get() {
  dbus-send --session --print-reply=literal --dest="$name" "$path" \
    org.freedesktop.DBus.Properties.Get string:org.kde.StatusNotifierItem "string:$1"
}
{
  echo "RegisteredStatusNotifierItems: $(tr '\n' ' ' <<<"$items")"
  for prop in Id Title Category Status Menu ItemIsMenu; do echo "$prop: $(item_get "$prop" | xargs)"; done
} | tee "$out/dbus.txt"
grep -qi '^Id: .*headroom' "$out/dbus.txt" || fail "the registered item is not Headroom's"

# The host draws the item; wait for it, then the screenshot of the tray.
for _ in $(seq 40); do grep -q "sni-host: drew $item" "$out/sni-host.log" && break; sleep 0.25; done
grep -q "sni-host: drew $item" "$out/sni-host.log" || fail "sni-host did not draw $item"
sleep 1
import -window root "$out/1-tray.png"

# The first refresh changes the item's title ("Headroom" -> "–"), and the host then destroys and
# redraws its label and shrinks its window. A click during that redraw is lost: wait until the
# host has drawn nothing new for 2 s (at most 20 s).
draws=-1
for _ in $(seq 10); do
  now=$(grep -c 'sni-host: drew' "$out/sni-host.log" || true)
  [[ $now == "$draws" ]] && break
  draws=$now
  sleep 2
done
# Click the item in the host window (top-left of the display); the host calls Activate(x, y).
# Geometry is read just before each click, as the window resizes with the title. xwininfo's
# absolute position, not xdotool getwindowgeometry: under openbox xdotool adds the frame offset
# twice (CI run 47630274155 reported y=40 for a client drawn at y~20, and the click fell below it).
host=$(xdotool search --name '^sni-host$' | head -1)
[[ -n $host ]] || fail "no sni-host window"
before=$(xwininfo -root -children | grep -c '^ *0x' || true)
for attempt in 1 2 3; do
  info=$(xwininfo -id "$host")
  X=$(sed -n 's/.*Absolute upper-left X: *\(-*[0-9]*\)/\1/p' <<<"$info")
  Y=$(sed -n 's/.*Absolute upper-left Y: *\(-*[0-9]*\)/\1/p' <<<"$info")
  WIDTH=$(sed -n 's/.*Width: *\([0-9]*\)/\1/p' <<<"$info")
  HEIGHT=$(sed -n 's/.*Height: *\([0-9]*\)/\1/p' <<<"$info")
  echo "click $attempt at $((X + 12)),$((Y + HEIGHT / 2)) (host $X,$Y ${WIDTH}x$HEIGHT)" | tee -a "$out/dbus.txt"
  xdotool mousemove --sync $((X + 12)) $((Y + HEIGHT / 2)) click 1
  for _ in $(seq 8); do grep -q 'sni-host: Activate' "$out/sni-host.log" && break; sleep 0.25; done
  grep -q 'sni-host: Activate' "$out/sni-host.log" && break
done
grep -q 'sni-host: Activate' "$out/sni-host.log" || fail "the click did not reach the host"

# The popup: a new mapped top-level window whose right edge is at the right screen edge, near the top.
screen_w=$(xdpyinfo | sed -n 's/.*dimensions: *\([0-9]*\)x.*/\1/p')
popup=""
for _ in $(seq 60); do
  while read -r id; do
    info=$(xwininfo -id "$id")
    grep -q 'Map State: IsViewable' <<<"$info" || continue
    x=$(sed -n 's/.*Absolute upper-left X: *\(-*[0-9]*\)/\1/p' <<<"$info")
    y=$(sed -n 's/.*Absolute upper-left Y: *\(-*[0-9]*\)/\1/p' <<<"$info")
    w=$(sed -n 's/.*Width: *\([0-9]*\)/\1/p' <<<"$info")
    h=$(sed -n 's/.*Height: *\([0-9]*\)/\1/p' <<<"$info")
    [[ $id == "$host" || $w -lt 100 || $h -lt 100 ]] && continue
    popup="$id x=$x y=$y w=$w h=$h"
  done < <(xwininfo -root -children | sed -n 's/^ *\(0x[0-9a-f]*\) .*/\1/p')
  [[ -n $popup ]] && break
  sleep 0.5
done
[[ -n $popup ]] || fail "no popup window after the click (top-level windows before: $before)"
echo "popup: $popup (screen width $screen_w)" | tee -a "$out/dbus.txt"
read -r _ x y w h <<<"$popup"
x=${x#x=} y=${y#y=} w=${w#w=}
right=$((x + w))
# Corner fallback: the popup's right edge within 64 px of the screen's right edge, its top in the top quarter.
(( screen_w - right >= 0 && screen_w - right <= 64 && y >= 0 && y < 200 )) \
  || fail "popup at x=$x y=$y w=$w is not at the top-right corner of a $screen_w px wide screen"
sleep 2
import -window root "$out/2-popup.png"
echo "e2e-tray: PASS (item $item, popup $popup)"

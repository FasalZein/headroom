#!/usr/bin/env bash
# Linux in-window menus and keyboard context menus (review chunk B popup.rs:304, chunk C
# settings.rs:477): Rune has no native pop-up menus on Linux, so every menu is drawn in the window
# (hairline::fallback_menu). On Xvfb + openbox, against a fake Codex server, with the packaged
# test-endpoints AppImage: 1. the popup (HEADROOM_OPEN_POPUP=1): Tab to the Codex Provider header,
# the Menu key opens the Provider menu in the window, Escape dismisses it; Menu, Tab + Return picks
# its first item (Refresh). 2. The Dashboard (HEADROOM_OPEN_DASHBOARD=1): Tab to a limit row,
# Shift+F10 opens its menu in the window, Escape dismisses it; Shift+F10, Tab + Return pins the
# limit and the reopened menu offers Unpin. Observed through the app log and
# screenshots.
# Usage: scripts/e2e-menus-linux.sh <out-dir>
# Needs (Ubuntu): openbox xvfb x11-utils xdotool imagemagick dbus
set -euo pipefail
# The app under test never sees the owner's logins: launch it through isolated.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?usage: scripts/e2e-menus-linux.sh <out-dir>}
mkdir -p "$out"
out=$(cd "$out" && pwd)
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
appimage_src=${HEADROOM_E2E_APPIMAGE_PACKAGED:?the Linux e2e job sets HEADROOM_E2E_APPIMAGE_PACKAGED}

if [[ ${E2E_INNER:-} != 1 ]]; then
  export DISPLAY=:97
  Xvfb "$DISPLAY" -screen 0 1400x900x24 -nolisten tcp >"$out/xvfb.log" 2>&1 &
  xvfb=$!
  trap 'kill $xvfb 2>/dev/null || true' EXIT
  for _ in $(seq 50); do xdpyinfo >/dev/null 2>&1 && break; sleep 0.2; done
  E2E_INNER=1 dbus-run-session -- "$0" "$out"
  exit
fi

tmp=$(mktemp -d)
pids=()
cleanup() {
  for p in ${pids[@]+"${pids[@]}"}; do kill "$p" 2>/dev/null || true; done
  pkill -f "$tmp/" 2>/dev/null || true
  pkill -f appimage_extracted_ 2>/dev/null || true
  cp "$tmp"/app-*.log "$out/" 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup EXIT
log=""
fail() { echo "e2e: FAIL $*"; [ -n "$log" ] && tail -40 "$log"; import -window root "$out/failure.png" 2>/dev/null || true; exit 1; }
ok() { echo "e2e: ok $*"; }

openbox >"$out/openbox.log" 2>&1 &
pids+=($!)
cport=$((20000 + RANDOM % 20000))
mkdir -p "$tmp/srv" "$tmp/codex"
now=$(date +%s)
b64() { printf '%s' "$1" | base64 -w0 | tr '+/' '-_' | tr -d '='; }
jwt() { printf '%s.%s.sig' "$(b64 '{"alg":"none"}')" "$(b64 "$1")"; }
cat >"$tmp/codex/auth.json" <<EOF
{"OPENAI_API_KEY":null,"tokens":{"id_token":"$(jwt '{"email":"e2e@example.com"}')",
 "access_token":"$(jwt "{\"exp\":$((now + 86400))}")","refresh_token":"unused","account_id":"acct-e2e"}}
EOF
printf '{"status":200,"used":55,"weekly":20}' >"$tmp/srv/control.json"
python3 scripts/fake-codex-server.py "$cport" "$tmp/srv" >"$out/fake-codex.log" 2>&1 &
pids+=($!)
install -m 755 "$appimage_src" "$tmp/Headroom.AppImage"

launch() { # <name> <env...>: one app run, log in $tmp/app-<name>.log
  local name=$1; shift
  log="$tmp/app-$name.log"
  mkdir -p "$tmp/$name/home" "$tmp/$name/root"
  (cd "$tmp" && isolated "$tmp/$name/home" RUNE_DIRS_ROOT="$tmp/$name/root" APPIMAGE_EXTRACT_AND_RUN=1 \
    CODEX_HOME="$tmp/codex" HEADROOM_CODEX_BASE_URL="http://127.0.0.1:$cport" HEADROOM_APPEARANCE=light \
    HEADROOM_TEST_KEEP_POPUP=1 RUNE_PERF_WARN=0 RUST_BACKTRACE=1 "$@" ./Headroom.AppImage) >"$log" 2>&1 &
  app=$!
  pids+=("$app")
}
wait_log() { # <pattern> <seconds>
  for _ in $(seq $(($2 * 4))); do grep -q "$1" "$log" && return 0; sleep 0.25; done
  return 1
}
since() { tail -n +"$1" "$log"; }   # log lines from line $1 on
mark() { echo $(($(wc -l <"$log") + 1)); }
window() { # <min width>: a viewable top-level window at least that wide
  local id w
  for id in $(xdotool search --onlyvisible --name '.' 2>/dev/null | tac); do
    w=$(xwininfo -id "$id" | sed -n 's/.*Width: *\([0-9]*\)/\1/p')
    [ "${w:-0}" -ge "$1" ] && { echo "$id"; return; }
  done
}
# To the focused window (xdotool --window would send synthetic events, which winit drops).
key() { xdotool key --clearmodifiers "$@"; sleep 0.4; }
# Tab through the window until <menu key> logs <pattern>; at most <n> Tabs.
tab_to_menu() { # <menu key> <pattern> <n>
  local m i
  for i in $(seq "$3"); do
    m=$(mark)
    key Tab
    key "$1"
    sleep 0.6
    if since "$m" | grep -q "$2"; then echo "menu after $i Tabs"; return 0; fi
    # Another control's menu: close it and Tab on.
    if since "$m" | grep -q 'in-window menu open'; then key Escape; fi
  done
  return 1
}
focus_win() { xdotool windowactivate --sync "$win" 2>/dev/null || xdotool windowfocus --sync "$win"; sleep 1; }

# 1. The popup's Provider menu.
launch popup HEADROOM_OPEN_POPUP=1
sleep 10
win=$(window 300); [ -n "$win" ] || fail "no popup window"
focus_win
import -window root "$out/1-popup.png"
# The Default Tab is Priority (no Provider headers): Tab to All usage (refresh, Priority, All usage)
# and press it.
key Tab; key Tab; key Tab; key space
sleep 1
import -window root "$out/1b-popup-all-usage.png"
tab_to_menu Menu 'provider menu open' 8 || fail "the Menu key never opened the Provider menu"
wait_log 'in-window menu open (dashboard false' 5 || fail "the Provider menu did not open in the window"
ok "Menu key on the Provider header: the Provider menu opens in the popup"
sleep 0.5
import -window root "$out/2-popup-provider-menu.png"
m=$(mark); key Escape; sleep 0.5
since "$m" | grep -q 'in-window menu dismissed' || fail "Escape did not dismiss the in-window menu"
ok "Escape dismisses it"
m=$(mark); key Menu; sleep 0.6
since "$m" | grep -q 'in-window menu open' || fail "the Menu key did not reopen the Provider menu"
key Tab; key Return; sleep 0.6
since "$m" | grep -q 'in-window menu pick 0' || fail "Tab + Return in the in-window menu picked nothing"
since "$m" | grep -q 'provider menu codex Refresh' || fail "the pick did not reach the Provider action"
ok "Menu, Tab + Return picks Refresh"
kill "$app" 2>/dev/null || true; pkill -f appimage_extracted_ 2>/dev/null || true; sleep 2

# 2. The Dashboard's limit menu.
launch dashboard HEADROOM_OPEN_DASHBOARD=1
wait_log 'Dashboard opened' 40 || fail "no Dashboard"
sleep 8
win=$(window 900); [ -n "$win" ] || fail "no Dashboard window"
focus_win
tab_to_menu shift+F10 'dashboard true, 2 entries: Pin to Priority' 16 || fail "Shift+F10 never opened a Dashboard limit menu"
wait_log 'in-window menu open (dashboard true' 5 || fail "the Dashboard menu did not open in the window"
ok "Shift+F10 on a Dashboard row: its menu opens in the window"
sleep 0.5
import -window root "$out/3-dashboard-menu.png"
m=$(mark); key Escape; sleep 0.5
since "$m" | grep -q 'in-window menu dismissed' || fail "Escape did not dismiss the Dashboard menu"
ok "Escape dismisses it"
# Review C windows.rs:318: the Dashboard's shared window draws the menu from its own state; a
# keyboard pick reaches the limit action and the store (the reopened menu offers Unpin).
m=$(mark); key shift+F10; sleep 0.6
since "$m" | grep -q 'in-window menu open (dashboard true, 2 entries: Pin to Priority' \
  || fail "Shift+F10 did not reopen the Dashboard limit menu (Pin to Priority first)"
key Tab; key Return; sleep 1
since "$m" | grep -q 'in-window menu pick 0' || fail "Tab + Return in the Dashboard menu picked nothing"
since "$m" | grep -q 'limit menu .* Pin(true)' || fail "the pick did not reach the limit action"
import -window root "$out/4-dashboard-picked.png"
m=$(mark); key shift+F10; sleep 0.6
since "$m" | grep -q 'in-window menu open (dashboard true, 2 entries: Unpin from Priority' \
  || fail "after Pin the stored limit is not pinned (the menu does not offer Unpin)"
ok "Shift+F10, Tab + Return pins the limit; the reopened menu offers Unpin"
key Escape
echo "e2e: menus-linux passed"

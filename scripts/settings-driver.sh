#!/usr/bin/env bash
# Helpers for driving the Settings window by pid (sourced by e2e-settings-actions-macos.sh).
# Coordinates are window-relative points measured from the window's top-left corner.
set -euo pipefail
: "${HR_PID:?}" "${HR_OUT:?}"
bounds() { "$TMPDIR/hr-window-bounds" "$HR_PID"; }
click_at() { # <x> <y>
  local x y w h
  read -r x y w h < <(bounds)
  osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $HR_PID) to true" >/dev/null
  "$TMPDIR/hr-click" "$((x + $1))" "$((y + $2))"
  sleep 0.8
}
type_text() { osascript -e "tell application \"System Events\" to keystroke \"$1\""; sleep 0.5; }
key_code() { osascript -e "tell application \"System Events\" to key code $1"; sleep 0.5; }
shot() { # <name>
  local id
  id=$("$TMPDIR/hr-window-id" "$HR_PID")
  screencapture -x -o -l "$id" "$HR_OUT/$1.png"
  echo "shot $HR_OUT/$1.png"
}

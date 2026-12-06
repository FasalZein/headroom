#!/usr/bin/env bash
# Renders the tray popup offscreen (Rune --snap, no window, no tray) from a fixed Snapshot, light and
# dark, under each display-preference state. Usage: scripts/snap-popup.sh <out-dir> [state ...]
# (default flipped privacy; see windows::snap_popup).
set -euo pipefail
out=${1:?out dir}; shift
states=("$@"); [ $# -gt 0 ] || states=(default flipped privacy priority unify)
mkdir -p "$out"
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
for state in "${states[@]}"; do
  for mode in light dark; do
    f="$out/popup-$state-$mode.png"
    env -u OPENROUTER_API_KEY -u OPENAI_API_KEY -u ANTHROPIC_API_KEY HOME="$tmp/home" \
      RUNE_DIRS_ROOT="$tmp/root" RUNE_CREDENTIALS=memory RUNE_LOGIN_ITEM=memory RUNE_PERF_WARN=0 \
      HEADROOM_APPEARANCE="$mode" HEADROOM_SNAP_POPUP="$state" \
      timeout 120 ./target/debug/headroom --snap "$f" >>"$tmp/log" 2>&1 || {
        echo "snap $state $mode failed"; tail -20 "$tmp/log"; exit 1; }
    # Headless renders are 900 tall: cut the empty bottom.
    read -r tw th tx ty < <(magick "$f" -format $'%w %h %X %Y\n' -fuzz 2% -trim info: | tr -d '+')
    magick "$f" -crop "$(magick identify -format %w "$f")x$((ty + th + 16))+0+0" +repage "$f"
    echo "$f"
  done
done
/bin/rm -rf "$tmp"

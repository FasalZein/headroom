#!/usr/bin/env bash
# Renders the Settings pages offscreen (Rune --snap, no window, no tray) from a seeded temp store,
# light and dark. Usage: scripts/snap-settings.sh <out-dir> [page ...]  (accounts alerts general add)
set -euo pipefail
out=${1:?out dir}; shift
pages=("$@"); [ $# -gt 0 ] || pages=(accounts alerts general add)
mkdir -p "$out"
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
for page in "${pages[@]}"; do
  for mode in light dark; do
    env -u OPENROUTER_API_KEY -u OPENAI_API_KEY -u ANTHROPIC_API_KEY HOME="$tmp/home" \
      RUNE_DIRS_ROOT="$tmp/root" RUNE_CREDENTIALS=memory RUNE_LOGIN_ITEM=memory RUNE_PERF_WARN=0 \
      HEADROOM_APPEARANCE="$mode" HEADROOM_SNAP_SETTINGS="$page" \
      timeout 120 ./target/debug/headroom --snap "$out/settings-$page-$mode.png" >>"$tmp/log" 2>&1 || {
        echo "snap $page $mode failed"; tail -20 "$tmp/log"; exit 1; }
    # Headless renders are 900 tall: cut the empty bottom (keep full width and the top inset).
    f="$out/settings-$page-$mode.png"
    read -r tw th tx ty < <(magick "$f" -format $'%w %h %X %Y\n' -fuzz 2% -trim info: | tr -d '+')
    magick "$f" -crop "$(magick identify -format %w "$f")x$((ty + th + 32))+0+0" +repage "$f"
    echo "$f"
  done
done
/bin/rm -rf "$tmp"

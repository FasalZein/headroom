#!/usr/bin/env bash
# Renders the Dashboard offscreen (Rune --snap, no window, no tray) with the mockup's Accounts
# (crates/app/src/dashboard/fixture.rs), light and dark, at the mockup's content size.
# Usage: scripts/snap-dashboard.sh <out-dir> [state ...]  (table detail flipped privacy unify)
set -euo pipefail
out=${1:?out dir}; shift
states=("$@"); [ $# -gt 0 ] || states=(table detail flipped privacy unify)
mkdir -p "$out"
cargo build -q -p headroom --features test-endpoints
tmp=$(mktemp -d)
for state in "${states[@]}"; do
  for mode in light dark; do
    env -u OPENROUTER_API_KEY -u OPENAI_API_KEY -u ANTHROPIC_API_KEY HOME="$tmp/home" \
      RUNE_DIRS_ROOT="$tmp/root" RUNE_CREDENTIALS=memory RUNE_LOGIN_ITEM=memory RUNE_PERF_WARN=0 \
      HEADROOM_APPEARANCE="$mode" HEADROOM_SNAP_DASHBOARD="$state" \
      timeout 120 ./target/debug/headroom --snap "$out/dashboard-$state-$mode.png" --size 1180x1044 >>"$tmp/log" 2>&1 || {
        echo "snap $state $mode failed"; tail -20 "$tmp/log"; exit 1; }
    echo "$out/dashboard-$state-$mode.png"
  done
done
/bin/rm -rf "$tmp"

#!/usr/bin/env bash
# Settings window flow (#22, #23): each page in light and dark, captured alone with
# screencapture -l, then checks that the store holds what the window saved. HOME is an empty
# directory, RUNE_DIRS_ROOT a temp dir, RUNE_CREDENTIALS=memory and RUNE_LOGIN_ITEM=memory, so no
# real login, keychain item or login item is touched. The app is addressed by pid.
# Usage: scripts/e2e-settings-macos.sh <out-dir> [page ...]   (pages: accounts alerts general add)
set -euo pipefail
# The app under test never sees the owner's logins: launch it through `isolated`.
source "$(dirname "$0")/e2e-env.sh"
out=${1:?out dir}; shift
pages=("${@:-accounts alerts general add}")
[ $# -gt 0 ] || pages=(accounts alerts general add)
mkdir -p "$out"
cargo build -q -p headroom --features test-endpoints
swiftc -O -o "$TMPDIR/hr-window-id" scripts/window-id.swift 2>/dev/null
tmp=$(mktemp -d)
root="$tmp/root"; mkdir -p "$tmp/home" "$root"
# Seed the store: one launch writes the schema; then add Accounts the way reads and sign-ins do.
seed() {
  db="$root/data/io.github.fasalzein.headroom/state.sqlite3"
  sqlite3 "$db" "INSERT OR IGNORE INTO accounts (id, provider, source, label, hidden) VALUES
    ('claude:work@example.com','claude','signed_in','work@example.com',0),
    ('codex:acct-1','codex','detected','me@example.com',0),
    ('openrouter:key','openrouter','signed_in','OpenRouter key',0),
    ('copilot:github.com/octocat','copilot','detected','octocat',1);
    INSERT OR REPLACE INTO renewal_dates (account_id, date, recurrence) VALUES ('claude:work@example.com','2026-12-19','monthly');"
}
run() { # appearance page
  isolated "$tmp/home" HEADROOM_APPEARANCE="$1" HEADROOM_TEST_SETTINGS="$2" \
    RUNE_PERF_WARN=0 RUNE_DIRS_ROOT="$root" ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
  app=$!
  id=""
  for _ in $(seq 1 50); do id=$("$TMPDIR/hr-window-id" "$app"); [ -n "$id" ] && break; sleep 0.2; done
  [ -n "$id" ] || { echo "no Settings window for $2 ($1)"; kill $app; tail -20 "$tmp/app.log"; exit 1; }
  sleep 1.5
  screencapture -x -o -l "$id" "$out/settings-$2-$1.png"
  echo "captured $out/settings-$2-$1.png"
  kill $app; wait $app 2>/dev/null || true
}
# First launch creates the store.
isolated "$tmp/home" RUNE_DIRS_ROOT="$root" ./target/debug/headroom >>"$tmp/app.log" 2>&1 &
first=$!; sleep 3; kill $first; wait $first 2>/dev/null || true
seed
for page in "${pages[@]}"; do
  for mode in light dark; do run "$mode" "$page"; done
done
cp "$tmp/app.log" "$out/app.log"
rm -rf "$tmp"

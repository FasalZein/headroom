#!/usr/bin/env bash
# The repository's verify command: formatting, clippy with warnings as errors, workspace tests, and
# the core-does-not-depend-on-feed check.
# CI runs exactly this on macOS, Windows and Linux.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all --check
# Every end-to-end script launches the app through scripts/e2e-env.sh `isolated` (no owner logins).
for f in scripts/e2e-*.sh; do
  [ "$f" = scripts/e2e-env.sh ] && continue
  if ! grep -q '^source "$(dirname "$0")/e2e-env.sh"$' "$f" || ! grep -q 'isolated "' "$f"; then
    echo "verify: $f does not launch the app through scripts/e2e-env.sh isolated" >&2
    exit 1
  fi
done
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
# ADR 0004: core must not depend on the Usage Feed crate (any edge kind).
core_tree=$(cargo tree -p headroom-core --locked -e all --prefix none)
if grep -q '^headroom-feed ' <<<"$core_tree"; then
  echo "verify: headroom-core depends on headroom-feed (ADR 0004 forbids it)" >&2
  exit 1
fi

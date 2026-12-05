#!/usr/bin/env bash
# The repository's verify command: formatting, clippy with warnings as errors, workspace tests, and
# the core-does-not-depend-on-feed check.
# CI runs exactly this on macOS, Windows and Linux.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
# ADR 0004: core must not depend on the Usage Feed crate (any edge kind).
core_tree=$(cargo tree -p headroom-core --locked -e all --prefix none)
if grep -q '^headroom-feed ' <<<"$core_tree"; then
  echo "verify: headroom-core depends on headroom-feed (ADR 0004 forbids it)" >&2
  exit 1
fi

#!/usr/bin/env bash
# The repository's verify command: formatting, clippy with warnings as errors, workspace tests, and
# the core-does-not-depend-on-feed check.
# CI runs exactly this on macOS, Windows and Linux.
# Locally it opens no window, no OS prompt and no keychain: the live keychain tests
# (crates/app/tests/keychain_live.rs, #[ignore]) run only in CI (CI=true) or with
# HEADROOM_KEYCHAIN_LIVE=1, and the e2e scripts run only in CI (scripts/e2e-env.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all --check
# Every end-to-end script launches the app through scripts/e2e-env.sh `isolated` (no owner logins).
# scripts/e2e-env.sh refuses to run outside CI unless HEADROOM_E2E_LOCAL=1 (AGENTS.md).
grep -q 'HEADROOM_E2E_LOCAL' scripts/e2e-env.sh || { echo "verify: scripts/e2e-env.sh lost its CI-only guard" >&2; exit 1; }
for f in scripts/e2e-*.sh; do
  case $f in scripts/e2e-env.sh | scripts/e2e-select.sh) continue ;; esac
  if ! grep -q '^source "$(dirname "$0")/e2e-env.sh"$' "$f" || ! grep -q 'isolated "' "$f"; then
    echo "verify: $f does not launch the app through scripts/e2e-env.sh isolated" >&2
    exit 1
  fi
done
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
# The live keychain tests write the OS keychain (macOS may show a keychain prompt): CI or opt-in only.
if [ "${CI:-}" = true ] || [ "${HEADROOM_KEYCHAIN_LIVE:-}" = 1 ]; then
  cargo test -p headroom --test keychain_live --locked -- --ignored
fi
# ADR 0004: core must not depend on the Usage Feed crate (any edge kind).
core_tree=$(cargo tree -p headroom-core --locked -e all --prefix none)
if grep -q '^headroom-feed ' <<<"$core_tree"; then
  echo "verify: headroom-core depends on headroom-feed (ADR 0004 forbids it)" >&2
  exit 1
fi

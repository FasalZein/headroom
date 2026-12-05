#!/usr/bin/env bash
# The repository's verify command: formatting, clippy with warnings as errors, workspace tests.
# CI runs exactly this on macOS, Windows and Linux.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked

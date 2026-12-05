# Headroom: agent notes

Spec: docs/spec.md. Terms: GLOSSARY.md. Decisions: docs/adr/. Build rules: ~/.pi/agent/skills/build-rules/SKILL.md.

## Verify command

```sh
scripts/verify.sh
```

It runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and
`cargo test --workspace --locked`. CI (.github/workflows/ci.yml) runs it on macos-latest, windows-latest and
ubuntu-latest for every push and pull request.

## Layout

- `crates/core` (headroom-core): domain model, Provider trait, usage report (`Percent`, `UsageWindow`), Snapshot,
  `Secret`, the injected HTTP transport and the recorded-response test transport (`RecordedTransport`, logs every
  request URL).
- `crates/providers` (headroom-providers): one module per Provider (Codex so far) and the direct ureq + rustls
  transport. Feature `test-endpoints` allows pointing endpoints at a local fake server; release builds never enable it.
- `crates/app` (binary `headroom`): the Rune tray app. Bundle id `io.github.fasalzein.headroom`.
- `scripts/herdr-codex-reference.mjs`: regenerates the herdr reference outputs (`*.herdr.json`) for the Codex
  differential test from herdr's usage-limits parser (needs a herdr checkout; last run against herdr 52f3fef).
- `scripts/e2e-macos.sh <out-dir>`: macOS end-to-end flow: fake server + fake login, clicks the tray icon through
  System Events, screenshots the popup (needs Accessibility and Screen Recording permission).

## Pinned versions

- Rust toolchain: 1.99.1 (rust-toolchain.toml), the same as the pinned Rune revision.
- Rune: git rev `a4221e7e3eada1a06d8eae755a554f3cb21d9329` of anomalyco/rune `dev`. Cargo does not inherit Rune's
  `[patch.crates-io]`: the root Cargo.toml repeats it at the same rev. Bump both together.
- hegeltest: `=0.54.3` (property tests, `use hegel::...`).
- HTTP: ureq 3 with rustls (no OpenSSL).

## Rules that bite

- Tokens of Detected Accounts are read and never refreshed; no request may go to a token endpoint for them.
- Never print or commit a token. `Secret` redacts itself in Debug/Display; keep tokens in it.
- Rune: there is no `App::tray` (README is wrong); use `rune::Tray::new`. `Tray::rect()` is None on Linux and
  stale until the status item is laid out; read it at click time.

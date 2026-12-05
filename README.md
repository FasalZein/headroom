# Headroom

A fast tray app for macOS, Windows and Linux that shows how much usage is left on each of your AI subscriptions (Claude, Codex/ChatGPT, Cursor, Copilot, Grok and more), when each limit resets, and when each subscription renews. Built with [Rune](https://github.com/anomalyco/rune).

Status: walking skeleton. The tray popup lists the Codex Account found from the Codex CLI's login
(`$CODEX_HOME/auth.json` or `~/.codex/auth.json`) with its Usage Windows. Specification: [docs/spec.md](docs/spec.md);
terms in `GLOSSARY.md`, decisions in `docs/adr/`.

```sh
cargo run -p headroom      # tray app
scripts/verify.sh          # fmt check, clippy -D warnings, workspace tests
```

On GNOME the tray icon needs a tray extension.

## Install on macOS

Download `Headroom-<version>-macos-universal.dmg` (or `.zip`) from the
[releases](https://github.com/FasalZein/headroom/releases) and check it against `SHA256SUMS`
(`shasum -a 256 -c SHA256SUMS --ignore-missing`). Drag Headroom.app to Applications. It runs in the menu bar
(no Dock icon) on macOS 12 or later, Apple silicon or Intel.

Release builds are not signed with a Developer ID or notarized yet, so macOS blocks the first launch
("Headroom can't be opened" or "is damaged"). To open it, either:

- clear the quarantine flag once: `xattr -dr com.apple.quarantine /Applications/Headroom.app`, then open it; or
- right-click (Control-click) Headroom.app in Finder, choose Open, and confirm Open in the dialog (on macOS 15
  and later: try to open it once, then System Settings → Privacy & Security → Open Anyway).

Build the app yourself with `scripts/bundle-macos.sh <out-dir>` (needs both Rust Darwin targets:
`rustup target add aarch64-apple-darwin x86_64-apple-darwin`).

License: MIT.

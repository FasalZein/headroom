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

License: MIT.

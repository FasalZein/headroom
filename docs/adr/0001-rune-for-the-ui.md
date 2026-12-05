# Rune for the UI

Headroom is built in Rust on Rune (anomalyco/rune), Anomaly's own GPU UI framework. Rune is still at version 0.0.1. We chose it over Tauri, Electron and native Swift because one Rust codebase gives a fast tray app on macOS, Windows and Linux with no web view. Rune has no native tray popover, no HTTP client and no packaging tools, so Headroom supplies these itself. Its macOS and Linux keychain code and its launch-at-login code are not tested live by the Rune authors, so Headroom's own tests must cover them.

## Consequences

- The tray popup is a borderless window placed using `Tray::rect()`. On Linux, which gives no tray position, it falls back to a screen corner.
- Packaging (.app/.dmg, .msi, AppImage, .tar.gz) is Headroom's own release pipeline, following Deadbolt's macOS steps.

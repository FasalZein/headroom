# Headroom: agent notes

## Never on the owner's screen

The owner works on this Mac while agents run. Nothing an agent runs here may open a window, take
the mouse or keyboard, capture the screen, show a dialog or prompt, or touch the owner's keychain.

Banned locally (run them in CI instead):

- any `scripts/e2e-*.sh` (scripts/e2e-env.sh refuses outside CI; `HEADROOM_E2E_LOCAL=1` only when the owner asks)
- `osascript` UI automation (System Events clicks, keystrokes, key codes), the `scripts/*.swift` click/key/drag/move helpers, any synthetic input
- `screencapture`, and starting the `headroom` app or a bundled Headroom.app
- tests that write the OS keychain: `crates/app/tests/keychain_live.rs` is `#[ignore]`d and runs only in CI or with `HEADROOM_KEYCHAIN_LIVE=1` (owner's request only)
- `sfltool` (dumpbtm asks for an admin password), `tccutil`, `security` writes, `open <url>`, the `*_sign_in` / `*_live` examples, `notify_probe`

`scripts/verify.sh` is safe locally: it opens no window, prompt or keychain.

CI path: `scripts/ci-e2e.sh <name> [glob]` pushes HEAD to `e2e/<name>`, waits for
.github/workflows/e2e.yml (macOS GUI runner, scripts one at a time; Linux tray on Xvfb) and downloads
screenshots and logs to `~/.pi/artifacts/headroom/ci-e2e/<name>/<run id>/`. Read the PNGs there.

Spec: docs/spec.md. Terms: GLOSSARY.md. Decisions: docs/adr/. Build rules: ~/.pi/agent/skills/build-rules/SKILL.md.

## Verify command

```sh
scripts/verify.sh
```

It runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`,
`cargo test --workspace --locked`, and a `cargo tree` check that headroom-core does not depend on headroom-feed. CI (.github/workflows/ci.yml) runs it on macos-latest, windows-latest and
ubuntu-latest for every push and pull request.

## Layout

- `crates/core` (headroom-core): domain model, Provider trait, usage report (`Percent`, `UsageWindow`), Snapshot,
  `Secret`, the injected HTTP transport and the recorded-response test transport (`RecordedTransport`, logs every
  request URL).
- `crates/providers` (headroom-providers): one module per Provider (Codex, Copilot, Cursor, Claude, Ollama, OpenRouter, Z.ai) and the direct ureq + rustls
  transport. `device_code`: the shared RFC 8628 device-code flow (`DeviceClient`, `sign_in`, `PollSchedule`,
  injected `Clock`); later Providers reuse it with their own endpoints. `api_key` holds what the API-key Providers share (bearer request,
  status mapping, field readers whose errors name the field, UTC daily/weekly/monthly periods via chrono). `HttpRequest::post_form` sends form bodies. `oauth`: the shared browser OAuth flow (PKCE S256,
  loopback on 127.0.0.1, code exchange, refresh) and `claude_client()`.
- Copilot (`copilot.rs`): Provider account id is `<host>/<login>` (`github.com/octocat`, `octo.ghe.com/mona`);
  the usage read takes `api.<host>` from it. Detected sources in order: `~/.config/github-copilot/apps.json`, then
  `hosts.json`, then gh's `hosts.yml` active `user` per host with its `oauth_token` or the keychain item service
  `gh:<host>` account `<user>` (value `go-keyring-base64:<b64>`, read through `/usr/bin/security`, macOS only).
  Same id twice: first source wins. GitHub answers device-code errors with HTTP 200 + `error`. Bearer auth works on
  `copilot_internal/user` (checked live 2026-12-05). Live checks: `cargo run -p headroom-providers --example
  copilot_live` (Detected Accounts + usage) and `--example copilot_sign_in [host]` (device code, stores nothing).
- `scripts/e2e-copilot-macos.sh <out-dir> [sign-in-wait-seconds]`: live Copilot popup screenshot; with a wait, a
  person runs tray menu → Add account: GitHub Copilot. Other Headroom builds may run at once (parallel workers):
  address the app as `first process whose unix id is <pid>` in System Events, never `process "headroom"`. Feature `test-endpoints` allows pointing endpoints at a local fake server; release builds never enable it.
- `crates/feed` (headroom-feed): the Usage Feed (ADR 0004). `Feed::from_snapshot` + atomic `write`. The schema and
  per-OS path are a contract with herdr: docs/usage-feed.md. A breaking change bumps `SCHEMA_VERSION` and that doc
  (with a Changelog line). Schema 2 (2026-12-06) removed `renewal_date`; herdr's reader must accept schema 1 and 2
  (it ignores `renewal_date`, so both read the same).
- `crates/app` (binary `headroom`): the Rune tray app. Bundle id `io.github.fasalzein.headroom`. Its small library
  (`src/lib.rs`) holds what integration tests reach: `keychain` (the `rune::credentials` secret-store backend,
  `system_store()`).
- Secret store: core `SecretStore` (one secret per `AccountKey`), `ChunkedStore` over an `EntryStore`,
  `MemoryEntries` for tests, `TokenRecord` (access, refresh, expiry, Provider account id) encodes to a `Secret`.
- `scripts/herdr-codex-reference.mjs`: regenerates the herdr reference outputs (`*.herdr.json`) for the Codex
  differential test from herdr's usage-limits parser (needs a herdr checkout; last run against herdr 52f3fef).
- `scripts/herdr-claude-reference.mjs`: herdr reference outputs for the Claude differential test
  (`crates/providers/tests/fixtures/claude/*.herdr.json`; last run against herdr 52f3fef).
- `crates/app/src/signed_in.rs`: the Claude browser sign-in (tray menu "Add account: Claude") and
  `reads`, which turns every Account signed in inside Headroom into a `refresh::SignedInRead`, the second
  Account Source of `refresh::round`: each read goes through the round's lifecycle (backoff, login broken, popup-open
  skip, joins), then
  `headroom_core::token_refresh::Refresher::current` (refresh 60 s before expiry, one gate per Account: a second
  caller waits and reads the record the first stored; the new record is written before it is used). Only a
  `SignedInAccount` (built from an AccountRecord with source SignedIn) reaches a token endpoint.
  Token endpoints: Claude `oauth::refresh`, Codex `codex_sign_in::refresh`, Grok `grok::refresh`, Cursor
  `CursorProvider::refresh` (POST api2.cursor.sh/oauth/token, JSON grant_type/client_id
  `KbZUR41cY7W6zRSdpSUJ7I7mLYBKOCmB`/refresh_token, from OpenUsage; `shouldLogout: true` is a refused refresh; a
  missing refresh_token keeps the old one), Amp `AmpProvider::refresh` (form POST to WorkOS
  authapi.ampcode.com/user_management/authenticate, grant_type refresh_token + the CLI client id; not run live).
  `signed_in::refresh_failure`: a refresh with no answer or a 5xx is `Network` (read again next round), 429 backs off,
  a 2xx that fails to parse is `UnexpectedResponse`, anything else (400 invalid_grant, 401/403, a refused 2xx:
  `shouldLogout: true` or an `error` field) is a broken login.
- Codex in-app sign-in (ticket #12, tray menu "Add account: Codex"): `providers/src/codex_sign_in.rs` + `app/src/codex_signed_in.rs`.
  Client `app_EMoamEEZ73f0CkXaXp7hrann`, redirect `http://localhost:1455/auth/callback` (fixed port: OpenAI accepts no
  other), token endpoint form-encoded. Port 1455 taken (a running Codex CLI login) → OpenAI's device flow, which is not
  RFC 8628: JSON `deviceauth/usercode` and `deviceauth/token`, 403/404 = pending, approval returns
  `authorization_code` + `code_verifier` exchanged with redirect `https://auth.openai.com/deviceauth/callback`
  (from OpenUsage 98d8243 BrowserProviderLogins.swift; not yet run live). Account id `codex:<chatgpt_account_id>` from
  the access token claim `https://api.openai.com/auth`, the same value as auth.json `tokens.account_id`, so the
  Detected Account of the same login merges (`Snapshot::put_signed_in`). OpenAI rotates refresh tokens: refreshes run
  through `token_refresh::Refresher` (one gate per Account, record re-read inside it). Reset Credit count = wham/usage
  `rate_limit_reset_credits.available_count` (herdr `codexCountOf`).
- Launch at login (`crates/app/src/login_item.rs`): the Settings switch follows `rune::login_item_status()`, not the
  stored setting. macOS `SMAppService.mainAppService` reports `notFound` for a bundle never registered (also ad-hoc
  signed, outside /Applications; register then works), so `NotFound` reads as off. Errors show as sentences.
  `scripts/e2e-login-item-macos.sh <out-dir>` needs passwordless sudo for `sfltool dumpbtm` (CI only).
- `scripts/e2e-feed-macos.sh <out-dir>`: macOS end-to-end flow for the Usage Feed: polls the feed file in a tight
  loop while the popup is opened repeatedly, checks mode 0600, screenshots the popup, copies the feed.
- Proxy Hub (ticket #17, `crates/core/src/proxy_hub.rs`): `HubUrl` (loopback only: localhost, 127/8, [::1]; no path),
  `list_accounts` (GET /v0/management/auth-files; one `HubAccount` per claude/codex/xai file, disabled ones
  included, other providers skipped), `HubTransport` (wraps a Provider module's request into POST
  /v0/management/api-call; relays only bearer `$TOKEN$`, refuses a real token or a cookie), `round` (reads each
  enabled hub Account through `refresh::read_account`, the same lifecycle as Detected Accounts), `merge` (same id or
  same Provider + e-mail label: signed in > hub > detected), `connect` (the settings API: lists once, then key →
  keychain entry `proxy_hub`, URL → table `proxy_hub` (migration 4), Accounts → `accounts`; `connect_then` + `save`
  let the Settings window run the hub request and keychain write on a worker and take the store lock only to save). Hub Account id
  `<provider>:<chatgpt_account_id | email | proxy-hub/<auth_index>>`. A refused management key turns every known hub
  Account into login broken. `AccountStatus::Disabled` (feed status `disabled`) is a disabled auth file.
  App: `crates/app/src/hub.rs` `reads` is the round's last source (`round`'s `more`); its merge runs under the
  round's build lock with each hub Account's latest reading. Live read-only check:
  `HEADROOM_HUB_KEY_FILE=<key file> cargo run -p headroom-providers --example proxy_hub_live` (2026-12-06 against the
  owner's CLIProxyAPI 127.0.0.1:8317: Claude, Codex and xAI read OK). CLIProxyAPI auth-files carry `id_token.chatgpt_account_id`
  for Codex (same as a Detected Codex id), only `email` for Claude and xAI.
- `scripts/e2e-proxy-hub-macos.sh <out-dir>` + `scripts/fake-cliproxy-server.py <port> <dir>`: Proxy Hub flow against a
  fake CLIProxyAPI on port 8327 (test-endpoints build connects it at launch from `HEADROOM_TEST_PROXY_HUB_URL`/`_KEY`
  with `RUNE_CREDENTIALS=memory`); screenshots connected and key-refused states.
- `crates/core/src/store.rs`: the local state store (rusqlite, bundled SQLite). Schema version is `PRAGMA user_version`;
  `MIGRATIONS[i]` takes version i to i+1. Never edit a released migration, append one. Path:
  `<AppDirs data dir>/state.sqlite3`. `Store::open_at(path, version)` exists only for migration tests.
- `scripts/e2e-restart-macos.sh <out-dir>`: restart flow for the state store: run 1 stores a read, run 2 starts against a
  fake server delayed 10s and screenshots the stored Snapshot, then the new reading; dumps rows with `sqlite3`.
- API-key sign-in: core `sign_in_with_api_key(&dyn ApiKeyProvider, key, http, &dyn SecretStore, &Store, now)` reads
  usage once (`ApiKeyProvider::read_with_key`), stores `TokenRecord { access_token: key }` under
  `AccountKey::for_account`, adds the Account (`add_account_if_new`, source SignedIn). 401/403 → `SignInError::KeyRefused`
  (message starts `<Provider>: the API key was refused`); nothing is stored on any error.
- Balances: `UsageReport.balances` (`#[serde(default)]`, so older stored Snapshots decode) holds money with no span of
  time (spec open question 4). `Allowance::classify` turns a used/limit pair into a Usage Window when it has a `Span`,
  else a `Balance`. The Usage Feed does not carry balances yet (adding them changes docs/usage-feed.md).
- `crates/providers/examples/live_api_key.rs`: live sign-in check, `HEADROOM_LIVE_KEY=… cargo run -p headroom-providers
  --example live_api_key -- <ollama|openrouter|zai>`; prints the report, never the key, label redacted.
- `scripts/e2e-openrouter-macos.sh <out-dir>`: OpenRouter Detected Account from OPENROUTER_API_KEY against a fake
  server (`HEADROOM_OPENROUTER_BASE_URL`, test-endpoints build); screenshots set and unset, checks the feed.
- `crates/core/src/refresh.rs`: the refresh scheduler. `Lifecycle` (idle, reading, backing off until, login broken,
  unexpected response) is the one state type and `step` the one transition function; `Engine::apply` is the only write
  path. `round` reads Detected Accounts, then signed-in ones (`SignedInRead`; a Detected Account with a signed-in
  Account's id is not read), then `more` (the Proxy Hub), each outside the engine lock, so overlapping rounds
  (launch, popup open, Refresh now) join a read in flight instead of sending a second one. After every read it numbers
  the round and builds the Snapshot from `Engine.latest` under one lock; a skipped Account never writes `latest`.
  So a published reading never goes back to an older one (property `overlapping_rounds_never_publish_an_older_reading`).
  A read that panics finishes as an unexpected response (`catch_unwind`), never stuck in Reading. `tightest` is the tray's Usage Window selection.
- App module map (crates/app/src; split 2026-12-06, behaviour unchanged). Items moved out of a parent file keep
  their names; the parent glob-imports each child, so `crate::x` / `view::x` paths still resolve:
  - `main.rs`: wiring only: `Popup` state, `Ctx`/`ctx()`, `init`, `poll`, `main`, `PopupFocus`, `settings_changed`.
    `add_account.rs`: tray/popup sign-in flows (`sign_in`, Claude, Codex, Cursor, Copilot, Devin), `sign_in_api_key`,
    `sign_in_line`. `round.rs`: Provider clients (`codex()`, `claude()`, …), `start_round`, `publish`, feed write,
    `spend_hooks`. `tray.rs`: `build_tray` (one item), `tray_title`, the icon (macOS: blank; Windows: `percent_pixels` digits). `windows.rs`: popup and
    Dashboard view fns, `model_of`, view settings (`load_view_settings`, `in_user_order`, `appearance`), `open_popup`,
    `open_dashboard`, `open_settings`, `open_add_account`.
  - `settings.rs` (State, open/refresh, tabs, shared controls) + `settings/accounts.rs` (list, row, editors, reorder),
    `settings/add_sheet.rs` (Add account sheet, Proxy Hub connect), `settings/alerts.rs`, `settings/general.rs`.
  - `dashboard.rs` (Input, Actions, rail model, `window`) + `dashboard/header.rs`, `table.rs`, `rail.rs`, `lanes.rs`,
    `drawer.rs` (burn chart, projection).
  - `interact.rs` (library, `headroom::interact`): what popup and Dashboard share for OpenUsage parity: `Toggle` +
    `apply`/`toggle_saved` (reset/amount flips, Privacy Mode, Default Tab, Unify; persisted in DisplayPrefs),
    `shown_name`/`card_name` (Privacy Mode redaction: a manual switch, owner decision), and the right-click menu
    builders `provider_menu`/`account_menu`/`limit_menu` with `popup_menu` + `picked` (index ids).
  - `view.rs` (popup model types, tests) + `view/model.rs` (pure `model()` and Snapshot filters), `view/popup.rs`
    (popup elements), `view/credit.rs` (`credit_el`, popup + Dashboard drawer), `view/shared.rs` (what popup and
    Dashboard share: `press`/`press_id`/`close_after`, `button_primary`, `add_account_button`, the first-fetch,
    no-accounts, no-windows and all-under copy).
- App wiring (crates/app/src/main.rs; `publish` in round.rs, trays in tray.rs): one `Ctx` static (app handle, store, engine, tray). The interval timer is
  `AppSpec::poll` + `Tx::wake_after`; `AppHandle::wake()` before `app.run()` makes the first poll run (the launch
  read). One tray item, built once at launch; its title is the Pinned Accounts' percentages (`accounts.pin`,
  migration 9, `Store::pinned_accounts` / `set_pinned`, max `MAX_PINNED` = 3), else the tightest across shown
  Accounts (`tray::tray_title`, Hegel property). `Popup.pinned` is loaded at launch and in `publish`;
  `settings_changed()` reloads it and redraws the title at once (Settings chips, popup header menu
  `windows::pin_account`) and applies the refresh interval (no restart). After each publish the tray title
  are redrawn again 1 s after the next Window Reset (`refresh::next_reset_after`, `Popup.title_due`, a poll wake),
  as the tightest window changes then with no new read. `scripts/e2e-tray-items-macos.sh <out-dir>` checks both
  (log lines `tray item shown` / `tray title …`; menu-bar screenshots can catch another run's item, or miss ours
  behind the notch). `scripts/e2e-tray-pins-macos.sh <out-dir>`: Codex + OpenRouter, nothing pinned → tightest;
  pins stored, relaunch → "<OpenRouter %>  55%", Settings General screenshot.
- Global shortcut (`crates/app/src/hotkey.rs`): Rune's own global shortcuts at the pinned rev
  (`AppHandle::register_shortcut`; Carbon hotkey on macOS, no Accessibility permission), registered at the first
  poll from `settings.popup_shortcut` (migration 10: NULL = platform default, '' = off, else Rune accelerator
  text). Settings → General uses rune-headless's `ShortcutRecorder`; a change registers the new chord before
  releasing the old one and saves only when the OS took it. `scripts/e2e-hotkey-macos.sh` posts ⌘⇧U to the HID
  stream (`scripts/hotkey.swift`) with Finder frontmost: CI only (refuses without CI=true).
- Notifications: core `notify` (one fn per rule; `Notifier::observe` → `Alert`s with a `LedgerKey`; `notify_each`
  marks each in the store's notification ledger and posts it before marking the next), app `notices.rs` (rune-notify
  post after every published read; a click opens the popup with that Account first). At launch the Notifier is rebuilt
  from the latest usage_history sample per window (`Notifier::from_store`), not only the last Snapshot, so a restart
  after a failed read neither repeats nor loses an event. Ledger keys are stored, never rename (ids escaped `%`→`%25`,
  `|`→`%7C`): `threshold|<account>|<window>|<pct>|<reset unix time>` and `reset|<account>|<window>|<reset unix time>`
  (Near keys: an entry with the same prefix and a time ≤ 600 s away is the same event, `Store::mark_notified_near`;
  rows written by f1f4587 hold the reset rounded to 600 s and still match), `threshold|…|<pct>|d<length>:<n>` (no
  reset time but a length: cycle n = read time / length), `threshold|…|<pct>|at<read time>` (neither),
  `login|<account>|<last working read time>`
  (f1f4587 used the broken read's time). Window Reset fires on the first reading at or after the previous reading's
  reset time, whatever the percent; windows without a reset time get no Window Reset notice. Hidden Accounts get no
  notification of any kind (owner decision 2026-12-06). Renewal Dates were removed (owner decision 2026-12-06):
  migration 14 drops `renewal_dates`, `settings.renewal_lead_days` and the old `renewal-soon|`/`renewal-day|` ledger keys
  (test: crates/core/tests/store_files.rs on fixtures/state-v8-renewals.sql, a dump written by 710144c).
  Marking happens even when `post` returns false: a dev binary (not bundled) run on the real app data directory uses
  up real events, so always set RUNE_DIRS_ROOT. macOS e2e: `scripts/e2e-notify-macos.sh <out-dir>` (debug test-endpoints binary wrapped in
  a minimal ad-hoc-signed .app). On 2026-12-06 macOS reported permission `Denied` for io.github.fasalzein.headroom:
  posts reach UNUserNotificationCenter but no banner shows until the owner allows it in System Settings.
  Windows/Linux evidence: `gh workflow run notify-evidence.yml` (crates/app/examples/notify_probe.rs; Linux under
  dunst on Xvfb).
- Settings window (#22, #23): `crates/app/src/settings.rs` + `settings/` (one module per tab, the Add account sheet), its own Rune window opened with `rune::open_window`
  (key `settings`) from the tray menu Settings… or the popup's Settings button; one `AppHandle` kept in a static, so a
  second open shows the same window. Every change saves to the store at once and calls main.rs `settings_changed()`
  (interval, tray items, then a RefreshNow round so hidden Accounts, labels and thresholds reach the
  popup, tray, notifications and feed); `publish` calls `settings::refresh` so the list follows reads and sign-ins.
  The tray menu is Open Headroom · Settings… · Refresh now · Quit (the Add account items moved into the sheet).
  Validation: core `AlertThresholds` (1 ≤ warn < critical ≤ 100), Hegel properties in
  crates/core/tests/alerts_properties.rs. Hidden Accounts are left out of the Usage Feed too (publish filters first).
  Launch at login: `rune::set_login_item` (in-memory with `RUNE_LOGIN_ITEM=memory`; never run live yet).
  Test builds: `HEADROOM_TEST_SETTINGS=accounts|alerts|general|add` opens Settings at launch.
  Since 2026-12-06 (second pass): schema 6 (migration 6) adds `settings.appearance` (system|light|dark; `appearance()` in windows.rs
  applies it to popup, Dashboard and Settings; test builds' HEADROOM_APPEARANCE still overrides it) and
  `accounts.position` (drag order; `Store::accounts` returns position order, unordered ones last by id; the popup
  and Dashboard sort through `in_user_order`). Pinned Account chips (General) call `Store::set_pinned` (Full → "Unpin one
  first"). Sign-in progress lines go through add_account.rs
  `sign_in_line` to the popup and the sheet (device codes show in both). API-key sign-in uses core
  `sign_in_with_api_key_then`: read and keychain write without the store lock. Refresh choices 1, 2, 5, 15, 30 min.
  `scripts/e2e-settings-actions-macos.sh <out-dir>`: the whole action flow with store/feed/ledger checks
  (window-relative coordinates; the window has a 32 pt title bar; it moves the window to {40, 100}). Clicking a
  Sign in tile for a device-code Provider in a run starts a real device flow (nothing is stored unless approved).
  `scripts/e2e-settings-macos.sh <out-dir> [page…]`: each page light + dark from a seeded store.
  `scripts/settings-driver.sh` (sourced; `HR_PID`, `HR_OUT`) + `scripts/window-bounds.swift`: click/type/shot by
  window-relative points. Other workers' Headroom windows can sit over the default Settings position and take the
  clicks: move ours first (System Events `set position of window 1` of the pid's process). A click on a
  non-key window can be eaten as the focus click: click the title bar (600, 8) first. A real keychain write from an
  unsigned debug build can raise a SecurityAgent prompt that blocks the sign-in thread: use `RUNE_CREDENTIALS=memory`.
- `scripts/e2e-uifix-macos.sh <out-dir> [rename thresholds remove empty]`: UI review fixes end to end: Rename a
  Detected Account → Usage Feed + Dashboard label; Warn at 50 → Dashboard count and warn colour; Remove an API-key
  Account while its read is held back 15 s (inline delayed fake OpenRouter) → stays removed; no accounts → Add account
  opens the Settings sheet. Settings and Dashboard run in separate launches (the Dashboard covers Settings); with
  `RUNE_CREDENTIALS=memory` a restart loses API keys, so the remove step never restarts. `scripts/window-list.swift`
  lists a pid's windows with sizes (Settings 720 wide, Dashboard 1180). Levels, header counts and burn-chart lines
  follow Settings → Alerts (`Level::of(p, AlertThresholds)`); `view::as_stored` applies stored labels and drops
  signed-in Accounts no longer stored at every publish; `Store::record_read` never creates a signed-in row;
  Remove deletes the keychain entry through `Refresher::forget` (under the refresh gate) off the UI thread.
  `accounts.label_set` (migration 8): set by Rename; until then `record_read` updates a Detected or Proxy Hub
  label from each read. `publish` holds the store lock once from `record_read` through the notifications.
  `remove_account` also deletes the Account's notification ledger rows and keeps its `pending_spend` row (a
  request that may have reached the Provider; a sign-in again retries under the stored key, no double spend).
- The tray item on the main thread (`crates/app/src/ui_thread.rs`): `build_tray` takes a
  `UiThread`, which only `ui_thread::update` (inside `AppHandle::update`) and `UiThread::at_launch` (main thread
  before `App::run`, asserted) make; it is not `Send`. Building a tray from a worker (Remove's keychain thread,
  Proxy Hub Connect) logged "tray unavailable: macOS tray must be created on the main thread" and lost the item.
- `scripts/e2e-drawer-credit-macos.sh <out-dir>`: the Dashboard drawer's "Use reset credit" (the popup's panel,
  `view::credit_el` + `view::CreditActions`, same `reset_spend` worker and stored pending spend) against the fake
  Codex server: confirm panel, Escape cancels the panel, Escape again closes the drawer with the focus ring on the
  row (`Tx::focus(row key, true)`), Reset now spends once. Dashboard click points: 5-hour row (300, 332), Use reset
  credit (1100, 720), Reset now (1103, 776) in window points.
- `scripts/e2e-keyboard-macos.sh <out-dir>`: hover fill on a sheet tile, grip focus + Down/Up reorder (stored) and
  the focus ring. Rune at the pinned rev supports all of it: `Cx::focus_ring` (every focusable control; set by
  `hairline::focus_ring` in the popup, Dashboard and Settings views), `El::hover_fill`, `hover_group_pointer` +
  `group_color` (icon buttons muted → ink), `El::focusable` + `El::on_key`, `Tx::focus`. `scripts/region.py`
  counts blue or changed pixels in a window-point rectangle of a screenshot; `scripts/move.swift` moves the pointer.
- `Store::history_since(t)`: history samples at or after t, filtered in SQL (index `usage_history_at`); publish
  holds the store lock for that query alone and builds the Dashboard index after releasing it.
- `scripts/fake-codex-server.py <port> <dir>`: fake Codex usage endpoint driven by `<dir>/control.json` (status, used,
  retry_after, shape, reset_at) that logs every request to `<dir>/requests.log`.
- `scripts/e2e-scheduler-macos.sh <out-dir>`: scheduler flow (~12 min): six app instances in parallel (1-minute
  interval, Tightest limit / Pinned providers titles, 429 + Retry-After 600, 401 + Refresh now, popup opened 5 times,
  500 then a changed shape). Sets settings by writing the `settings` row with `sqlite3` after a first run.
- Hairline UI (docs/design.md), in the app library for the Dashboard (#24) to reuse: `headroom::hairline` (`Ink`
  colour roles light/dark, `ty` type roles, `space` steps, `Limit` + `limit_row`/`usage_bar` (the one limit row:
  label 88 · bar · % 34 · reset 70), `button_sm`, `hairline`, `skeleton`) and `headroom::limits` (pure: `Level`
  80/95 thresholds, `Pace`, `elapsed_share`, `countdown`, `reset_label`; Hegel properties in the module). The popup
  is `crates/app/src/view.rs` + `view/`: `model()` (pure, view/model.rs) then `popup()` (view/popup.rs). Figures use JetBrains Mono v2.304 (crates/app/fonts,
  OFL; `hairline::FONTS`, registered with `Tx::add_font` on the first poll; `Family::Named("JetBrains Mono")`).
  Provider marks are neutral monograms (`hairline::monogram`), no brand logos. `headroom::clock::uses_24h()`: macOS
  AppleICUForce24/12HourTime, else the AppleLocale region (`rg=` override first). The popup's Sign in runs the tray
  menu's sign-in (`add_account.rs` `sign_in`). Test-endpoints builds take `HEADROOM_APPEARANCE=light|dark` (opaque popup).
- Refresh `Lifecycle::LoginBroken { since }` is set by `step` when the 401/403 read finishes (`Engine::login_broken_since`).
- `scripts/e2e-popup-macos.sh <out-dir> [state ...]`: designed popup states in light and dark against the fake Codex
  server (control.json `delay`, `primary_reset_in`), captured with `screencapture -l <window id>` (scripts/window-id.swift)
  so other windows cannot cover the popup; then Escape and outside-click (scripts/click.swift) close checks. A popup
  open reads again only when the last read is over 30 s old (`POPUP_FRESH_SECS`): reopening sooner shows the old values.
- Dashboard (#24, `crates/app/src/dashboard.rs` + `dashboard/`): a second window opened with Rune
  `AppHandle::open_shared_window(SharedWindowSpec)`; it shares the popup's state `Popup`, so every `app.update` (each
  published read) redraws it. It draws `view::model()` (the popup's model, without notification focus) plus
  `headroom::metrics` (by_status, ranked, next_resets; Hegel properties). The month calendar (#26) was removed with
  Renewal Dates (owner decision 2026-12-06). A second window needs `.chrome(rune::Chrome { full_size_content: false, .. })`, else its content draws
  under the traffic lights. Opened from the popup's Dashboard button and the tray menu's Open Dashboard (`open_dashboard`,
  one window: a second open focuses it). Test-endpoints builds open it at launch with `HEADROOM_OPEN_DASHBOARD=1`.
  History charts (#25): `headroom::history` (daily_peaks, lane, project; Hegel properties); `publish` loads the last 8
  days of `Store::history()` into `Popup.history`; the open drawer is `Popup.dash_selected` (Account id, Usage Window
  index into the report's `windows`). The burn chart is dots and 1 pt rects placed with `.absolute` (no Rune `Shape`).
  The e2e's `row_click` computes row positions from the layout heights: change it with the Dashboard's layout.
- `scripts/e2e-dashboard-macos.sh <out-dir> [state ...]` (MODES="light dark"): Dashboard states against the fake Codex
  server. System Events cannot press Rune buttons by name: it clicks by window position (`scripts/click.swift`). On
  2026-12-06 the opaque test popup with `HEADROOM_APPEARANCE=dark` on a dark system stayed at NSWindow alpha 0 (CGWindow
  list: on-screen nil, alpha 0) and could not be clicked or captured; light and the real vibrancy popup showed. Tray
  item clicks also opened nothing at times while other runs shared the menu bar, and a posted Control-click did not open
  the Rune tray menu. Hence the launch hook.
- Reset Credit spend (ticket #27): core `spend` (`Spend` listing/armed/spending/done/refused/failed/held/unavailable,
  `step` the one transition function). A `Pending` {key, kind, credit, org} per Account lives in state-store table
  `pending_spend` (migration 5, schema version 5), written before the request (`Effect::Send`) and deleted only on a
  *settled* answer (`Effect::Clear`). Settled matches herdr 52f3fef lib/resets.js answerOutcome `settled` (and
  lib/spend.js finishSpend, which keeps the held key otherwise): a 2xx whose body maps to a final result, i.e.
  `Answer::Done` (reset, already_used, already_redeemed) or `Answer::Refused` (any other 2xx result or code). Everything
  else is `Answer::Unsettled` and keeps the key: no answer, timeout, 429, 5xx, 401/403 (panel: "sign in again, then Try
  again"), any other non-2xx whatever its body says (400 cooldown, 408, 409, 4xx reset_unconfirmed), and a 2xx with an
  unknown body or reset_unconfirmed/stamp_indeterminate. The differential test asserts Headroom's clear decision equals
  herdr's `settled` for 336 status × body cases. Cancel on Failed keeps the key (`Held`: "a previous reset may have gone
  through", Try again only, no Use credit); launch restores it. Hegel property `never_a_second_key_while_a_spend_is_unsettled`
  keeps its own oracle (what the fake Provider applied and which settled answers it delivered; never the code's Clear);
  mutants it catches are listed in ~/.pi/artifacts/headroom/t27c/mutants-property.txt. Expanding "N reset credits ▸" lists the
  credits (GET, reads only) one row each (kind, expiry, Use; `Spend::Armed.selected` None = list only, Some = that row's
  confirm step): Claude one row per reset left on a grant usable now and not paused (herdr claudeKind: session = 5-hour,
  weekly, fable, full; the spend names that grant_id), Codex one row per available credit, kind full (its credit_id).
  The collapsed count is the read's count, which also counts paused / not-usable-now Claude grants. Providers `spend`:
  Claude GET profile `organization.uuid` + usage cedar_ember → POST /api/organizations/{org}/reset_rate_limits {program:
  cedar_ember, grant_id, request_id}; Codex GET wham/rate-limit-reset-credits → POST …/consume {credit_id,
  redeem_request_id}. Differential reference: `node scripts/herdr-spend-reference.mjs` →
  crates/providers/tests/fixtures/spend/herdr.json (requests, outcomes with `settled`, credit and per-kind grant choice).
  Differs from herdr on purpose: Headroom omits an empty ChatGPT-Account-Id header and sends its own User-Agent. App:
  `crates/app/src/reset_spend.rs` (panel state, worker thread, `resolve`: signed in > Proxy Hub > Detected; a broken hub
  setting only matters to hub Accounts; round.rs `spend_hooks` copies store rows and reads the hub key from the keychain
  after the store lock is dropped, never holding it across a network call or keychain read). Escape cancels the newest
  open panel among the Accounts on screen before it closes the popup. Never run a spend against a real endpoint in tests.
- `scripts/e2e-reset-credit-macos.sh <out-dir>`: Reset Credit flow against the fake Codex server (`credits`, `consume`
  in control.json: ok, refuse, fail = 503, unauth = 401, delay:<s>; spends.log) and `scripts/fake-claude-server.py` (two grant kinds; picks the weekly chip). Rune exposes no
  Accessibility tree to System Events, so buttons are found in a window capture (`scripts/find-button.py`: use, cancel,
  primary, ok, chipN) and clicked with click.swift at `window-id.swift --origin` + offset; it compiles its own copies of
  both (other runs overwrite `$TMPDIR/hr-*`). `HEADROOM_TEST_KEEP_POPUP=1` (test-endpoints) keeps the popup open when
  another run takes focus. `CODEX_MODES=` runs only the Claude part.
- `scripts/e2e-macos.sh <out-dir>`: macOS end-to-end flow: fake server + fake login, clicks the tray icon through
  System Events, screenshots the popup (needs Accessibility and Screen Recording permission).

- In-app updates (ADR 0005): core `update` (Version with SemVer precedence, GitHub release list parse, `newest`,
  `offer` with `Blocker`, `check`/`download`/`verify`, `UpdateState` + `step`), store `update_prefs`
  (migration 11), app `updates.rs` (one static state, `send` the only write path, effects on worker threads, per-OS
  install) and `view/update.rs` (the row in the popup footer and Settings → General). `RELEASE_PUBLIC_KEY` is a
  PLACEHOLDER until the owner makes the key pair: Install is never offered then. Test fixtures
  (`crates/core/tests/fixtures/update`) are signed with a throwaway test key whose secret was deleted; to change
  them, make a new test key with `nix run nixpkgs#minisign -- -G -W` and re-sign. Test builds:
  `HEADROOM_TEST_RELEASES_URL` (fake release list; also counts as a macOS app install) and
  `HEADROOM_TEST_UPDATE_PUBKEY`. Tests never fetch from GitHub.

## Kit

`crates/app/src/kit/` (in the library, `headroom::kit`) is the Hairline control layer on Rune. Colours only from
`hairline::Ink`, type from `hairline::ty`. Every control takes a `Look` (Rest, Hover, Pressed, Focus, Disabled): live
views pass `Look::Rest` and get hover/press from Rune's state fills (`hover_fill`, `press_fill`) and focus from
`hairline::focus_ring`; the gallery forces each `Look` to paint states side by side.

| Kit | Design (docs/design.md) | rune-kit counterpart (not used directly: it reads rune-kit's own `Kit` palette) |
|---|---|---|
| `button` Primary/Default/Ghost × Regular/Small | Buttons | controls/actions `Button` |
| `icon_button` (26 pt, `UiIcon`) | Icon buttons | `IconButton` |
| `chip` (pinned: `sel` + `fill` edge) | chip | containers/badge |
| `segmented` | segmented | controls/segmented |
| `switch` 34 × 20 | switch | controls/switch |
| `stepper` | stepper | controls/number_field |
| `field_shell` / `text_field` | fields | controls/text_input |
| `select` trigger + `menu` panel (also the More/context menu look) | Select, More menu | overlays/select, popup_menu |
| `tooltip` bubble, `TOOLTIP_DELAY_MS` 400 | (OpenUsage tooltip) | overlays/hover_card |
| `badge`, `section_header`, `tab_item` (84 × 48 icon over label) | badge, Settings toolbar | containers/badge, shell/tab_strip |
| `hairline::limit_row` | Usage bar / limit row | chart |

Icons: `UiIcon::vector` returns a `rune::Icon`: `rune_kit::glyphs` (workspace dep `rune-kit`, same rev,
`default-features = false`) where one exists (close, plus, minus, check, chevron, warning, info, arrow), else Lucide SVGs
vendored in `assets/icons/` (ISC, NOTICE; stroke 2.25 on 24 = 1.5 px at 16 pt). No text glyphs (◉ ↻ ⋯) as icons.
Provider marks: `kit::provider_badge(ProviderId, size, ink.ink)` draws Simple Icons logos (CC0, `assets/providers/NOTICE`,
nominative use) as `rune::Icon` vectors in the given colour; each file carries `fill="currentColor"` (test
`crates/app/tests/kit_marks.rs`), and a Provider without a Simple Icon gets a monogram (`kit::mark` is exhaustive, so a new
Provider must choose). Settings offscreen: `scripts/snap-settings.sh <out> [accounts alerts general add]` (test-endpoints
build, `HEADROOM_SNAP_SETTINGS=<page>` seeds a temp store and renders through Rune `--snap`; no title bar, headless ignores
`fit_content_height` so the script trims the empty bottom). Tooltips: `El::help` + `kit::TOOLTIP_DELAY_SECS` (400 ms); the
bubble look is `kit::tooltip_look`, installed by `hairline::focus_ring`; CI proof `scripts/e2e-tooltip-macos.sh`.
Popup offscreen: `scripts/snap-popup.sh <out> [default flipped privacy]` (test-endpoints build, `HEADROOM_SNAP_POPUP=<state>`,
`windows::snap_popup`: a fixed Snapshot under each display-preference state, light + dark). Gallery, offscreen with no window: `cargo run -p headroom --example kit_gallery -- --snap
<png> --size 1240x1240` (Rune headless `--snap` renders the view to PNG; also usable for any view in CI or a busy Mac).

## Icon

- Masters in `assets/icon/` (concept "Tide", docs/design.md "App icon": the body is the tank, lit liquid to 65%,
  dark glass above it is the headroom; accent hue 251): `headroom.svg` (1024 canvas, 824 continuous-corner body at
  100,100, 64 px and up), `headroom-small.svg` (16-32 px: thicker surface line and rim), `tray.svg` (@2x, 36 px) and
  `tray-1x.svg` (@1x, 18 px, drawn on the pixel grid): the tray glyph, the T1 meter, a macOS template image
  (black + alpha).
- `scripts/icon-render.sh` (macOS; resvg, ImageMagick 7 `magick`, iconutil; a missing resvg or magick runs through
  `nix run nixpkgs#...`) regenerates the committed rasters: `Headroom.icns` (16-512 @1x and @2x), `headroom.ico`
  (16, 24, 32, 48, 64, 256), `headroom-256.png` / `headroom-512.png` (Linux), `tray-18.png` / `tray-36.png`.
  Change an SVG, run it, commit the SVG with its rasters. CI and the packaging scripts never rasterise.
- Uses: `scripts/bundle-macos.sh` copies the .icns; `crates/app/wix/main.wxs` gives the .ico to the Start menu
  shortcut and the Apps list (`ARPPRODUCTICON`); `scripts/package-linux.sh` ships the PNGs; `tray.rs` `tray_icon`
  embeds the tray PNGs (`include_bytes!`, 18 pt). Not done yet: an icon resource inside headroom.exe (the build has
  no resource step) and window icons on Windows/Linux (`rune::set_app_icon`). The tray glyph is black on every
  OS; only macOS tints a template image, so on a dark Windows taskbar or Linux panel it shows dark.

## Release

- `.github/workflows/release.yml`: tag `v<version>` publishes a GitHub release; a manual dispatch
  (`gh workflow run release.yml`) builds and checks only, files stay as workflow artifacts. The tag must be
  `v<workspace version>` or `v<workspace version>-<suffix>` (published as a pre-release).
- Jobs: `plan` (version) → `build-<os>` uploads artifact `dist-<os>` (files + its own SHA256SUMS, no secrets) →
  optional `sign-<os>` uploads `signed-<os>` with the same file names → `publish` takes `signed-<os>` over
  `dist-<os>`, verifies every SHA256SUMS and uploads all files plus one combined SHA256SUMS. A Windows or Linux
  release job only has to upload `dist-windows` / `dist-linux` and be added to `publish.needs`.
- macOS: `scripts/bundle-macos.sh <out-dir>` (universal Headroom.app, Info.plist with LSUIElement, minimum
  macOS 12.0, the committed `assets/icon/Headroom.icns`, ad-hoc codesign, verify, `--version` self-check);
  `scripts/package-macos.sh <app> <version> <dist>` makes `Headroom-<v>-macos-universal.{zip,dmg}` + SHA256SUMS.
- Windows: job `build-windows` builds `headroom.exe` with a static C runtime (`+crt-static`, no VC++ redistributable),
  `scripts/install-wix.sh <dir>` installs cargo-wix 0.3.9 and WiX 3.14 (sha256-pinned) and prints the WiX bin dir
  (`WIX_BIN`), `scripts/package-windows.sh <exe> <version> <dist>` makes `Headroom-<v>-windows-x64.msi` + SHA256SUMS
  from `crates/app/wix/main.wxs`. The .msi is per-user by default (ALLUSERS=2 + MSIINSTALLPERUSER=1, no UAC):
  `%LOCALAPPDATA%\Programs\Headroom\headroom.exe` and an advertised Start menu shortcut; `ALLUSERS=1` installs to
  Program Files. Keep its UpgradeCode. The job installs it with `msiexec /qn`, runs `--version`, uninstalls and checks
  nothing is left. Release builds on Windows are GUI-subsystem (main.rs `windows_subsystem`).
- Signing is off unless repository variable `HEADROOM_MACOS_SIGNING` is `true`; that one variable switches on
  `sign-macos` and `sign-windows` (Authenticode via signtool, re-packages the .msi around the signed .exe). Secrets
  are listed at the top of release.yml. Neither has ever run: the first signed release is its first test.
- Linux: job `build-linux` (matrix: x64 on ubuntu-24.04, arm64 on ubuntu-24.04-arm) builds in the pinned
  manylinux_2_28 image (glibc 2.28); arm64 links with rust-lld (`-fuse-ld=lld` through the toolchain's `gcc-ld`),
  as rustc does by default on x86_64, because GNU ld keeps libxkbcommon.so.0 NEEDED where LLD's --as-needed drops
  it. Then `scripts/package-linux.sh <binary> <version> <x64|arm64> <dist>` makes
  `Headroom-<v>-linux-<arch>.{AppImage,tar.gz}` + SHA256SUMS (headroom.desktop, `assets/icon/headroom-256.png`,
  plus the 512 px one in the AppImage's hicolor theme; appimagetool 1.9.1 and type2 runtime 20251108,
  pinned by sha256 in release.yml). The Check step fails the job when the binary NEEDs anything beyond glibc and
  libgcc_s or a glibc symbol newer than 2.28, and runs `--version` from the .tar.gz and the AppImage
  (`APPIMAGE_EXTRACT_AND_RUN=1`, no FUSE) in almalinux:8-minimal with no display. Artifacts `dist-linux-<arch>`.
- Linux tray end-to-end: job `e2e-tray-linux` (both arches, not a publish gate) runs `scripts/e2e-tray-linux.sh
  <AppImage> <out>`: Xvfb, openbox, a private session bus and `scripts/sni-host.py` (a minimal StatusNotifierWatcher
  and host drawn with Tk); it checks the registered item over D-Bus, clicks it, checks the popup at the top-right
  corner and uploads screenshots and logs as `e2e-tray-linux-<arch>`.
- Linux signing (detached GPG `.asc`, job `sign-linux`) is off unless `HEADROOM_LINUX_SIGNING` is `true`; it has
  never run.
- Signing is off unless repository variable `HEADROOM_MACOS_SIGNING` is `true`; that one variable switches on
  `sign-macos` and `sign-windows` (Authenticode via signtool, re-packages the .msi around the signed .exe). Secrets
  are listed at the top of release.yml. Neither has ever run: the first signed release is its first test.
- `headroom --version` prints `headroom <version>` and exits before any tray or window: the release self-check.

## Pinned versions

- Rust toolchain: 1.99.1 (rust-toolchain.toml), the same as the pinned Rune revision.
- Rune: git rev `a4221e7e3eada1a06d8eae755a554f3cb21d9329` of anomalyco/rune `dev`. Cargo does not inherit Rune's
  `[patch.crates-io]`: the root Cargo.toml repeats it at the same rev. Bump both together.
- hegeltest: `=0.54.3` (property tests, `use hegel::...`).
- HTTP: ureq 3 with rustls (no OpenSSL).

## Rules that bite

- Claude (verified live 2026-12-05): /api/oauth/usage answers `limits[]` (`kind`, integer `percent`,
  `percent_precise`, `resets_at` RFC 3339, `scope.model.display_name`); Headroom uses `percent`, as claude.ai and
  herdr show. `cedar_ember` grants are reported only to a recent `User-Agent: claude-cli/<ver>`
  (2.1.0 → `ineligible_reason: "cli_version"`); bump `USER_AGENT` in claude.rs when that returns.
  Plan name: profile `organization.plan_display_name` (owner: "Ultra"). OAuth client id
  9d1c250a-e61b-44d9-88ed-5944d1962f5e (= profile `application.uuid` "Claude Code"), token URL
  https://platform.claude.com/v1/oauth/token (from the Claude Code 2.1.332 binary).
- The Claude Keychain item is read with `/usr/bin/security find-generic-password -s "Claude Code-credentials" -w`
  (macOS only; exit 44 = no item). Only when CLAUDE_CONFIG_DIR is unset: other profiles use another item name.

- Tokens of Detected Accounts are read and never refreshed; no request may go to a token endpoint for them.
- Accounts signed in inside Headroom: token record in the keychain SecretStore under
  `AccountKey::for_account(<account id>)`, `AccountRecord` with source `SignedIn` in the state store; the app reads
  them in the same round as the Detected Accounts and does not read a Detected Account with the same id (in-app
  sign-in wins). Every Provider has a signed-in reader (`signed_in::read_one`). Amp, Muse Code and OpenCode sign in
  from the tray menu (`crates/app/src/device_sign_in.rs`, Account id `<key>:<provider account id>`). The Cursor sign-in saves its
  AccountRecord (`cursor:<user id>`) since 2026-12-06; a Cursor sign-in before that left a keychain entry only and
  needs a new sign-in to show.
- Never print or commit a token. `Secret` redacts itself in Debug/Display; keep tokens in it. `HttpRequest` and
  `HttpResponse` Debug show a body's length only (token requests and answers carry tokens).
- App data paths come from `rune::dirs::AppDirs::new(BUNDLE_ID)`. Set `RUNE_DIRS_ROOT=<tmp>` in any e2e run, or it
  writes the owner's real app data directory (the feed lands at `<root>/data/<bundle id>/usage-feed.json`).
- Account ids are `<ProviderId::key()>:<Provider account id or label>` (`AccountSnapshot.id`); the feed exposes them.
- The last Snapshot is stored as serde JSON of `Snapshot`; a change to the Snapshot types changes that stored form
  (JSON that no longer decodes makes `last_snapshot()` fail with `BadValue`; the app logs it and starts empty).
  `ProviderId::key()`/`from_key` and `AccountSource::key()` are stored strings: never rename one.
- The Usage Feed's JSON is checked against docs/usage-feed.md's example in crates/feed/tests/feed_contract.rs
  (it reads the doc's first json block); change the doc and the code together.
- serde_json needs feature `float_roundtrip` for an f64 to parse back bit-for-bit (found by the feed property test).
- Keychain layout: Rune keys a credential by service name alone (one item per service), so each entry has its own
  service `io.github.fasalzein.headroom/<account key>`, pieces of a secret over 2,560 B at `…/<key>#1`, `#2`, …; the
  first entry starts `HR1:<piece count>:<byte length>:<sha256 lower-case hex>:`, and a read whose pieces do not match
  that length and hash is `Corrupt` (an interrupted overwrite). The bytes (header, entry names, `+XX` escape,
  TokenRecord keys) are pinned in crates/core/tests/secret_store_format.rs: a failing pin there means stored tokens
  would be orphaned. The length+hash header replaced `HR1:<n>:` on 2026-12-05 before any signed-in token was ever
  stored, so no migration exists or is needed. Get an Account's key with `AccountKey::for_account(&AccountId)` (escapes
  bytes outside `[A-Za-z0-9._-@:]` as `+XX`, injective; ids over ~16 non-ASCII characters can exceed the 200-byte cap).
  about 2.0 KB (access token 1,726 B), Claude about 0.3 KB (evidence: ~/.pi/artifacts/headroom/ticket-3/).
- `cargo test` runs live keychain tests (crates/app/tests/keychain_live.rs) against the real OS store and its OS tool
  (security, cmdkey, secret-tool). Linux needs a D-Bus session with an unlocked Secret Service: CI runs verify inside
  `dbus-run-session` after `gnome-keyring-daemon --unlock` (see ci.yml); locally install gnome-keyring and
  libsecret-tools. `RUNE_CREDENTIALS=memory` or a headless Rune run swaps in an in-memory store; the live tests
  assert they got the persistent one.
- Cursor (Grok Build, `ProviderId::Cursor`, key `cursor`): cursor.com's banner reads "Cursor is now Grok Build"
  (checked 2026-12-05); OpenUsage labels it Grok Build since 98d8243. Detected Account sources: Cursor's
  `<config>/Cursor/User/globalStorage/state.vscdb` ItemTable `cursorAuth/accessToken`/`cachedEmail` (opened read-only),
  the Cursor CLI's macOS Keychain service `cursor-access-token` (read with /usr/bin/security; label from
  ~/.cursor/cli-config.json `authInfo.email`). The access token is a JWT whose `sub` is `auth0|<user id>`.
  GetCurrentPeriodUsage is a Connect POST with body `{}`; int64 fields arrive as strings. usage-summary needs the
  cookie `WorkosCursorSessionToken=<user id>%3A%3A<token>` (`HttpRequest::cookie`, a Secret). Recorded fixtures are
  shaped from OpenUsage v0.8, not a live account (the owner had no Cursor login on 2026-12-05).
- Grok (xAI) (`ProviderId::Grok`, key `grok`; not Grok Build, which is `cursor`): Detected Accounts from
  `$GROK_HOME/auth.json` else `~/.grok/auth.json` (object of `<issuer>::<client id>` entries, token in `key`; id = JWT
  `sub`, label = `email`), never refreshed. Sign-in: device code at auth.x.ai, client b1a00492-073a-47ea-816f-4c329264a828,
  scope `openid email offline_access grok-cli:access` (OpenUsage 98d8243); signed-in tokens refresh by form POST to
  auth.x.ai/oauth2/token 60 s before expiry (crates/app/src/grok_sign_in.rs). Usage: billing?format=credits with
  `X-XAI-Token-Auth: xai-grok-cli`; times are RFC 3339 with microseconds; an absent creditUsagePercent is 0 % (proto-JSON);
  HTTP 412 "No personal team" = no Usage Window. `scripts/herdr-grok-reference.mjs` regenerates the differential reference.
  Fixtures are shaped from OpenUsage tests, not a live answer: the only local xAI token (pi's grok-cli) got HTTP 401 on
  2026-12-06. Test builds: `HEADROOM_GROK_BILLING_URL`.
- Devin (`ProviderId::Devin`, key `devin`; endpoints and fields from OpenUsage 98d8243, no live Devin login on this Mac
  on 2026-12-06): Detected Account from the Devin CLI's `~/.local/share/devin/credentials.toml` (`windsurf_api_key`,
  optional `api_server_url`, used only when https), label "Devin CLI login" (the file names no user). Usage: Connect
  POST `<server>/exa.seat_management_pb.SeatManagementService/GetUserStatus` with the key in the JSON body
  (`metadata.apiKey`), not a header; shares arrive as *remaining* percent, int64 resets as strings, proto3 omits a
  zero share (a reset with no share = used up). Sign-in (tray "Add account: Devin", `crates/app/src/devin.rs`): PKCE
  at app.devin.ai/auth/cli/continue, redirect only `http://127.0.0.1:<port>/callback` (Devin refuses localhost),
  POST api.devin.ai/auth/cli/token `{code, code_verifier}` → `{token}`, stored as `devin-session-token$<token>`
  with no expiry or refresh, Account `devin:<email>[/<teamId>]`. `oauth::Loopback` is the shared redirect listener.
  test-endpoints: `HEADROOM_DEVIN_BASE_URL` (usage server), `HEADROOM_DEVIN_TOKEN_URL`.
- e2e scripts launch the app through `isolated <empty-home> [NAME=value…] <cmd>` from `scripts/e2e-env.sh` (sourced
  by every `scripts/e2e-*.sh`; verify.sh fails a script that does not): empty HOME (which also drops the macOS login
  keychain from `security`'s search list), CLAUDE_CONFIG_DIR/CODEX_HOME/GROK_HOME inside it, login variables unset,
  RUNE_CREDENTIALS=memory, RUNE_LOGIN_ITEM=memory, RUNE_DIRS_ROOT required. It execs: use it with `&` or in a
  subshell. The OpenCode live state runs only with HEADROOM_E2E_LIVE=1; the Copilot script no longer sees the
  owner's gh login (its live state needs the sign-in wait).
- e2e scripts: other workers' headroom e2e runs may be up at the same time; address the app through System Events by
  pid (`first process whose unix id is $app`), not by the name "headroom" (that clicked another run's tray item).
- Provider facts (checked live 2026-12-05 for OpenRouter; Ollama and Z.ai from OpenUsage v0.8 98d8243 + their 401 answers):
  Ollama usage is /api/balance (GET) and identity/plan /api/me (POST, keys `Email`/`Plan` capitalised); /api/usage
  is spend history only and is not read. OpenRouter /api/v1/credits answers 403 to a workspace-scoped management key
  (no balance then); limits reset per UTC day/week (Monday)/month. Z.ai answers HTTP 200 with `{"code":401,
  "success":false}` for a bad key, and `success:false` with "coding plan" in `msg` for a key without a plan (read as
  no Usage Windows). Z.ai reports no account identity: its Accounts are labelled `Z.ai key …<last 4>`.
- A Detected Account from an environment variable has `source` = `$NAME` (DetectedAccount.source is a PathBuf).
- Amp, Muse Code, OpenCode (ticket #15; endpoints and public clients from OpenUsage 98d8243): modules `amp`, `muse`,
  `opencode` with `device_client()` and `sign_in(http, clock, show)` → `device_account::SignedIn` (label + TokenRecord,
  `provider_account_id` always set). `DeviceClient.start_fields` carries OpenCode's `supports_org_scope=true`;
  `DeviceToken.org_id` its workspace. Account ids: Amp = JWT `sub` (token lives 5 min, WorkOS refresh rotates;
  `AmpProvider::refresh`), Muse = `user_email`, OpenCode = `<user id>:<org id>` (reads send `x-opencode-org-id`, the plan read
  `x-org-id`). Amp usage is the `amp usage` text (result.displayText): tier dollars are a Usage Window only when the line
  names `period A to B`, else a balance; individual credits are a balance. Muse's /muse-code/key answer carries the
  account's Model API key: errors never quote the body. OpenCode Detected Account: `opencode-go` entry (type `api`)
  of `$XDG_DATA_HOME|~/.local/share`/opencode/auth.json, label `OpenCode key …<last 4>`, no plan (a key cannot read
  /console/api/go/status). An idle Session answers `resetsAt = now + 5 h` (±2 s): shown with no reset. 403
  `EntitlementError` = no Go subscription (no windows). The owner's auth.json key answered 401 `api_key_expired` on
  2026-12-06. Only OpenCode is read by the app (detected); no tray menu sign-in or signed-in reader for the three yet.
  Live checks: `--example opencode_live`, `--example device_sign_in -- <amp|muse|opencode>` (stores nothing).
- `scripts/e2e-opencode-macos.sh <out-dir>`: OpenCode Detected Account in the running app, fake server
  (`HEADROOM_OPENCODE_BASE_URL`) and live against the owner's auth.json (linked into an empty HOME, read only).
- Settings schema 3 added `tray_mode` and `pinned_providers`; since schema 9 (Pinned Accounts, `accounts.pin`) nothing
  reads or writes them (the columns stay: never edit a released migration).
- Backoff is `min(max(Retry-After, 5 min × 2^(n−1)), 60 min)`: a Retry-After over 60 minutes is cut to 60 (spec's cap).
  Refresh now retries a broken login but not an Account backing off.
- Rune at the pinned rev, several live `Tray`s: each `Tray::new` creates its own `NSStatusItem` (tray/macos.rs,
  `statusItemWithLength`) or SNI item; give each a distinct `TraySpec` id. Seen running: the e2e pinned scenario showed two
  items side by side (2026-12-06).
- Rune tray light/dark before any window: on macOS the icon is a template image and `set_title` sets the
  `NSStatusBarButton` title, which AppKit recolours itself, so the tray needs no appearance event. Windows numbered
  icons (state colours) will need one; `Cx::system_dark()` exists only inside a window's view.
- Rune: there is no `App::tray` (README is wrong); use `rune::Tray::new`. `Tray::rect()` is None on Linux and
  stale until the status item is laid out; read it at click time.

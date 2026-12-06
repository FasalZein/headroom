# Headroom spec

Status: live. This file is the only authoritative copy of the Headroom specification. Delivery tickets are GitHub issues in FasalZein/headroom and link here. Terms follow GLOSSARY.md; decisions follow docs/adr/0001–0004.

## Problem Statement

I pay for several metered AI Subscriptions at once (Claude, Codex/ChatGPT, Cursor, GitHub Copilot, Grok and others), often with more than one Account per Provider. Each Provider puts its own Usage Windows on each Account (a 5-hour window, a weekly window, a model-scoped weekly window, monthly credits), and each one has its own Window Reset. To know whether I can keep working on an Account, or which Account to switch to, I have to open several web dashboards or CLIs, and none of them tells me about the others. I find out that I hit a limit when work stops. I don't notice when a login on one of my Accounts broke. Spending a Reset Credit means finding the right page at the right moment.

The existing tools don't cover this. OpenUsage is macOS only and no longer reads logins that are already on the machine. My herdr usage-limits mod lives inside herdr, covers three Providers, and depends on a running CLIProxyAPI.

## Solution

Headroom is a fast tray app for macOS, Windows and Linux, built in Rust on Rune. It asks each Provider for the usage of each Account directly and shows, in one place, how much of every Usage Window is left and when it resets.

- **Tray icon.** Always present: one tray item with no icon on macOS, only text (layout in docs/design.md): the percent used of each **Pinned Account** (its tightest Usage Window), in pin order, e.g. "67%  28%"; with no Pinned Account shown, the percent of the tightest Usage Window across all shown Accounts; "–" without a fresh reading. Up to 3 Accounts are pinned, in Settings → General or from the popup's account header menu; none are pinned by default. On macOS and Linux the percent is tray text; on Windows (no tray title) the first percent is drawn into the icon. Clicking the item, or the global shortcut (default ⌘⇧U on macOS, Ctrl+Shift+U on Windows, Ctrl+Alt+U on Linux; changed or cleared in Settings → General), opens the **tray popup**, a borderless window placed under the icon (Linux, which reports no tray position, uses a screen-corner fallback). The popup lists Accounts grouped by Provider with their Usage Windows, Window Reset times, Reset Credits and status, and refreshes when it opens.
- **Dashboard window.** Usage across all Providers and Accounts, history charts of Usage Window percentages over time, 7-day refill lanes of upcoming Window Resets, and system-wide metrics (Accounts by status, tightest windows, upcoming Window Resets, pace).
- **Settings window.** Accounts (add, sign in, remove or hide, Proxy Hub), notification thresholds, refresh interval, launch at login.
- **Account Sources.** An Account comes from an in-app sign-in (browser OAuth, device code or API key, as each Provider allows), from a login already on this machine (a Detected Account, whose token Headroom reads and never refreshes), or from a Proxy Hub (CLIProxyAPI management API).
- **Notifications** when a Usage Window passes 80% and 95% (adjustable), when a Usage Window resets, when an Account's login is broken, and (switched on in Settings → Alerts) when a Usage Window is Burning fast or is Use it or lose it.
- **Spend a Reset Credit** (Claude, Codex) from the popup, always behind a confirm dialog.
- **Usage Feed.** A local, read-only JSON copy of the current usage data, so other tools on this machine (herdr first) can show it without asking Providers themselves.
- Tokens for Accounts added in Headroom live in the OS keychain. Headroom refreshes usage every 5 minutes and when the popup opens; the interval is adjustable.

## User Stories

### Seeing headroom at a glance

1. As a subscriber, I want a tray icon that is always visible, so that I can check usage without switching apps.
2. As a subscriber, I want to pin up to 3 Accounts and see each one's highest percent used side by side in one tray item, so that I see the logins I care about at a glance.
3. As a subscriber, I want the tray to show the tightest limit across every shown Account while nothing is pinned, so that the tray reflects my one real constraint.
4. As a subscriber, I want to click the tray icon and get a popup right under it, so that the details are one click away.
5. As a Linux user whose tray host gives no icon position, I want the popup to open in a predictable screen corner, so that it still appears in a sensible place.
6. As a subscriber, I want the popup to close when I click elsewhere or press Escape, so that it behaves like a native tray popup.
7. As a subscriber, I want the popup to group Accounts by Provider, so that I can scan it quickly.
8. As a subscriber, I want each Account to show each of its Usage Windows with how much is used and when it has its Window Reset, so that I can plan my work.
9. As a subscriber, I want the popup to refresh usage when it opens, so that what I see is current.
10. As a subscriber, I want to see when each Account was last read successfully, so that I can tell fresh data from stale data.
11. As a subscriber, I want a Usage Window whose Window Reset time has passed to stop showing its old percentage until the next reading, so that I am not misled by a full bar that has already reset.
12. As a subscriber, I want to see the Subscription name of each Account (such as Claude Max or ChatGPT Plus) where the Provider reports it, so that I can tell Accounts apart.
13. As a subscriber, I want to see an Account's available Reset Credits in the popup, so that I know whether I can force an early Window Reset.
14. As a subscriber with several Accounts on one Provider, I want each Account labeled by its login (for example its e-mail), so that I know which one is which.
15. As a subscriber, I want an Account whose login is broken to say so clearly, with what to do about it, so that I can fix it.
16. As a subscriber, I want an Account that a Provider is temporarily refusing (HTTP 429) to show that it is backing off and when it will try again, so that I understand why data is old.

### Dashboard

17. As a subscriber, I want a Dashboard window with usage across all Providers and Accounts, so that I can see everything at once on a bigger surface.
18. As a subscriber, I want history charts of each Usage Window's percentage over time, so that I can see how fast I use each one.
19. ~~A renewal calendar of Renewal Dates and Window Resets.~~ *Removed (owner decision 2026-12-06: Renewal Dates dropped from Headroom).* Upcoming Window Resets show in the Dashboard's 7-day refill lanes.
20. As a subscriber, I want system-wide metrics such as Accounts by status, the tightest Usage Windows ranked, and the next Window Resets, so that I can decide where to work next.
21. As a subscriber, I want pace shown for each Usage Window (how much of the window's time has passed compared with how much of it is used), so that I can tell whether I will run out before the Window Reset.
22. As a subscriber, I want to open the Dashboard from the popup and from the tray menu, so that it is easy to reach.

### Accounts and Account Sources

23. As a subscriber, I want Headroom to find the logins that tools on this machine already hold (Detected Accounts), so that I see usage without signing in again.
24. As a subscriber, I want Headroom never to refresh or rewrite another tool's token, so that it never logs that tool out.
25. As a subscriber, I want a Detected Account whose token expired to show "login broken, sign in again in <tool>", so that I know to fix it in that tool.
26. As a subscriber, I want to sign in to a Provider inside Headroom with the method that Provider allows (browser OAuth, device code or API key), so that I can track Accounts that no local tool holds.
27. As a subscriber, I want to add several Accounts for the same Provider, so that I can track all of them.
28. As a subscriber, I want Headroom to keep the tokens of Accounts I add in my OS keychain, so that they are protected by the OS.
29. As a subscriber, I want Headroom to refresh the tokens of Accounts I signed in to inside Headroom, so that they keep working without me.
30. As a subscriber, I want to remove an Account I added, and have its token deleted from the keychain, so that nothing is left behind.
31. As a subscriber, I want to hide a Detected Account I don't care about, so that it stops cluttering the popup and the tray text, and stays hidden after a restart.
32. As a subscriber, I want to rename an Account's label, so that I can recognise it.
33. As a subscriber who runs CLIProxyAPI, I want to connect Headroom to my Proxy Hub with its URL and management key, so that all Accounts the hub holds appear in Headroom.
34. As a subscriber using a Proxy Hub, I want Headroom never to see the Provider tokens the hub holds, so that the hub stays the only holder of those tokens.
35. As a subscriber, I want the Proxy Hub management key stored in the OS keychain, so that it is protected like other tokens.
36. As a subscriber, I want the same Account found through two Account Sources to show once, so that I don't double count it.
37. As a subscriber, I want to see each Account's Account Source, so that I know where its login comes from.

### Providers

38. As a Claude subscriber, I want my session, weekly and model-scoped weekly Usage Windows, my Subscription name and my Reset Credits, so that I see all of Claude's limits.
39. As a Codex/ChatGPT subscriber, I want my primary and secondary Usage Windows, my Subscription name and my Reset Credits, so that I see all of Codex's limits.
40. As a Cursor (Grok Build) subscriber, I want my current period usage, so that I see Cursor's limits.
41. As a GitHub Copilot subscriber, I want my Copilot usage (credits, chat, completions) on github.com or GHE.com, so that I see Copilot's limits.
42. (Removed: Gemini is out of v1, see Further Notes.)
43. As a Grok (xAI) subscriber, I want my credit usage for the current period, so that I see Grok's limits.
44. As a user of Devin, Amp, Muse Code, Ollama, OpenCode, OpenRouter or Z.ai, I want those Providers too, so that Headroom covers everything OpenUsage covers.
45. As a subscriber, I want one Provider's failure (a changed internal endpoint, an outage) to affect only that Provider's Accounts, so that the rest keeps working.

### Refresh

46. As a subscriber, I want usage refreshed every 5 minutes by default, so that the data stays current without me doing anything.
47. As a subscriber, I want to change the refresh interval, so that I can trade freshness for fewer requests.
48. As a subscriber, I want Headroom to back off from a Provider that answers HTTP 429, honouring Retry-After, so that it does not make things worse.
49. As a subscriber, I want Headroom to stop asking for an Account whose login is broken until the login changes or I retry, so that it does not hammer a Provider with a bad token.
50. As a subscriber, I want opening the popup repeatedly not to send a burst of requests, so that I don't trip a Provider's limits.

### Notifications

51. As a subscriber, I want a notification when a Usage Window passes 80% and again at 95%, so that I can slow down or switch Accounts in time.
52. As a subscriber, I want to change those thresholds, so that they fit how I work.
53. As a subscriber, I want a notification when a Usage Window resets, so that I know I can go back to it.
54. ~~A notification before and on a Renewal Date.~~ *Removed (owner decision 2026-12-06: Renewal Dates dropped from Headroom).*
55. ~~Renewal reminder lead days.~~ *Removed (owner decision 2026-12-06: Renewal Dates dropped from Headroom).*
56. As a subscriber, I want a notification when an Account's login breaks, so that I fix it before I need it.
57. As a subscriber, I want each notification sent once per event, not again on every refresh or after a restart, so that notifications stay useful.
58. As a subscriber, I want clicking a notification to open the relevant view, so that I can act on it.
58a. As a subscriber, I want to be told when a limit would run out before it resets at my current pace (Burning fast), so that I slow down in time.
58b. As a subscriber, I want to be told when a weekly or monthly limit resets within 24 hours with over half left (Use it or lose it), so that I do not waste it.

### Renewal Dates (removed)

59–61. ~~Enter, repeat and clear a Renewal Date per Subscription.~~ *Removed (owner decision 2026-12-06: Renewal Dates dropped from Headroom).* The numbers stay so later stories keep theirs.

### Reset Credits

62. As a Claude or Codex subscriber with Reset Credits, I want to spend one from the popup to force an early Window Reset, so that I can keep working.
63. As a subscriber, I want a confirm dialog that says which Account, which Usage Window and which Reset Credit will be spent before anything happens, so that I never spend one by accident.
64. As a subscriber, I want a spend that fails or times out never to be applied twice when retried, so that I don't lose two Reset Credits.
65. As a subscriber, I want to see the result of a spend (done, refused, failed), so that I know what happened.

### Settings and app lifecycle

66. As a subscriber, I want a Settings window for Accounts, notification thresholds, refresh interval and launch at login, so that everything is configurable in one place.
67. As a subscriber, I want Headroom to launch at login if I turn that on, so that it is always running.
68. As a macOS user, I want Headroom to run without a Dock icon, so that it behaves like a menu-bar app.
69. As a subscriber, I want my Accounts, hidden items and settings kept across restarts, so that I set them up once.
70. As a subscriber, I want the popup to show the last known data immediately after launch while the first refresh runs, so that it is useful at once.
71. As a subscriber, I want to quit Headroom from the tray menu, so that I can stop it.

### Usage Feed

72. As a herdr user, I want Headroom to keep a local, read-only JSON Usage Feed of the current usage data, so that herdr can show it without its own Provider requests.
73. As a tool author, I want the Usage Feed to carry a schema version, so that my tool can detect format changes.
74. As a tool author, I want the Usage Feed never to contain tokens or keys, so that reading it is safe.
75. As a tool author, I want the Usage Feed file always to be complete when I read it, never half written, so that my parser never sees a torn file.

### Install and release

76. As a macOS user, I want a universal Headroom.app in a .zip and a .dmg, so that I can install it on Apple silicon and Intel Macs.
77. As a Windows user, I want a .msi installer, so that I can install Headroom normally.
78. As a Linux user, I want an AppImage and a .tar.gz, so that I can run Headroom on most distributions.
79. As the owner, I want every push and pull request built and tested on macOS, Windows and Linux in GitHub Actions, so that a platform break shows up at once.
80. As the owner, I want a tagged release to publish all installers with checksums to a GitHub release, so that releasing is one step.
81. As the owner, I want the code-signing and notarization steps present in the release workflow but switched off, so that turning signing on later is a configuration change, not new work.
82. As a user, I want Headroom to tell me when a newer release exists (popup footer and Settings → General: version, release notes, Install, Later, Skip this version) and to install it in place and relaunch, so that I stay current without visiting GitHub.
83. As a user, I want a Beta channel setting, so that I can choose to receive pre-releases.
84. As a user, I want Headroom to refuse any update whose files do not match the signed checksums, so that a compromised download cannot replace my app.

### Building Headroom

82. As an agent builder, I want each delivery ticket to be a vertical slice with an observable acceptance result and named test kinds, so that I can build and verify it on my own.
83. As an agent builder, I want Provider modules and core logic testable without a GUI or a live Provider, so that tests run in CI on all three OSes.

## Implementation Decisions

### Workspace and crates

- One Cargo workspace. Crates:
  - **core**: the domain model (Provider, Account, Subscription, Usage Window, Window Reset, Reset Credit, Account Source, Detected Account), the Provider trait, the Snapshot (current usage of every Account), the refresh scheduler, notification rules, the local state store, and the secret-store interface. Core does not depend on Rune's UI, on any Provider module's internals, or on the Usage Feed.
  - **providers**: one module per Provider behind the Provider trait (Claude, Codex, Cursor, Copilot, Grok, Devin, Amp, Muse Code, Ollama, OpenCode, OpenRouter, Z.ai), plus the shared sign-in flows (browser OAuth with loopback redirect and PKCE, device code, API key) and the Proxy Hub Account Source.
  - **feed**: the Usage Feed writer. It depends on core; core does not depend on it (ADR 0004).
  - **app**: the Rune binary: tray, tray popup, Dashboard, Settings, notifications (rune-notify), launch at login (rune::login_item), and the rune::credentials secret-store backend. It wires core, providers and feed together.
- Rust stable, pinned with a toolchain file. Rune pinned to a git revision of its dev branch (ADR 0001; Rune takes no pull requests, so Headroom works around Rune gaps in its own code).
- HTTP: a blocking client (ureq with rustls, no OpenSSL dependency) run off the UI thread through Rune's task facilities. Rune ships no HTTP client.
- The repository's verify command (formatting check, clippy with warnings as errors, workspace tests) is established by the walking skeleton and run by CI on all three OSes.

### Provider trait

- Each Provider module implements one trait. Its responsibilities:
  - identify the Provider and the sign-in methods it allows (browser OAuth, device code, API key; some allow more than one);
  - detect existing local logins for that Provider (the Detected Account sources below) and return them without refreshing any token;
  - run an in-app sign-in through the shared flows and return the token record to store;
  - for Accounts signed in inside Headroom only, refresh the access token when it expires and return the new record;
  - read usage for one Account through an injected HTTP transport and map it to a usage report: the Account's identity (login label, Provider account id), Subscription name where reported, a list of Usage Windows (id, label, percent used 0–100, Window Reset time, window duration where known), and Reset Credits where the Provider has them;
  - optionally, list and spend Reset Credits (Claude and Codex in v1).
- Provider errors are typed: login broken (HTTP 401/403 or an expired Detected Account token), backing off (HTTP 429 with optional Retry-After), network failure, and unexpected response shape (the endpoint changed). The error message names the Provider, the request and the bad value.
- The HTTP transport is injected. Three implementations: direct (real HTTPS), Proxy Hub (relays through CLIProxyAPI's api-call, see below), and a test transport that serves recorded responses. Endpoint base URLs can be pointed at a local fake server only in builds with a test-only Cargo feature that release builds never enable, so a release build cannot be told to send tokens elsewhere.
- Many usage endpoints are internal and can change without notice (ADR 0003). A response that no longer matches marks only that Account with "unexpected response" and logs the request and the missing field; other Providers keep working.

### Provider endpoints (v1)

From research-rune.md (OpenUsage v0.8 sources) and herdr-usage-recon.md (the owner's herdr usage-limits mod). These are the starting points; each Provider ticket confirms them against a live Account.

| Provider | Sign-in in Headroom | Usage read | Detected Account sources (read, never refresh) |
|---|---|---|---|
| Claude | Browser OAuth (claude.ai), scopes user:profile and user:inference | api.anthropic.com/api/oauth/usage and /api/oauth/profile (header anthropic-beta: oauth-2025-04-20); Reset Credits via usage with cedar_ember=1&skip_spend=1, spend via organizations/{org}/reset_rate_limits | macOS Keychain item "Claude Code-credentials"; ~/.claude/.credentials.json or $CLAUDE_CONFIG_DIR/.credentials.json; CLAUDE_CODE_OAUTH_TOKEN; login label and Subscription name from ~/.claude.json oauthAccount |
| Codex / ChatGPT | Browser OAuth (auth.openai.com) with device-code fallback | chatgpt.com/backend-api/wham/usage (header ChatGPT-Account-Id); Reset Credits via wham/rate-limit-reset-credits, spend via its consume endpoint | $CODEX_HOME/auth.json or ~/.codex/auth.json |
| Cursor (Grok Build since 2026-11-30) | Browser poll flow (cursor.com loginDeepControl, api2.cursor.sh/auth/poll) | api2.cursor.sh DashboardService (GetCurrentPeriodUsage), cursor.com/api/usage-summary | Cursor's local state database and Keychain entries; ~/.cursor/cli-config.json |
| GitHub Copilot | Device code (github.com or GHE.com) | api.<host>/copilot_internal/user | ~/.config/github-copilot/apps.json (older hosts.json); gh hosts.yml; Keychain item gh:github.com |
| Grok (xAI) | Device code (auth.x.ai) | cli-chat-proxy.grok.com/v1/billing?format=credits (header X-XAI-Token-Auth: xai-grok-cli): creditUsagePercent over currentPeriod becomes one Usage Window | ~/.grok/auth.json |
| Devin | Browser (app.devin.ai/auth/cli/continue) | server.codeium.com SeatManagementService/GetUserStatus | ~/.local/share/devin/credentials.toml |
| Amp | Device code | ampcode.com/api/internal?userDisplayBalanceInfo | none known |
| Muse Code (Meta) | Device code (auth.meta.com) | api.meta.ai/muse-code/key | none known |
| Ollama | API key | ollama.com/api/usage, /api/balance, /api/me | none for usage (the local signing key is not an API key) |
| OpenCode | Device code (OpenCode Console) | opencode.ai/zen/go/v1/usage, opencode.ai/console/api/go/status | ~/.local/share/opencode/auth.json |
| OpenRouter | API key | openrouter.ai/api/v1/credits, /key | OPENROUTER_API_KEY |
| Z.ai | API key | api.z.ai/api/monitor/usage/quota/limit, /api/biz/subscription/list | none known |

- Claude windows map as herdr does: session → 5-hour, weekly_all → Weekly, weekly_scoped with a model scope → "Weekly · <model>", any other kind kept with its own label.
- Codex windows: rate_limit primary and secondary windows (used_percent, limit_window_seconds, reset_at); Subscription name from plan_type; Reset Credits from rate_limit_reset_credits.
- A Provider that reports only a money or credit balance with no span of time (for example OpenRouter credits) shows that balance as an Account detail, not as a Usage Window. See Further Notes, open question on the glossary. As built in #10: a used/limit pair with a span of time (a Window Reset or a length) is a Usage Window, one without is a balance (`UsageReport.balances`).
- Ollama (#10): Usage Windows from /api/balance (session and weekly percents, the monthly dollar allowance over its period), purchased credits as a balance, e-mail and plan from POST /api/me; /api/usage is spend history and is not read. OpenRouter: key limit and budget per their UTC reset period, free-model requests per UTC day, credits (total bought minus used) as a balance. Z.ai: token or credit limits under a day are the session window, longer ones weekly; web searches monthly; plan from the first subscription's productName.

### Account Sources

- **Signed in inside Headroom.** The shared flows: browser OAuth with a loopback redirect on 127.0.0.1 and PKCE, device code with a visible code and a link, and API key entry. Tokens go to the OS keychain. Headroom owns these tokens and refreshes them.
- **Detected Account.** Each Provider module lists the local login locations above. Detection runs at launch and on each refresh. Headroom reads the token and never refreshes, rewrites or deletes it, and never calls a Provider's token endpoint for a Detected Account (ADR 0003). When the token expires or is refused, the Account shows "login broken" and names the tool to sign in again with. Reading another app's macOS Keychain item shows the system access prompt the first time; that is expected.
- **Proxy Hub.** Configured by URL and management key; the key is stored in the OS keychain. Accounts come from GET /v0/management/auth-files (one Account per auth file, with provider, auth_index, e-mail, disabled flag). Usage reads go through POST /v0/management/api-call with the Account's auth_index and the Provider's own request, using the literal "Bearer $TOKEN$" header that CLIProxyAPI replaces with the stored token, so Headroom never sees Provider tokens. The Proxy Hub is therefore a transport for the existing Provider modules, not a separate set of parsers. v1 accepts loopback hub URLs only, as herdr does (see open questions).
- **Account identity.** An Account's id is derived from its Provider, its Account Source, and the Provider's own account identifier (e-mail, organisation or account id) when known. When the same Provider account identifier appears through two Account Sources, Headroom shows it once and prefers, in order, the in-app sign-in, the Proxy Hub, then the Detected Account.

### Secrets

- The tokens of Accounts signed in inside Headroom and the Proxy Hub management key are stored through rune::credentials (macOS Keychain, Windows Credential Manager, Linux Secret Service), not Deadbolt (ADR 0002). One keychain entry per Account, with service name io.github.fasalzein.headroom/<account key> (Rune stores one credential per service name); a record over 2,560 bytes is split into extra entries suffixed #1, #2.
- Core defines a secret-store interface; the app provides the rune::credentials backend; tests use an in-memory store.
- Windows Credential Manager keeps at most 2,560 bytes per entry. The stored record holds only what is needed (access token, refresh token, expiry, Provider account id). The keychain ticket measures real token records and splits a record over several entries if one still exceeds the limit.
- Rune's authors did not test the macOS and Linux backends live (ADR 0001). Headroom's own live tests must run against a real macOS Keychain (on the owner's Mac and in CI on a macOS runner), real Windows Credential Manager (CI), and a real Secret Service (CI with gnome-keyring in a D-Bus session).
- No token, key or Proxy Hub secret appears in logs, the Usage Feed, the local state store, crash output or notifications.

### Local state store

- One local state store in the OS app data directory holds non-secret state: Accounts (id, Provider, Account Source, label, hidden flag), settings (refresh interval, notification thresholds, launch at login), the last Snapshot (so the popup shows data at launch), the notification ledger (which events were already notified), and usage history samples for the charts.
- Storage: one SQLite database (rusqlite with bundled SQLite) with a schema version and forward migrations. Secrets never go here.
- Usage history: one sample per Usage Window per successful read (time, percent used, Window Reset time), kept for 90 days, then pruned. No cost or token counts (out of scope).

### Refresh scheduler

- Refresh every 5 minutes by default (adjustable: 1, 5, 10, 15, 30 minutes) and when the popup opens. Timers use Rune's poll wake-ups; requests run off the UI thread.
- Each Account has one refresh lifecycle with explicit states and one transition function that every change goes through: idle, reading, backing off (until a time), login broken, unexpected response. This lifecycle crosses timers and retries, so per the owner's rules it is one type with one place for its steps.
- HTTP 429: wait max(Retry-After, 5 minutes × 2^(n−1)), capped at 60 minutes (herdr's rule). HTTP 401/403 or an expired Detected Account token: login broken; no more requests for that Account until its login changes (a new sign-in, a changed local token file) or the user retries.
- Popup-open refresh skips Accounts read in the last 30 seconds and Accounts that are backing off or login broken.
- After each refresh: update the Snapshot, the tray text, the history samples, the notification rules, and the Usage Feed.
- Tightest Usage Window: among shown (not hidden) Accounts with a fresh reading, the Usage Window with the highest percent used whose Window Reset time has not passed; ties go to the sooner Window Reset. In Tightest limit mode the tray shows its percent; in Pinned providers mode each pinned Provider's item shows the same selection restricted to that Provider's Accounts. The tray shows percent used. macOS and Linux use Rune's set_title; Windows draws the number into the icon and carries details in the tooltip (docs/design.md).

### Notifications

- Posted through rune-notify. On macOS only a bundled app can post, so notifications are verified in the bundled .app.
- Clock times follow Settings → General → Time format: Auto (the system's 12/24-hour choice, default), 12-hour or 24-hour.
- Rules, evaluated after every refresh against the notification ledger:
  - a Usage Window's percent used crosses a threshold (default 80% and 95%, adjustable) upward: one notification per threshold per window cycle (a cycle ends at its Window Reset);
  - a Usage Window has its Window Reset (a fresh reading after the previous Window Reset time shows it emptied): one notification;
  - an Account's login becomes broken: one notification per transition from working to broken;
  - Burning fast (switch in Settings → Alerts, off by default): the Usage Window's pace turns Running out, by OpenUsage 98d8243's rule (`notify::pace_bucket`): spent (rounded percent left 0), or with the window at least a minute and 1% gone and before its reset, the projection used ÷ elapsed share is over the limit, or within it with under 1% to spare (at least 5% used); a projection at most 90% is healthy;
  - Use it or lose it (switch, off by default): a window longer than a day whose Window Reset is at most 24 h ahead with over 50% left (rounded), OpenUsage's `isUnusedNearReset`; never a session window;
  - both notify on the reading where their condition starts to hold (it did not hold at the previous reading of the same window cycle), at most once per window cycle (ledger keys `burning|<account>|<window>|<reset>` and `use-it|…`, reset times within 10 min are one cycle). The first reading ever seen of a window only primes, as OpenUsage does at launch. Unlike OpenUsage, a Burning fast that eases to healthy does not notify again in the same cycle.
- The ledger lives in the local state store, so a restart does not repeat notifications. Clicking a notification opens the popup at the relevant Account: on All usage (the Account need not be on Priority), with that Account first.

### Reset Credits

- Claude and Codex only in v1. The popup shows available Reset Credits per Account; spending one always opens a confirm dialog naming the Account, the Usage Window or kind, and the Reset Credit (ADR 0003).
- Expanding an Account lists its Reset Credits one row each, soonest-ending first; a listing read answers only the expansion that started it. Claude reports a count per grant (a fractional count rounds down): its list shows at most 100 rows in all (a count above that still shows as the count). Codex lists one row per credit its answer names.
- The spend lifecycle (listing, armed, confirmed, spending, settling, uncleared, done, refused, failed) is one explicit state type. Each spend carries an idempotency key that is stored before the request and reused on retry (Claude request_id, Codex redeem_request_id), so a retry cannot spend twice. After a spend, the Account is read again.

### Usage Feed

- Its own crate (ADR 0004). After every refresh it writes one JSON file in the OS app data directory, atomically (write a temporary file in the same directory, then rename), readable only by the current user.
- Contents: schema version, generation time, and per Account: id, Provider, label, Account Source, Subscription name, status (ok, stale, backing off, login broken, unexpected response), last successful read time, Usage Windows (id, label, percent used, Window Reset time, duration), Reset Credit count, and money balances. Times as RFC 3339 UTC (schema 2; schema 1 also carried a Renewal Date). Never tokens, keys or hub secrets.
- The format is a contract with outside tools: a breaking change bumps the schema version. The file path and schema are documented in the repository.
- Privacy Mode does not apply to the Usage Feed (owner decision 2026-12-06): it is a local file readable only by the current user, for tools like herdr, and keeps each Account's real label and stable id whatever the switch says. Display preferences (hidden limits, Unify, pins) do not change it either.

### UI

- The app runs as a tray app (macOS accessory mode: no Dock icon), windowless until a window opens.
- Tray: rune::Tray icon, text on macOS and Linux, and a native tray menu (Open Dashboard, Settings, Add account → per Provider, Refresh now, Quit). Until the Settings window lands, the tray menu's Add account items are how in-app sign-ins start.
- Tray popup: a borderless, non-activating window (Rune launcher panel or overlay) placed under the icon using Tray::rect(); on Linux, where Tray::rect() is None, a configurable screen corner (default top right). On GNOME the icon needs a tray extension.
- Dashboard and Settings are ordinary Rune windows.
- Visual design (layout, colours, icon, chart style, reset-time format) comes from the Design direction ticket, produced by a separate design agent with the owner. Every ticket that builds designed UI is blocked by it. The walking skeleton's popup is an unstyled plain list and is replaced by the designed popup.

### OpenUsage parity: view-model logic (no drawing yet)

Pure logic the UI rebuild wires up; rules from OpenUsage 98d8243 (docs/dashboard.md and its Models).

- **Display preferences** (`headroom_core::display::DisplayPrefs`, store table `display_prefs`, migration 13; `Store::display_prefs` / `save_display_prefs`): Reset Display (Countdown, default | Exact Time), Amount Display (Used | Left, default, as OpenUsage), Default Tab (Priority, default | All usage), Privacy Mode (off), Unify Accounts per Provider (Claude, Codex only; off). `toggled()` flips each display. `headroom::display::row_text` gives a limit row its amount and reset in the chosen format and the other format as the tooltip; countdowns use OpenUsage's two-unit format ("4h 12m", "3mo 17d"), exact times today / weekday / date; a passed reset reads "soon".
- **Priority** (`headroom::priority::board`): sections Pinned, Running Out, Use It or Lose It, All Clear, Needs Attention, Used Up. Pins are Pinned Accounts (all their current limits). Running Out = percent used at or past the warn threshold, ranked by runway (linear projection), then least left; Used Up by soonest reset; Use It or Lose It = over 50% left of a window longer than a day resetting within 24 h, off unless its setting is on (the Settings > Alerts "Use it or lose it" switch turns both the notification and the section on). A limit pinned on its own shows as pinned on its Priority row (its menu offers Unpin). Ties keep the user's order. Burning Fast and zero balances are not modelled yet.
- **Unify Accounts** (`headroom::unify::cards`): a Provider's Accounts as one card; each limit once at the average percent used of the Accounts reporting it (used up only when all are), soonest reset, no pace; Reset Credits add up and `credit_owners` keeps each Account's count so Use spends the named Account's credit. A merged card is no stored Account: its header menu offers Refresh and Share screenshot (the Provider menu turns Unify off); Pin or Hide on a merged limit acts on every member Account's copy. Hidden limits leave each member before pooling, and a member's pin (whole Account or one limit) pins the merged card or limit.
- **Account menu** (popup and Dashboard, the same view-model capabilities): Rename, Remove and Replace key open Settings > Accounts with that Account's editor open (Rename starts empty under Privacy Mode); Sign in again starts the sign-in at once. On the Dashboard the Provider logo/name opens the Provider menu, the rest of the header the Account menu. Priority's Needs attention offers "Fix in All usage" (not in a shared picture).
- **Hide** (limit menu, account menu): hidden limits leave both popup tabs, the Dashboard and every summary (header count, next refill, Dashboard rail and lanes); hiding a pinned limit unpins it. Settings > Accounts > More undoes it: Show (an Account) and Show hidden limits (that Account's limits).
- **Privacy Mode** (`headroom::privacy`, `headroom::interact`): a manual switch on all three OSes (owner decision 2026-12-06; popup footer More menu, Settings > General). While on, Account names and e-mails are hidden in everything Headroom shows: `interact::shown_name` masks every Account name (popup, header, tray, Dashboard view models, Settings Accounts rows, Menu bar chips, Add account list, remove prompt; Rename starts empty), and `privacy::redact_text` removes names, ids and e-mails from free text about an Account (notices such as Disabled or Couldn't read the login, Priority's Needs attention reasons, the popup's top line, notification banners) while keeping the status words. Shared cards always strip e-mails (`interact::card_name`). Not the Usage Feed (see Usage Feed).

### Packaging and CI

- CI: GitHub Actions builds and runs the verify command on macOS, Windows and Linux for every push and pull request.
- Release workflow (tag v<version>, plus a manual dispatch that builds without publishing), following Deadbolt's pipeline in shape: build jobs have no secrets and make unsigned files; each artifact set carries SHA256SUMS; a publish job uploads every file and SHA256SUMS to a GitHub release.
- macOS: a universal Headroom.app (arm64 + x86_64, lipo) built by a bundle script that follows Deadbolt's crates/app/scripts/bundle.sh (Info.plist with bundle identifier and version, .icns from the icon, ad-hoc codesign, codesign --verify --deep --strict), zipped with ditto -c -k --keepParent, plus a .dmg.
- Windows: a .msi (WiX through cargo-wix).
- Linux: an AppImage and a .tar.gz, built on an old-glibc baseline as Deadbolt does (manylinux_2_28), checking that the binary needs only glibc and libgcc_s at link time (Rune loads Wayland, X11 and GPU libraries at run time).
- Signing: the macOS Developer ID signing and notarization step and the Windows signing step are present in the workflow but switched off by a repository variable; with it off, artifacts are unsigned and those steps are skipped. Users of unsigned macOS builds must clear quarantine or right-click Open; the README says how.

### In-app updates

- ADR 0005. Checks GitHub Releases of FasalZein/headroom (`api.github.com/repos/FasalZein/headroom/releases`) at launch and every 6 hours; channel Stable (releases) or Beta (also pre-releases), stored with the skipped version in table `update_prefs` (migration 11).
- Lifecycle `headroom_core::update::Updater` (phase `UpdateState`: idle, checking, available, downloading, verifying, ready, installing, failed; a generation; channel and skipped version), `Updater::step` the one transition function, app `updates::send` the one write path. Row actions and worker results carry their generation; stale ones change nothing (Settings' status line too: it is written by the transition that accepts a check). Preferences are saved field by field. One Headroom per user: a packaged second launch opens the running one's popup; a second process on the same app data exits (`instance.lock`).
- Trust: SHA256SUMS signed with minisign (ed25519) in the release workflow (secret `HEADROOM_UPDATE_SIGNING_KEY`, step skipped without it), public key embedded in the app; the asset's SHA-256 must match its line; any mismatch refuses. A placeholder key notifies but never installs.
- Assets: macOS `Headroom-<v>-macos-universal.zip` (atomic bundle exchange by the update helper, relaunch, rollback when the new app does not launch), Windows `Headroom-<v>-windows-x64.msi` (per-user msiexec run by the update helper after the app exits; relaunch only on success), Linux `Headroom-<v>-linux-<arch>.AppImage` (an AppImage install: `APPIMAGE` names a file with the AppImage magic and the executable lies inside `APPDIR`; new private sibling renamed over it, relaunch through a helper after the app exits). Requests go only to GitHub's API, page and download hosts over HTTPS, redirects checked hop by hop; the macOS .zip's entries must stay inside Headroom.app (no absolute path, `..` or symlink). Staging is a new private folder in a folder chain only the user, root or administrators can write; failures remove it; no shell runs. The macOS swap, its rollback and the AppImage rename act only while the target is still the one staged for (identity check), so another installer's commit is never overwritten. Supported release versions: major/minor ≤ 255, patch ≤ 64, optional -alpha.N/-beta.N/-rc.N with N < 300 (checked by release.yml before building). A .tar.gz install shows a manual-update note. Only a build with `HEADROOM_PACKAGED` checks; a development binary never does. Release builds take the tag's version (`HEADROOM_RELEASE_VERSION`), the MSI version comes from `update::msi_version`.

### Build rules for agent builders

The owner's build rules (~/.pi/agent/skills/build-rules/SKILL.md) apply to every ticket. New tests come in three kinds, and each ticket names the kinds it needs:

- **End-to-end**: a user-visible change is tested in the running app: start it, drive the changed flow, observe the result (tray text, popup, window, notification, Usage Feed file).
- **Property**: pure logic gets property tests with Hegel through the official Rust library (hegeltest) at an exact version pinned in the workspace.
- **Differential**: run the changed code and a reference on the same inputs and compare (for Provider mappers: herdr's usage-limits parsers for Claude, Codex and xAI, or recorded live responses with independently checked expected values).

An example-based test is written only where none of the three kinds reaches the behaviour, with the reason stated (for example the live OS keychain tests). Every ticket also follows the build rules' completion rules (targeted checks, verify command, report with commit hashes).

## Testing Decisions

- A good test checks external behaviour through a stable interface: what the user or an outside tool sees (tray text, popup content, Usage Feed JSON, a notification, an installer that launches) or what a module's public contract promises (a Provider module's usage report for a given response). It does not check internal call order or private fields. Expected values come from the Provider's response, herdr's reference parsers, or the requirement, never from the output of the code under test.
- Test seams, highest first (proposed; fewer is better):
  1. **The running app, observed through the Usage Feed file and the tray text**, with Provider endpoints pointed at a local fake server (test-only feature). This is the main end-to-end seam for non-UI slices: scheduler, backoff, login broken, Account Sources, notifications rules feeding real posts.
  2. **The Provider trait with an injected HTTP transport** serving recorded responses. Seam for every Provider module (mapping, error typing, never-refresh for Detected Accounts: the fake records every request, and no token-endpoint request may appear for a Detected Account) and for the Proxy Hub transport.
  3. **Core pure logic**: the refresh lifecycle transition function, backoff, tightest-window selection, notification rules against the ledger, Usage Feed serialisation. Property tests with Hegel.
  4. **The secret-store interface against live OS stores** (macOS Keychain, Windows Credential Manager, Linux Secret Service): live integration tests, the one place where example-based tests are the right kind.
  - UI slices are tested end-to-end by driving the running app and comparing with the Design direction.
- Modules tested: core (property), each Provider module (differential + property on mapping invariants), Proxy Hub transport (differential against recorded CLIProxyAPI responses), feed (property: round trip and schema; end-to-end: file written atomically while the app runs), app (end-to-end), secret store (live), packaging (CI builds each installer and launches the app headless with a version/self-check flag on each OS).
- Prior art: this repository has no code yet. The herdr usage-limits mod (github.com/FasalZein/herdr-usage-limits) has pure parsers, backoff, ledger and reset logic with Hegel property tests; its parsers are the differential reference for Claude, Codex and xAI. Deadbolt's release workflow checks (linked libraries, glibc baseline, launch without a display) are prior art for the packaging checks.
- Live Provider checks use the owner's real Accounts on the owner's Mac and are reported as evidence; CI never needs live Provider tokens.
- Candidates for formal verification (not required in v1; named for create-formal-verification-skill): the refresh lifecycle (no request while login broken; backoff never shorter than Retry-After) and the Reset Credit spend (one idempotency key per spend; a retry never spends twice).

## Out of Scope

- Cost and token history, spend tracking, or pricing (v1 shows limits and resets only; history charts show Usage Window percentages, not cost).
- Turning on code signing and notarization (the steps exist but stay off).
- Package-manager distribution (Homebrew, winget, Flathub), and iOS, Android or web builds.
- Refreshing, rewriting or deleting any other tool's token.
- Deadbolt as a token store.
- Remote (non-loopback) Proxy Hubs in v1, pending the open question.
- Providers outside the v1 list (for example Kiro, Antigravity, which OpenUsage dropped).
- Gemini: no known usage endpoint; dropped from v1 by the owner.
- Changing anything on the Provider side other than spending a Reset Credit.
- Syncing settings or Accounts between machines.
- A GNOME tray extension; GNOME users need one installed.

## Further Notes

### Decided by the owner

- **Bundle identifier:** io.github.fasalzein.headroom.
- **Gemini:** dropped from v1.
- **OAuth client ids:** reuse the vendors' public CLI client ids as OpenUsage does; the README states the terms-of-service risk.
- **History retention:** 90 days, adjustable in Settings.

### Open questions

4. **Balance-only Providers.** OpenRouter, Amp, Ollama and similar report a balance with no span of time. The glossary has no term for it. Proposed: show it as an Account detail; the owner may add a glossary term.
5. **Remote Proxy Hubs.** v1 accepts loopback URLs only (as herdr does). Allow HTTPS remote hubs later?
9. **Screen-share detection.** Decided 2026-12-06 (owner): none. Privacy Mode is a manual switch on every OS; OpenUsage's SkyLight probe needs `unsafe` and has no Windows/Linux equivalent.
10. **Share card as PNG.** Built 2026-12-06: `crates/app/src/share.rs` renders one Account card through Rune's public offscreen API (`rune::render::{Gpu, Offscreen, Renderer}` + `rune::Runtime`, the same path as `--snap`) and copies the image through Rune's clipboard worker (it keeps serving the X11 selection and speaks Wayland; only the newest Share request writes the clipboard) (account menu > Share screenshot). E-mails are always stripped, from every painted text (name, plan, limit labels, amounts, balances); a merged card leaves out its per-owner credit panels; Privacy Mode masks names. The Priority tab's footer copy button copies the Priority tab the same way.
8. **Walking skeleton vs Design direction.** The walking skeleton's popup is an unstyled list and is not blocked by Design direction; the designed popup is.

### Sources

- docs/adr/0001–0004 and GLOSSARY.md in this repository.
- Research: Rune, Deadbolt and OpenUsage facts with per-Provider endpoints (owner's research notes, 2026-12-05/06).
- Recon: the owner's herdr usage-limits mod (endpoints, Window Reset display, backoff, Reset Credit spend, CLIProxyAPI management API).
- Deadbolt release pipeline: anomalyco/deadbolt docs/releasing.md, crates/app/scripts/bundle.sh, .github/workflows/release.yml.

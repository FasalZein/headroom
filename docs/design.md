# DESIGN: Headroom

Direction: **Hairline**: precise and quiet. Each screen is one translucent or flat list, divided by hairlines, with a single row per Usage Window: label, a 4 px bar with an even-pace tick, the % used and the reset time, in aligned columns with monospaced figures. Colour appears only for state. The memorable choice is that every limit everywhere reads as the same row: tray popup, Dashboard table and drawer all share one bar and one column rhythm.

Mockups: [`docs/design/mockups.html`](design/mockups.html). Open it in a browser and use keys 1–5 for Tray popup, Dashboard, Settings, Tray icon and Primitives; the picker at the bottom switches states and light/dark. Static shots: `docs/design/*.png`. The HTML stands in for Rune; every value below maps to it.

## Tree

- Product / overall direction -> A Hairline (round 1, 2026-12-06)
- Product / mode -> light and dark, follow the system; override in Settings (brief)
- Product / alert thresholds -> 80% warn, 95% critical by default, user-set (brief)
- Screen / popup grouping -> by Provider (brief); providers in a fixed order the user sets in Settings (round 1, 2026-12-06)
- Copy / the provider formerly Cursor -> "Grok Build"; Settings lists "Grok Build (formerly Cursor)" (round 1, 2026-12-06)
- Screen / Dashboard layout -> D1 Ledger: summary line, 7-day refill lanes, one table of every limit, calendar + renewals rail (round 2, 2026-12-06)
- Screen / Dashboard row detail -> burn chart with even pace and projection (round 2), opening in a 460 px drawer (R1, round 3, 2026-12-06)
- Screen / Settings layout -> S1 toolbar tabs: Accounts, Alerts, General; Add account is one sheet (round 2, 2026-12-06)
- Primitive / numerals face -> JetBrains Mono for %, times and dates; Inter for text (round 2, 2026-12-06)
- Copy / pace in lists -> "29% ahead" / "11% under" / "On pace" (round 2, 2026-12-06)
- Component / tray icon -> T1 Meter where one icon stands for everything (round 3, 2026-12-06)
- Screen / menu bar -> one tray item, no icon, text only: the % of each Pinned Account in pin order ("67%  28%"), up to 3; with none pinned, the tightest % across shown accounts (owner, 2026-12-06; replaces round 4's one item per pinned provider)
- Screen / menu bar default -> nothing pinned, so the tray shows the tightest % (owner, 2026-12-06)
- States / popup states and copy -> approved as in the mockup (round 3, 2026-12-06)
- Primitives / tokens, type, spacing, radii, component states -> approved as in the primitives sheet (round 3, 2026-12-06)
- Component / app icon finish -> obsidian glass: near-black squircle, lit rim, light from below (owner references, icon session 2026-12-06)
- Component / app icon motif -> Tide: the body is the tank, the dark room above the liquid is the headroom (icon round 1, 2026-12-06)
- Component / app icon colour -> Azure, accent hue 251 (icon round 1, 2026-12-06)
- Component / app icon surface, level, liquid, limit line -> Meniscus, 65%, Deep, no limit line (icon round 2, 2026-12-06)

## Tokens

### Colour roles

One semantic layer; components use roles, never raw values. Accent hue 251 (derived from the name, see design-craft's colour kernel), ink neutrals tinted toward 255, surfaces warmed toward 75. Palette strategy: restrained. The accent fills normal bars and the one primary button per view; warn and critical carry state. Hex values are the sRGB equivalents for Rune; alpha is the last byte.

| Role | Light | Light hex | Dark | Dark hex |
|---|---|---|---|---|
| `ink` | oklch(0.23 0.012 255) | #191d23 | oklch(0.955 0.004 255) | #eef0f3 |
| `muted` | oklch(0.5 0.012 255) | #5f646a | oklch(0.72 0.01 255) | #a0a5ab |
| `faint` | oklch(0.62 0.01 255) | #82878c | oklch(0.6 0.01 255) | #7c8186 |
| `bg` | oklch(0.985 0.003 75) | #fbfaf8 | oklch(0.215 0.006 255) | #181a1c |
| `sunken` | oklch(0.962 0.004 75) | #f4f2ef | oklch(0.185 0.006 255) | #111315 |
| `raised` | oklch(1 0 0) | #ffffff | oklch(0.255 0.007 255) | #212326 |
| `pop` | oklch(0.975 0.004 75 / 0.86) | #f8f6f4db | oklch(0.235 0.008 255 / 0.84) | #1c1e22d6 |
| `hair` | oklch(0.23 0.012 255 / 0.1) | #191d231a | oklch(1 0 0 / 0.09) | #ffffff17 |
| `track` | oklch(0.23 0.012 255 / 0.09) | #191d2317 | oklch(1 0 0 / 0.1) | #ffffff1a |
| `fill` | oklch(0.56 0.15 251) | #1b77c8 | oklch(0.7 0.13 251) | #5ca3ec |
| `fill-t` | oklch(0.5 0.15 251) | #0064b4 | oklch(0.76 0.11 251) | #7bb6f5 |
| `warn` | oklch(0.66 0.15 62) | #d27908 | oklch(0.78 0.14 70) | #f0a646 |
| `warn-t` | oklch(0.52 0.13 60) | #9d5300 | oklch(0.8 0.13 72) | #f1af57 |
| `crit` | oklch(0.57 0.21 27) | #d72828 | oklch(0.68 0.19 25) | #f75d59 |
| `crit-t` | oklch(0.52 0.2 27) | #c2181d | oklch(0.74 0.17 25) | #ff7a73 |
| `btn` | oklch(0.23 0.012 255 / 0.07) | #191d2312 | oklch(1 0 0 / 0.09) | #ffffff17 |
| `btn-h` | oklch(0.23 0.012 255 / 0.11) | #191d231c | oklch(1 0 0 / 0.13) | #ffffff21 |
| `sel` | oklch(0.56 0.15 251 / 0.1) | #1b77c81a | oklch(0.7 0.13 251 / 0.16) | #5ca3ec29 |
| `pri` | oklch(0.56 0.15 251) | #1b77c8 | oklch(0.7 0.13 251) | #5ca3ec |
| `pri-ink` | oklch(1 0 0) | #ffffff | oklch(0.2 0.03 251) | #0b1723 |

Role use:

- `ink` text, the pace tick (at 55% opacity), the renewal diamond outline, the "now" line.
- `muted` labels, secondary text, reset times, inactive tabs. `faint` only for disabled text and days outside the month.
- `bg` window surface. `sunken` wells. `raised` sheets, the drawer, fields, the active segment. `pop` the tray popup over macOS popover vibrancy (`system_material(Popover)`); where vibrancy is absent (Windows, Linux, opaque fallback) the popup uses `bg`.
- `hair` every separator and field edge (1 px). `track` bar tracks and skeleton blocks.
- `fill` normal bars, timeline dots, calendar dots. `warn` and `crit` replace it at the thresholds. `warn-t` / `crit-t` for text in those states (the bar colours are too light for text on light surfaces).
- `btn` / `btn-h` default button fill and hover. `sel` selected table row and today in the calendar. `pri` / `pri-ink` the one primary action per view.
- Provider brand colours (Claude #D97757, ChatGPT #10A37F, Gemini #4285F4; Grok Build, Copilot and Grok are grey) appear only in multi-provider charts as categorical data colours, never on bars or chrome. Provider logos render in `ink` (popup, table) or as macOS template images (tray).

State thresholds: a window is **warn** at ≥ the warn threshold (default 80%) and **critical** at ≥ the critical threshold (default 95%). A state never relies on colour alone: the % text changes colour and weight (critical is 500), the summary line counts it, and the pace column says "ahead".

Contrast, measured on `bg`: light `ink` 16.2, `muted` 5.7, `warn-t` 5.5, `crit-t` 5.9, `fill-t` 5.8, `pri-ink` on `pri` 4.65; non-text `fill` 4.5, `warn` 3.1, `crit` 4.8. Dark `ink` 15.3, `muted` 7.0, `warn-t` 9.2, `crit-t` 6.9, `pri-ink` on `pri` 6.8; non-text `fill` 6.6, `warn` 8.5, `crit` 5.5.

### Elevation

| Level | Surface | Shadow |
|---|---|---|
| Default | `bg` | none |
| Raised (sheet, drawer, field) | `raised` | drawer: x -16, blur 40, spread -20, ink 30%; fields: inset 1 px `hair` |
| Popup | `pop` over vibrancy | 0.5 px edge (black 20% light, white 14% dark) + y 12, blur 32, spread -8, black 28% |
| Window, sheet | `bg` / `raised` | 0.5 px edge + y 24, blur 60, spread -18, black 35% (sheet: y 20, blur 50, spread -10, 40%) |

Dark mode reads elevation from tint: a closer surface is lighter (`sunken` < `bg` < `raised`). No glass on static surfaces; vibrancy only behind the tray popup.

### Spacing (4 px grid)

| Step | px | Use |
|---|---|---|
| tight | 4 | inside an atom (icon to label in a chip) |
| item | 8 | between siblings in a row; button gap |
| row gap | 10–12 | column gap in limit rows |
| group / inset | 16 | popup and drawer inset, group gaps |
| section | 24 | window insets, Dashboard section padding |
| page | 32 | Settings body side inset (28 in the mockup; snap to 32 if the build prefers the ladder) |

Row heights: popup limit row 22, popup account header 22, table limit row 30, table account row 34, Settings row min 44, account list row 48.

### Radii

2 bars and markers · 6 controls (buttons, fields, steppers, segments) · 8 lists, confirm panel, chips 13 (pill) · 12 popup, windows, sheets. Use Rune's continuous corners on 8 and 12.

### Motion

Motion shows feedback and state only.

- Refresh: the refresh glyph spins at 1 turn/s while a refresh runs; stops on completion.
- Values: a bar's fill and the % tween to new values over 240 ms (ease-out); no motion on first paint.
- Drawer: slides in from the right, 220 ms spring (no overshoot); closes 160 ms.
- Popup: fades in with a 4 px downward settle, 120 ms; closes with no animation.
- Confirm panel: expands in place, 160 ms height + fade.
- Reduce Motion (Rune handles the system flag): every movement becomes an instant change; the refresh glyph stays still and the footer reads "Updating…".

## Type

- **Inter** (Rune's built-in face, weights 400/500/600) for all text. Stated reason for a stock face: it is embedded in Rune, so it costs nothing to ship and renders the same on all three platforms. The figures face is what gives Headroom its own look.
- **JetBrains Mono** (SIL OFL 1.1, bundle Regular and Medium, about 270 KB) for every %, time, date and count that aligns in a column. Tracking -0.01em at 12 px, -0.02em at 32 px. Register through `AppSpec.fonts` or `rune_text::add_font`.
- Inter uses `'tnum' 1, 'cv11' 1` wherever digits appear in text.
- No tracking tighter than -0.03em anywhere; body text 0.

| Role | Size / line | Weight | Face |
|---|---|---|---|
| Window summary | 15 / 20 | 600 | Inter |
| Popup summary, sheet title | 14 / 18 (sheet 15) | 600 | Inter |
| Body, row label, account name | 13 / 18 | 400 (names 500) | Inter |
| Small: plan, renewal, footer, buttons sm | 12 / 16 | 400 (buttons 500) | Inter |
| Micro: axis labels, calendar weekdays, badges | 11 / 14 | 400 | Inter |
| Figures | 12 / 16 | 400, critical 500 | JetBrains Mono |
| Detail figure (drawer) | 32 / 36 | 500 | JetBrains Mono |

## Layout

### Tray (menu bar)

- **One item, text only.** One Rune `Tray` with no visible icon on macOS (Rune needs an image: a 1 pt transparent one). Title (`Tray::set_title`): the tightest % of each Pinned Account in pin order, two spaces apart, e.g. "67%  28%"; a Pinned Account that is hidden or removed drops out; with no Pinned Account shown, the tightest % across all shown accounts; "–" for no fresh reading. Up to 3 Accounts are pinned (Settings → General chips, or the popup account header's secondary-click menu "Pin to menu bar" / "Unpin from menu bar"); none by default. Clicking the item opens the popup under it (`Tray::rect`).
- **Windows** (no tray title): the first % (pinned or tightest) drawn into a 32 px icon in white 3 × 5 pixel digits on the neutral state colour #4b5563 (warn and critical colours not yet applied).
- **Linux**: as macOS where the host shows titles; `Tray::rect` is `None`, so the popup opens at the screen corner nearest the tray (ADR 0001).
- No accounts: one meter item, empty, no title. First fetch and offline: the title is "–".
- Tray menu (secondary click; Rune menus are flat): Open Dashboard · Settings… · Refresh now · separator · Quit Headroom.

### Tray popup

- 360 pt wide, borderless transparent non-activating panel, 12 pt corners, vibrancy behind (`system_material(Popover)`).
- Height from content, capped at min(720, screen height − 40); the provider list scrolls, the header and footer stay put.
- Structure top to bottom: header (summary line + refresh icon button; one sub-line), one section per Provider in the user's order (provider row: 14 pt logo + name 13/600), accounts inside (account header: name 500, plan muted, "Renews Dec 19 · 13d" right), limit rows, reset-credit row, hairline between accounts and providers, footer ("Updated 1m ago" + Dashboard and Settings icon buttons).
- Limit row grid: label 88 · bar 1fr · % 34 (right) · reset 70 (right), gap 10, height 22.
- Reset time: a countdown under 24 h ("22m", "1h 48m"), weekday + time under 7 days ("Thu 09:00"), date beyond ("Jan 1").
- Closes on Escape, on click outside and on opening the Dashboard or Settings.

### Dashboard window

- Default 1180 × 760, minimum 960 × 600, resizable; standard window decorations.
- Header row (16 / 24 inset): summary "3 of 11 limits over 80%" + one context line (tightest, refill time, any login problem); range segmented control (24 hours / 7 days / 30 days) for sparklines and history; Refresh button.
- Refill lanes: "Refills and renewals, next 7 days"; one 24 pt lane per Account; x axis Today plus the next 6 days; dots for weekly and monthly refills in the window's state colour, one dot for the next session refill, a diamond for a Renewal Date; labels merge when events coincide ("Weekly · Fable weekly"); a 2 pt "now" line.
- Body: table (1fr) + rail (320). Table columns: Limit · Used (bar 120 + % 40) · Pace · Last 7 days (7 daily-peak bars, 5 × ≤16) · Refills · Renews (on account rows). Account rows carry provider, account, plan, reset credits, a login error + Sign in.
- Rail: month calendar (dots: refill, refill in state, renewal diamond; today in `sel`) and the Renewals list sorted by days left.
- Row detail: clicking a limit row (or Enter on a focused row) selects it (`sel`) and opens the 460 px drawer over the rail: provider · account · plan, the % in the 32 pt figure (state-coloured), the projection sentence, the burn chart, a facts list (Pace, Refills, Window, Reset credits) and the popup's reset credit row (below) when the account has credits. Escape or the close button closes it and returns focus to the row.

### Settings window

- 720 wide, height from content; toolbar tabs Accounts / Alerts / General (84 × 48 each, icon over label); the title bar shows the tab name.
- Rows: label left, control right, min 44, hairline between.
- Changes save immediately; there is no Save button.

## Components

**Usage bar.** Track 4 tall, radius 2, `track`; fill `fill` / `warn` / `crit` to the % used; pace tick 2 × 12, `ink` at 55%, at the elapsed fraction of the window (1 − time to reset ÷ window length). Stale (login expired, offline): the whole row at 45% opacity. Accessibility: role meter, value 0–100, label "Weekly 41% used, refills Thu 09:00".

**Pace.** "On pace" (`muted`) within ±5 points of even use; "N% ahead" (`warn-t`) above; "N% under" (`muted`) below. N = % used − % of window elapsed, rounded.

**Burn chart (drawer).** x: the current window, start to refill, labelled by weekday; y: 0–100% with gridlines at 0/50/100 and dashed threshold lines at warn and critical (no label on the critical line); dotted even-pace diagonal; the used line (2 px, state colour) with a 10% area fill to now; a dashed projection from now at the current rate to the refill or to 100%; a "Now" marker. Projection sentence: "At this pace it runs out Sun 22:12, 2d 20h before it refills." or "At this pace it lasts until it refills." Built from Rune `Shape` paths (the kit `LineChart` takes only kit tokens).

**Sparkline.** Seven daily-peak bars, 5 wide, 2 gap, height ∝ value (max 16), `muted`, warn/crit bars in their colours.

**Refill lane marker.** 10 dot with a 2 px `bg` halo; renewal: a 10 diamond outlined 1.5 px `ink`. Stale accounts' markers at 40%.

**Calendar.** 7 columns, 34 tall day cells, up to 3 dots per day; today: `sel` fill, `fill-t` 600.

**Buttons.** Height 28 (sm 24), padding 12 (sm 10), radius 6, 500. Default `btn` → hover `btn-h`; primary `pri` / `pri-ink`, one per view (Settings: Add account; confirm panel: Reset now). Disabled 45% opacity. Pending: disabled + label in progress ("Resetting…"). Icon buttons 26 square, `muted` → `ink` on hover, always with an accessible label. Focus: 2 px `fill` ring with a 2 px offset on every control.

**Reset credit.** Collapsed row: "3 reset credits ▸" (the count from the last read). Activating it lists the account's credits (a read, never a spend) and expands to "3 reset credits ▾" over one row per credit, soonest expiry first: "weekly reset, expires Mar 5, 14:00" (clock time on the user's 12/24-hour clock) + "Use" (sm); activating the header again collapses it. Claude lists each reset left on a grant usable now (paused grants are left out); Codex each available credit (kind full). Use opens that credit's inline confirm panel under its row (radius 8, `btn` fill): "Spend your last reset credit to refill Claude Work session and weekly limits now?" / "Spend 1 of 2 reset credits to refill ChatGPT Personal 5-hour and weekly limits now?" with Cancel (back to the list) and Reset now (primary), which spends exactly that credit (Claude grant_id, Codex credit_id). Focus moves to Cancel; Escape cancels the confirm step, then collapses the list. Reset now → "Resetting…" → the rows refill in place and the credit count drops; on failure the panel stays with the error in `crit-t` and a Try again button. Spending always asks first (ADR 0003).

**Login expired.** Under the account header: alert glyph + "Login expired 3h ago" in `crit-t` + "Sign in" (sm). Rows below show the last values at 45%. For a Detected Account the line names the tool: "Login expired 3h ago. Sign in again in Claude Code."; Sign in then offers to add the Account inside Headroom instead (Headroom never refreshes another tool's token, ADR 0003).

**Account row (Settings).** Grip · logo 16 · "Claude · Work" (500) over plan, or the login error in `crit-t` · source badge (Signed in / Detected / Proxy Hub) or Sign in when the login expired · Renewal Date field (132 wide, calendar glyph, "Dec 19, 2026") · More menu (Rename, Hide for a Detected Account, Remove). Drag the grip to reorder; the order is the popup order. A hidden Detected Account leaves the popup, the tray and the Dashboard and stays hidden after a restart; Settings lists hidden accounts at the end, dimmed, with Show.

**Renewal Date field.** Opens Rune's `DatePicker` with a repeat choice (Monthly, Yearly, Once; default Monthly) and Clear; typing accepts "Dec 19", "19 Dec 2026", "2026-12-19" and the locale's numeric form; an ambiguous or yearless entry shows the parsed date before saving. Empty shows "Set date" in `muted`; a cleared date stops its reminders.

**Alerts.** Steppers for "Warn at" (default 80%) and "Critical at" (default 95%), 5-point steps, warn < critical enforced; a 6 tall scale under them shows the bands. Switches: "Notify when a limit crosses a threshold", "Notify when a limit refills", "Notify when a login expires". Select: "Remind me before a renewal" (Off, 1, 3, 7 days before; default 3); a reminder also comes on the day. Each notification is sent once per event.

**General.** "Refresh every" (1, 2, 5, 15, 30 minutes; default 5) · "Launch at login" switch (default on) · "Appearance" System / Light / Dark · "Open Headroom" global shortcut recorder (default ⌘⇧U on macOS, Ctrl+Shift+U on Windows, Ctrl+Alt+U on Linux, where Ctrl+Shift+U is IBus/GTK Unicode input; click and press keys, Backspace or Clear removes it; it toggles the popup from any app, under the tray item, Linux at the screen corner) · "Menu bar" Account chips (pinned first, in pin order; up to 3; a 4th tap is refused with "Unpin one first"; none pinned: the tightest limit).

**Add account sheet.** 480 wide sheet: "Found on this Mac" (detected logins, each "Add", or "Added" when already present; sub-line "read only, Headroom never refreshes it"), "Sign in" (3-column provider grid; Grok Build listed as "Grok Build (formerly Cursor)" in its tooltip), "Proxy Hub" (URL field prefilled with http://127.0.0.1:8317, loopback addresses only in v1, and a management key field; Connect; the key goes to the keychain). Sign in uses each provider's flow: browser OAuth (the sheet waits), device code (the sheet shows the code and a link), or an API key field. Done closes it.

**Switch, segmented control, stepper, chip, badge.** As in the primitives sheet: switch 34 × 20; segmented 24 tall in a 2 pt `btn` track, active segment `raised`; stepper 28 tall; chip 26 pill, pinned chip `sel` + 1 px `fill` edge; badge 11 pt in `btn`.

## States

**Tray popup** (all in the mockup's State picker):

- Populated: "3 limits over 80%" / "Next refill: Claude Work session in 22m".
- Confirm reset: inline panel on the account (above).
- Refreshing: values stay; the refresh glyph spins; footer "Updating…".
- First fetch (no saved data yet, only on the very first run): skeleton % and reset blocks in the real row shapes; "Checking 7 accounts…" / "This takes a few seconds the first time."; tray titles "–". On later launches the popup shows the last saved values at once, in the Refreshing state.
- No accounts: "No accounts yet" / "Headroom found 2 logins on this Mac." with each detected login and Add, then "Add another account" (primary).
- All clear: "All limits under 80%" / the next refill line.
- Offline: "Offline" / "Showing values from 09:41. Retrying every minute."; refresh becomes "Retry now"; rows at 45%; tray titles "–".
- Login expired (per account) and a provider error (per account: "Couldn't read usage: <provider message>. Retrying in 5 min." with Try again) sit on the account, never as a toast.

**Dashboard:** loading (skeleton table rows and lanes in place), populated, no accounts (the popup's empty content centred in the table area), no history yet (sparklines and the burn chart show "History starts now. Charts fill as Headroom records usage."), offline (header context line "Offline · values from 09:41"), drawer open.

**Settings:** Accounts with an expired login, Add account sheet, sign-in pending ("Waiting for you to finish signing in in your browser…" + Cancel in the sheet), sign-in done (the sheet returns to the list with "Added Claude · Personal (Max 20x)"), Proxy Hub connect error inline under the URL ("Couldn't reach the Proxy Hub at that address.").

**Remove account** (More menu): a confirm sheet "Remove Claude · Work? Headroom deletes its saved login from the keychain." with Cancel and Remove; a Detected Account reads "Headroom stops reading this login; the other tool keeps it."

## Copy

- Glossary words in the UI: Account, Provider, Usage Window shown by its provider name (Session, 5-hour, Weekly, Fable weekly, Weekly pool, Included, On-demand, AI credits), Reset Credit ("reset credit"), Renewal Date ("Renews"), Proxy Hub, Detected.
- The UI says "refill" for a Window Reset ("Next refill", "refills in 22m", "Refills" column) and "Renews" for a Renewal Date. Never: quota, bucket, rate limit, top-up, boost, rollover, billing date, expiry.
- Numbers: "% used" everywhere; the tray shows % used, never % left.
- Countdowns: "22m", "1h 48m", "3d 22h"; clock times 24 h ("Thu 09:00") following the system's 12/24 h setting; dates "Dec 19" / "Dec 19, 2026" via the system locale.
- Exact strings: "N limits over 80%" (threshold follows the setting), "All limits under 80%", "Next refill: <Provider> <Account> <window> in <countdown>", "Updated 1m ago", "Updating…", "Checking N accounts…", "Login expired 3h ago", "Sign in", "N reset credits ▸", "Use", "Reset now", "Resetting…", "Add account", "Add another account", "Refills and renewals, next 7 days", "All limits", "Renewals".

## App icon

Concept **Tide**: the icon body is the tank. Lit Azure liquid fills it to 65%; the near-black glass above the surface is the headroom. The surface is a white line with a soft glow that curves up where it meets the walls (meniscus). Masters: `assets/icon/headroom.svg` (64 px and up) and `assets/icon/headroom-small.svg` (16–32 px: thicker surface line and rim); `scripts/icon-render.sh` makes every raster.

- Grid: 1024 canvas, 824 continuous-corner body at 100,100. Its own drop shadow (y 12, blur 14, black 38%; y 2, blur 2, 25%).
- Body: `#1c1f26` → `#0d0f13` → `#08090c` top to bottom. Liquid ("Deep"): `#c4e1ff` at the surface → `#5ca3ec` → `#1b77c8` → `#0a3f7d` → `#071a33`, lit again at the floor (`#0b3a72` plus a `#c4e1ff` floor glow). Rim: 4.5 px inside the body, white 75% at the top, `#c4e1ff` where the liquid meets the wall and at the floor.
- Every light stays inside the body. macOS 26 and later put an icon with pixels outside its rounded rectangle on a grey plate; a legacy .icns on the 824 grid shows without the plate and is remasked to the system's rounder corner (tested through NSWorkspace on macOS 27.0).
- The tray glyph is separate and unchanged (Layout, Tray).

## Open for the build

- **Spec alignment.** docs/spec.md stories 2–3 describe the Pinned Accounts text and the tightest fallback (owner, 2026-12-06). The mockups use Gemini as example data; v1 drops Gemini (docs/spec.md), so in v1 it is absent, and nothing in the layout depends on it.

- Rune facts here were read at anomalyco/rune `1dbdfec` (dev, 2026-12-06); the app pins `a4221e7e` (AGENTS.md). Re-check per-element vibrancy, several live `Tray`s, `DatePicker` and font registration at the pinned rev before relying on them.
- Rune draws tray titles only on macOS and Linux; Headroom rasterises the Windows digits itself (tray.rs `percent_pixels`, a 3 × 5 pixel font into a 32 × 32 RGBA `TrayIcon`).
- Whether a tray-only Rune app receives light/dark changes before any window opens is unverified (the researcher found the change arrives as a window event); verify on first build, else re-read `system_dark()` on popup open.
- The Linux popup corner fallback (ADR 0001) needs a choice of corner per desktop.
- Provider data shapes are read from undocumented endpoints and change often; the row component must take any label, any window length and an optional value ("1,128 of 1,500"), and hide the pace tick when the provider gives no window length (Gemini quota buckets).
- Claude's separate weekly Opus limit is unconfirmed; the row model already covers any number of windows per account.

## Craft notes

- Laws-of-UX audit (navigation, forms, actions, feedback, errors, copy): one primary action per view; destructive Remove sits in the More menu and asks with the object named; reset credits confirm with the object and scale; errors stay on the account they belong to; the first fetch uses a skeleton (1–4 s), refresh an in-control spinner; the Renewal Date field accepts typed dates; detected logins prefill Add account.
- Prototype rounds and screenshots: `~/.pi/artifacts/design/headroom/` (not in the repo).

References: none. dmd retrieval returned no style that fits a tray utility; reference products studied: OpenUsage, CodexBar, ClaudeBar, Claude Usage Tracker, AIUsageBar (facts in the session's research brief).

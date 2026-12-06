# Usage Feed

A local, read-only JSON copy of Headroom's current usage data for other tools on the same machine
(herdr first). Headroom writes it after every usage read; other tools only read it. Written by the
`headroom-feed` crate (ADR 0004). This file is the contract: a breaking change bumps
`schema_version`.

## Path

`usage-feed.json` in Headroom's app data directory (bundle id `io.github.fasalzein.headroom`):

| OS | Path |
| --- | --- |
| macOS | `~/Library/Application Support/io.github.fasalzein.headroom/usage-feed.json` |
| Windows | `%APPDATA%\io.github.fasalzein.headroom\usage-feed.json` |
| Linux | `$XDG_DATA_HOME/io.github.fasalzein.headroom/usage-feed.json` (default `~/.local/share/...`) |

When Headroom runs with `RUNE_DIRS_ROOT=<root>` (tests, isolated runs) the file is at
`<root>/data/io.github.fasalzein.headroom/usage-feed.json`.

## Guarantees

- **Never torn.** Every write uses a new temporary file of its own in the same directory, flushes
  it, then renames it over `usage-feed.json`; writes inside Headroom run one at a time. A reader sees
  the previous or the new document, never part of one. Ignore files named `.usage-feed.json.*.tmp`.
- **Windows readers.** Open the file, read it whole and close it at once. A reader that keeps it open
  without delete sharing (`FILE_SHARE_DELETE`, which Python's `open()` does not set) blocks the
  rename; Headroom retries for about a second, then skips that write and tries again at the next
  refresh.
- **User-only.** On macOS and Linux the file mode is `0600`. On Windows the file inherits the ACL
  of the user's `%APPDATA%` folder.
- **No secrets.** The feed never contains tokens, API keys or Proxy Hub secrets.
- **Freshness.** Headroom writes the feed once at launch and after every refresh. A missing file means
  Headroom has not run yet for this user. Use `generated_at` and each Account's `last_read_at` to judge age.

## Schema (version 1)

All times are RFC 3339 in UTC with second precision, such as `2026-12-05T23:06:29Z`.

```json
{
  "schema_version": 1,
  "generated_at": "2026-12-05T23:11:53Z",
  "accounts": [
    {
      "id": "codex:acct-123",
      "provider": "codex",
      "label": "someone@example.com",
      "source": "detected",
      "subscription": "plus",
      "renewal_date": null,
      "status": "ok",
      "last_read_at": "2026-12-05T23:11:53Z",
      "windows": [
        {
          "id": "codex:primary",
          "label": "5-hour",
          "percent_used": 42.0,
          "resets_at": "2026-12-06T02:23:37Z",
          "duration_secs": 18000
        }
      ],
      "reset_credits": null
    }
  ]
}
```

| Field | Type | Meaning |
| --- | --- | --- |
| `schema_version` | integer | Always present. `1` for this schema. A reader rejects a version it does not know. |
| `generated_at` | time | When Headroom wrote this file. |
| `accounts` | array | One entry per Account, grouped by Provider in read order. |
| `accounts[].id` | string | Stable Account id: `<provider>:<Provider account id>`, or `<provider>:<label>` when the login has no account id. A login that exists but cannot be read has its file path as label, so its id is `<provider>:<login file path>`; that id changes once the login reads again. |
| `accounts[].provider` | string | Provider key: `codex` (more Providers add keys such as `claude`, `cursor`, `copilot`). |
| `accounts[].label` | string | The login label, such as the e-mail. |
| `accounts[].source` | string | Account Source: `signed_in`, `detected` or `proxy_hub`. |
| `accounts[].subscription` | string or null | Subscription name where the Provider reports it. |
| `accounts[].renewal_date` | time or null | Renewal Date when the user set one. |
| `accounts[].status` | string | `ok`, `stale` (last read failed, such as a network failure), `backing_off` (HTTP 429), `login_broken`, `unexpected_response` (the Provider's endpoint changed), `disabled` (the login is switched off where it is kept, such as a disabled Proxy Hub auth file). |
| `accounts[].last_read_at` | time or null | Last successful read; null when there is none. |
| `accounts[].windows` | array | Usage Windows of the last successful read; empty when there is none. |
| `windows[].id` | string | Stable window id within the Provider, such as `codex:primary`. |
| `windows[].label` | string | Human label, such as `5-hour` or `Weekly`. |
| `windows[].percent_used` | number | Percent used, 0–100. |
| `windows[].resets_at` | time or null | Window Reset time when the Provider reports one. Also null when the Provider reports a time RFC 3339 cannot carry (outside years 0000–9999); the rest of the feed is still written. A window whose `resets_at` has passed no longer holds a current percentage. |
| `windows[].duration_secs` | integer or null | The window's span in seconds, where known. |
| `accounts[].reset_credits` | integer or null | Available Reset Credits; null when the Provider has none or Headroom does not read them. |

Fields may be added within a schema version; readers ignore fields they do not know. New values of
`status` and `source` may also be added within a schema version: a reader treats an unknown
`status` like `stale` (the data may be old) and shows an unknown `source` as it is, and never
rejects the document for either. Renaming or removing a field or a value bumps `schema_version`.

The documented example above is checked byte for byte against what Headroom writes
(crates/feed/tests/feed_contract.rs).

## Current gaps (schema 1)

- `renewal_date` is always null: Renewal Dates are stored (local state store) but not yet written
  to the feed.
- `reset_credits` is filled for Claude Accounts (available cedar_ember grants); other Providers send null until
  their Reset Credits are read.
- `last_read_at` is null for a failed read even when an earlier read succeeded: the stored last
  Snapshot is not yet merged into the feed.

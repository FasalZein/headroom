//! The Usage Feed's JSON contract (docs/usage-feed.md) checked at the JSON level, never through
//! the crate's own types: key names, enum strings, and null versus a missing key. Example-based on
//! purpose: the contract is a fixed document, so the expected values are the documented example
//! and hand-written JSON, which no property or differential test can stand in for.

use std::path::PathBuf;

use headroom_core::{
    AccountSnapshot, AccountSource, AccountStatus, DetectionError, Percent, ProviderError, ProviderId, Snapshot,
    UnixTime, UsageReport, UsageWindow,
};
use headroom_feed::Feed;
use serde_json::{Value, json};

/// 2026-12-05T23:11:53Z, the documented example's `generated_at` and `last_read_at`.
const TAKEN_AT: i64 = 1_796_512_313;
/// 2026-12-06T02:23:37Z, the documented example's `resets_at`.
const RESETS_AT: i64 = 1_796_523_817;

fn feed_json(accounts: Vec<AccountSnapshot>) -> Value {
    let snap = Snapshot {
        taken_at: UnixTime(TAKEN_AT),
        accounts,
    };
    let text = Feed::from_snapshot(&snap, UnixTime(TAKEN_AT))
        .expect("times in range")
        .to_json();
    serde_json::from_str(&text).expect("the feed is JSON")
}

/// The first ```json block of docs/usage-feed.md.
fn documented_example() -> Value {
    let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/usage-feed.md"))
        .expect("docs/usage-feed.md")
        // A Windows checkout may have CRLF line ends.
        .replace("\r\n", "\n");
    let start = doc.find("```json\n").expect("the doc has a json example") + "```json\n".len();
    let len = doc[start..].find("```").expect("the json example ends");
    serde_json::from_str(&doc[start..start + len]).expect("the documented example is JSON")
}

// Requirement: the Snapshot behind the documented example gives exactly the documented JSON.
#[test]
fn documented_example_is_what_headroom_writes() {
    let written = feed_json(vec![AccountSnapshot {
        id: "codex:acct-123".into(),
        provider: ProviderId::Codex,
        source: AccountSource::Detected,
        label: "someone@example.com".into(),
        status: AccountStatus::Ok(UsageReport {
            reset_credits: None,
            subscription: Some("plus".into()),
            balances: Vec::new(),
            windows: vec![UsageWindow {
                id: "codex:primary".into(),
                label: "5-hour".into(),
                percent_used: Percent::clamped(42.0).expect("finite"),
                resets_at: Some(UnixTime(RESETS_AT)),
                duration_secs: Some(18_000),
            }],
        }),
    }]);
    assert_eq!(written, documented_example());
}

fn failed(id: &str, source: AccountSource, status: AccountStatus) -> AccountSnapshot {
    AccountSnapshot {
        id: id.into(),
        provider: ProviderId::Codex,
        source,
        label: "someone@example.com".into(),
        status,
    }
}

/// A documented Account object with no successful read: every nullable key present as null.
fn no_read(id: &str, source: &str, status: &str) -> Value {
    json!({
        "id": id,
        "provider": "codex",
        "label": "someone@example.com",
        "source": source,
        "subscription": null,
        "renewal_date": null,
        "status": status,
        "last_read_at": null,
        "windows": [],
        "reset_credits": null
    })
}

// Requirement: each documented status and source string, and every nullable key written as null
// (never left out) when an Account has no successful read.
#[test]
fn failed_reads_use_documented_strings_and_explicit_nulls() {
    let codex = ProviderId::Codex;
    let written = feed_json(vec![
        failed(
            "codex:a",
            AccountSource::SignedIn,
            AccountStatus::Failed(ProviderError::Network {
                provider: codex,
                url: "https://example.com".into(),
                reason: "offline".into(),
            }),
        ),
        failed(
            "codex:b",
            AccountSource::ProxyHub,
            AccountStatus::Failed(ProviderError::BackingOff {
                provider: codex,
                retry_after_secs: Some(60),
            }),
        ),
        failed(
            "codex:c",
            AccountSource::Detected,
            AccountStatus::Failed(ProviderError::LoginBroken {
                provider: codex,
                reason: "expired".into(),
            }),
        ),
        failed(
            "codex:d",
            AccountSource::Detected,
            AccountStatus::Failed(ProviderError::UnexpectedResponse {
                provider: codex,
                url: "https://example.com".into(),
                reason: "new shape".into(),
            }),
        ),
        failed(
            "codex:e",
            AccountSource::Detected,
            AccountStatus::Unreadable(DetectionError {
                provider: codex,
                source: PathBuf::from("/home/me/.codex/auth.json"),
                reason: "not JSON".into(),
            }),
        ),
    ]);
    let expected = json!({
        "schema_version": 1,
        "generated_at": "2026-12-05T23:11:53Z",
        "accounts": [
            no_read("codex:a", "signed_in", "stale"),
            no_read("codex:b", "proxy_hub", "backing_off"),
            no_read("codex:c", "detected", "login_broken"),
            no_read("codex:d", "detected", "unexpected_response"),
            no_read("codex:e", "detected", "login_broken"),
        ]
    });
    assert_eq!(written, expected);
}

// Requirement: a window without a reset time or duration carries both keys as null.
#[test]
fn window_without_reset_or_duration_has_explicit_nulls() {
    let written = feed_json(vec![AccountSnapshot {
        id: "codex:acct-123".into(),
        provider: ProviderId::Codex,
        source: AccountSource::Detected,
        label: "someone@example.com".into(),
        status: AccountStatus::Ok(UsageReport {
            reset_credits: None,
            subscription: None,
            balances: Vec::new(),
            windows: vec![UsageWindow {
                id: "codex:secondary".into(),
                label: "Weekly".into(),
                percent_used: Percent::clamped(7.5).expect("finite"),
                resets_at: None,
                duration_secs: None,
            }],
        }),
    }]);
    assert_eq!(
        written["accounts"][0]["windows"][0],
        json!({"id": "codex:secondary", "label": "Weekly", "percent_used": 7.5, "resets_at": null, "duration_secs": null})
    );
    assert_eq!(written["accounts"][0]["subscription"], Value::Null);
    assert!(
        written["accounts"][0]
            .as_object()
            .expect("object")
            .contains_key("subscription")
    );
}

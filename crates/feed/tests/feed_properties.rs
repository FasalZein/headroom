//! Property tests (Hegel) for the Usage Feed (ticket #5): Snapshot -> feed JSON -> parsed feed
//! preserves every field, and the schema version is always present.

use std::path::PathBuf;

use chrono::DateTime;
use headroom_core::{
    AccountSnapshot, AccountSource, AccountStatus, Balance, DetectionError, Percent, ProviderError, ProviderId,
    Snapshot, UnixTime, UsageReport, UsageWindow,
};
use headroom_feed::{Feed, FeedSource, FeedStatus, SCHEMA_VERSION};
use hegel::TestCase;
use hegel::generators as gs;

// Times RFC 3339 can carry: years 0000-9999.
const MIN_T: i64 = -62_167_219_200;
const MAX_T: i64 = 253_402_300_799;

fn time(tc: &TestCase) -> UnixTime {
    UnixTime(tc.draw(gs::integers::<i64>().min_value(MIN_T).max_value(MAX_T)))
}

fn opt<T>(tc: &TestCase, f: impl FnOnce(&TestCase) -> T) -> Option<T> {
    tc.draw(gs::booleans()).then(|| f(tc))
}

fn window(tc: &TestCase) -> UsageWindow {
    UsageWindow {
        id: tc.draw(gs::text()),
        label: tc.draw(gs::text()),
        percent_used: Percent::clamped(tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false)))
            .expect("finite"),
        resets_at: opt(tc, time),
        duration_secs: opt(tc, |tc| tc.draw(gs::integers::<u64>())),
    }
}

/// Every Provider with its feed key, written out from docs/usage-feed.md and the Account id
/// format in AGENTS.md (an independent table, not `ProviderId::key`).
const PROVIDER_KEYS: [(ProviderId, &str); 12] = [
    (ProviderId::Codex, "codex"),
    (ProviderId::Cursor, "cursor"),
    (ProviderId::Copilot, "copilot"),
    (ProviderId::Ollama, "ollama"),
    (ProviderId::OpenRouter, "openrouter"),
    (ProviderId::Zai, "zai"),
    (ProviderId::Claude, "claude"),
    (ProviderId::Grok, "grok"),
    (ProviderId::Amp, "amp"),
    (ProviderId::Muse, "muse"),
    (ProviderId::OpenCode, "opencode"),
    (ProviderId::Devin, "devin"),
];

fn provider(tc: &TestCase) -> ProviderId {
    tc.draw(gs::sampled_from(
        PROVIDER_KEYS.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
    ))
}

fn balance(tc: &TestCase) -> Balance {
    Balance {
        id: tc.draw(gs::text()),
        label: tc.draw(gs::text()),
        remaining_usd: tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false)),
        limit_usd: opt(tc, |tc| {
            tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false))
        }),
    }
}

fn status(tc: &TestCase, provider: ProviderId) -> AccountStatus {
    match tc.draw(gs::integers::<u8>().max_value(6)) {
        0 => AccountStatus::Ok(UsageReport {
            reset_credits: opt(tc, |tc| tc.draw(gs::integers::<u32>())),
            subscription: opt(tc, |tc| tc.draw(gs::text())),
            balances: (0..tc.draw(gs::integers::<usize>().max_value(3)))
                .map(|_| balance(tc))
                .collect(),
            windows: (0..tc.draw(gs::integers::<usize>().max_value(4)))
                .map(|_| window(tc))
                .collect(),
        }),
        1 => AccountStatus::Failed(ProviderError::LoginBroken {
            provider,
            reason: tc.draw(gs::text()),
        }),
        2 => AccountStatus::Failed(ProviderError::BackingOff {
            provider,
            retry_after_secs: opt(tc, |tc| tc.draw(gs::integers::<u64>())),
        }),
        3 => AccountStatus::Failed(ProviderError::Network {
            provider,
            url: tc.draw(gs::text()),
            reason: tc.draw(gs::text()),
        }),
        4 => AccountStatus::Failed(ProviderError::UnexpectedResponse {
            provider,
            url: tc.draw(gs::text()),
            reason: tc.draw(gs::text()),
        }),
        5 => AccountStatus::Disabled {
            reason: tc.draw(gs::text()),
        },
        _ => AccountStatus::Unreadable(DetectionError {
            provider,
            source: PathBuf::from(tc.draw(gs::text())),
            reason: tc.draw(gs::text()),
        }),
    }
}

fn snapshot(tc: &TestCase) -> Snapshot {
    Snapshot {
        taken_at: time(tc),
        accounts: (0..tc.draw(gs::integers::<usize>().max_value(4)))
            .map(|_| {
                let provider = provider(tc);
                AccountSnapshot {
                    id: tc.draw(gs::text()),
                    provider,
                    source: tc.draw(gs::sampled_from(vec![
                        AccountSource::SignedIn,
                        AccountSource::Detected,
                        AccountSource::ProxyHub,
                    ])),
                    label: tc.draw(gs::text()),
                    status: status(tc, provider),
                }
            })
            .collect(),
    }
}

fn parse_time(s: &str) -> UnixTime {
    assert!(s.ends_with('Z'), "not UTC: {s}");
    UnixTime(DateTime::parse_from_rfc3339(s).expect("RFC 3339").timestamp())
}

// Requirement: Snapshot -> feed JSON -> parsed feed preserves every field of every Account.
#[hegel::test]
fn feed_round_trip_preserves_every_field(tc: TestCase) {
    let snap = snapshot(&tc);
    let now = time(&tc);
    let feed = Feed::from_snapshot(&snap, now).expect("times in range");
    let parsed: Feed = serde_json::from_str(&feed.to_json()).expect("valid feed JSON");
    assert_eq!(parsed, feed);

    assert_eq!(parsed.schema_version, SCHEMA_VERSION);
    assert_eq!(parse_time(&parsed.generated_at), now);
    assert_eq!(parsed.accounts.len(), snap.accounts.len());
    for (f, a) in parsed.accounts.iter().zip(&snap.accounts) {
        assert_eq!(f.id, a.id);
        let key = PROVIDER_KEYS
            .iter()
            .find(|(p, _)| *p == a.provider)
            .map(|(_, k)| *k)
            .expect("every Provider is in the key table");
        assert_eq!(f.provider, key);
        assert_eq!(f.label, a.label);
        let source = match a.source {
            AccountSource::SignedIn => FeedSource::SignedIn,
            AccountSource::Detected => FeedSource::Detected,
            AccountSource::ProxyHub => FeedSource::ProxyHub,
        };
        assert_eq!(f.source, source);
        // renewal_date is left unconstrained here: the feed does not carry Renewal Dates yet (#28).
        let credits = match &a.status {
            AccountStatus::Ok(r) => r.reset_credits,
            _ => None,
        };
        assert_eq!(f.reset_credits, credits);
        let expected_status = match &a.status {
            AccountStatus::Ok(_) => FeedStatus::Ok,
            AccountStatus::Failed(ProviderError::LoginBroken { .. }) | AccountStatus::Unreadable(_) => {
                FeedStatus::LoginBroken
            }
            AccountStatus::Failed(ProviderError::BackingOff { .. }) => FeedStatus::BackingOff,
            AccountStatus::Failed(ProviderError::Network { .. }) => FeedStatus::Stale,
            AccountStatus::Failed(ProviderError::UnexpectedResponse { .. }) => FeedStatus::UnexpectedResponse,
            AccountStatus::Disabled { .. } => FeedStatus::Disabled,
        };
        assert_eq!(f.status, expected_status);
        match &a.status {
            AccountStatus::Ok(report) => {
                assert_eq!(f.subscription, report.subscription);
                assert_eq!(f.last_read_at.as_deref().map(parse_time), Some(snap.taken_at));
                assert_eq!(f.windows.len(), report.windows.len());
                for (fw, w) in f.windows.iter().zip(&report.windows) {
                    assert_eq!(fw.id, w.id);
                    assert_eq!(fw.label, w.label);
                    assert_eq!(fw.percent_used.to_bits(), w.percent_used.value().to_bits());
                    assert_eq!(fw.resets_at.as_deref().map(parse_time), w.resets_at);
                    assert_eq!(fw.duration_secs, w.duration_secs);
                }
            }
            _ => {
                assert_eq!(f.subscription, None);
                assert_eq!(f.last_read_at, None);
                assert!(f.windows.is_empty());
            }
        }
    }
}

// Requirement: a Window Reset time RFC 3339 cannot carry (outside years 0000-9999) becomes null for
// that window only; the feed is still written with every Account and window (review finding, #5).
#[hegel::test]
fn unrepresentable_reset_time_is_null_not_a_failed_feed(tc: TestCase) {
    let resets_at = UnixTime(tc.draw(gs::integers::<i64>()));
    let taken_at = time(&tc);
    let snap = Snapshot {
        taken_at,
        accounts: vec![AccountSnapshot {
            id: "codex:acct-1".into(),
            provider: ProviderId::Codex,
            source: AccountSource::Detected,
            label: "me@example.com".into(),
            status: AccountStatus::Ok(UsageReport {
                reset_credits: None,
                subscription: None,
                balances: Vec::new(),
                windows: vec![UsageWindow {
                    id: "codex:primary".into(),
                    label: "5-hour".into(),
                    percent_used: Percent::clamped(10.0).expect("finite"),
                    resets_at: Some(resets_at),
                    duration_secs: None,
                }],
            }),
        }],
    };
    let feed = Feed::from_snapshot(&snap, taken_at).expect("an odd reset time never fails the feed");
    let w = &feed.accounts[0].windows;
    assert_eq!(w.len(), 1);
    let in_range = (MIN_T..=MAX_T).contains(&resets_at.0);
    assert_eq!(w[0].resets_at.as_deref().map(parse_time), in_range.then_some(resets_at));
}

// Requirement: every feed document carries its schema version at the top level.
#[hegel::test]
fn schema_version_is_always_present(tc: TestCase) {
    let snap = snapshot(&tc);
    let feed = Feed::from_snapshot(&snap, time(&tc)).expect("times in range");
    let value: serde_json::Value = serde_json::from_str(&feed.to_json()).expect("valid JSON");
    assert_eq!(value["schema_version"], serde_json::json!(SCHEMA_VERSION));
}

//! Devin GetUserStatus mapper vs recorded responses (ticket #16), differential against hand-checked
//! expected reports (`*.expected.json`): shares are reported as "remaining" and shown as used
//! (100 − remaining), int64 resets arrive as strings, a quota with a reset and no share is used up,
//! a hidden daily quota fills the Weekly window, the overage balance is micros → dollars, never
//! negative. Shapes from OpenUsage 98d8243 DevinUsageMapperTests (no live Devin login on this Mac).

use headroom_core::{ProviderError, UsageReport};
use headroom_providers::devin::{identity, map_user_status};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/devin/{name}", env!("CARGO_MANIFEST_DIR"))).expect("fixture")
}

#[test]
fn recorded_responses_map_to_the_hand_checked_usage_windows() {
    for name in ["full", "hidden_daily", "weekly_used_up", "negative_balance", "no_quota"] {
        let got = map_user_status(&fixture(&format!("{name}.json")), "u").unwrap();
        let want: UsageReport = serde_json::from_slice(&fixture(&format!("{name}.expected.json"))).unwrap();
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn an_unreadable_share_or_a_missing_user_status_is_an_unexpected_response() {
    for body in [
        r#"{"userStatus":{"planStatus":{"dailyQuotaRemainingPercent":"abc"}}}"#,
        r#"{"userStatus":{"planStatus":{"weeklyQuotaRemainingPercent":true}}}"#,
        r#"{"userStatus":{"planStatus":{"weeklyQuotaResetAtUnix":{}}}}"#,
        r#"{"code":"internal"}"#,
        "not json",
    ] {
        let err = map_user_status(body.as_bytes(), "https://s/x").unwrap_err();
        assert!(
            matches!(err, ProviderError::UnexpectedResponse { .. }),
            "{body}: {err:?}"
        );
    }
}

#[test]
fn identity_is_the_email_with_the_team() {
    assert_eq!(
        identity(&fixture("full.json")).unwrap(),
        ("dev@example.com".to_string(), "dev@example.com/team_42".to_string())
    );
    assert_eq!(
        identity(&fixture("hidden_daily.json")).unwrap(),
        ("dev@example.com".to_string(), "dev@example.com".to_string())
    );
    assert!(identity(br#"{"userStatus":{}}"#).is_err());
}

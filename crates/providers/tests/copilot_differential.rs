//! Differential test (ticket #8): the Copilot mapper against recorded copilot_internal/user answers,
//! with expected values worked out by hand from each body (fixtures/copilot/README.md). The live
//! answer's Credits row was compared with GitHub's Copilot settings page (OWNER-STEPS in the report).

use headroom_core::{ProviderError, UnixTime};
use headroom_providers::copilot::map_usage;

const URL: &str = "https://api.github.com/copilot_internal/user";

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/copilot/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// (id, label, percent used, Window Reset) of one window.
type Row = (String, String, f64, Option<i64>);

/// The Subscription name and each window's row, in order.
fn rows(name: &str) -> (Option<String>, Vec<Row>) {
    let report = map_usage(&fixture(name), URL).unwrap();
    let rows = report
        .windows
        .iter()
        .map(|w| {
            (
                w.id.clone(),
                w.label.clone(),
                w.percent_used.value(),
                w.resets_at.map(|t| t.0),
            )
        })
        .collect();
    (report.subscription, rows)
}

// 2027-01-01T00:00:00Z, 2026-12-01T00:00:00Z, 2026-12-20T00:00:00Z.
const JAN_1_2027: i64 = 1_798_761_600;
// 2026-01-01 is 1_767_225_600; Dec 1 is 334 days later, Dec 20 is 353 days later.
const DEC_1_2026: i64 = 1_796_083_200;
const DEC_20_2026: i64 = 1_797_724_800;

#[test]
fn live_individual_answer_maps_to_one_credits_window() {
    // Credits: percent_remaining 100 -> 0 % used; chat and completions are unlimited (no window).
    let (plan, rows) = rows("individual-education-live.json");
    assert_eq!(plan.as_deref(), Some("Individual"));
    assert_eq!(
        rows,
        vec![("copilot:credits".into(), "Credits".into(), 0.0, Some(JAN_1_2027))]
    );
}

#[test]
fn paid_plan_reports_credits_used_and_skips_unlimited_quotas() {
    // 100 - 25.1666… = 74.8333…; chat unlimited, completions entitlement -1 (GitHub's unlimited).
    let (plan, rows) = rows("pro-partial.json");
    assert_eq!(plan.as_deref(), Some("Individual Pro"));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "copilot:credits");
    assert!((rows[0].2 - 74.833_333_333_333_33).abs() < 1e-9, "{}", rows[0].2);
    assert_eq!(rows[0].3, Some(DEC_1_2026));
}

#[test]
fn free_plan_reports_chat_and_completions_from_limited_quotas() {
    // chat: (50 - 40) / 50 = 20 %; completions: (2000 - 1500) / 2000 = 25 %.
    let (plan, rows) = rows("free-limited.json");
    assert_eq!(plan.as_deref(), Some("Free"));
    assert_eq!(
        rows,
        vec![
            ("copilot:chat".into(), "Chat".into(), 20.0, Some(DEC_20_2026)),
            (
                "copilot:completions".into(),
                "Completions".into(),
                25.0,
                Some(DEC_20_2026)
            ),
        ]
    );
}

#[test]
fn answer_without_any_quota_is_an_unexpected_response() {
    let err = map_usage(br#"{"copilot_plan":"individual"}"#, URL).unwrap_err();
    assert!(
        matches!(err, ProviderError::UnexpectedResponse { ref reason, .. } if reason.contains("quota_snapshots")),
        "{err}"
    );
}

#[test]
fn token_based_billing_seat_without_quota_has_no_windows() {
    let report = map_usage(br#"{"copilot_plan":"business","token_based_billing":true}"#, URL).unwrap();
    assert_eq!(report.subscription.as_deref(), Some("Business"));
    assert!(report.windows.is_empty());
    let _ = UnixTime(0);
}

//! Property tests (Hegel) for the Grok (xAI) billing mapper (ticket #14): for any currentPeriod
//! whose end is after its start, the one Usage Window resets at the period end and spans end − start;
//! a period that does not move forward is an unexpected response; percent used is clamped to 0–100.

use chrono::{DateTime, FixedOffset};
use headroom_core::{ProviderError, UnixTime};
use headroom_providers::grok::map_billing;
use hegel::TestCase;
use hegel::generators as gs;
use serde_json::json;

/// An RFC 3339 time for `secs` (+ `micros`) at a UTC offset of `offset_min` minutes, as xAI writes them.
fn rfc3339(secs: i64, micros: u32, offset_min: i32) -> String {
    let offset = FixedOffset::east_opt(offset_min * 60).unwrap();
    DateTime::from_timestamp(secs, micros * 1000)
        .unwrap()
        .with_timezone(&offset)
        .to_rfc3339()
}

#[hegel::test(test_cases = 2000)]
fn window_reset_is_period_end_and_span_is_end_minus_start(tc: TestCase) {
    let start = tc.draw(gs::integers::<i64>().min_value(0).max_value(4_000_000_000));
    let len = tc.draw(gs::integers::<i64>().min_value(-400 * 86_400).max_value(400 * 86_400));
    let end = start + len;
    let micros = tc.draw(gs::integers::<u32>().max_value(999_999));
    let offset = tc.draw(gs::integers::<i32>().min_value(-14 * 60).max_value(14 * 60));
    let kind = tc.draw(gs::sampled_from(vec![
        "USAGE_PERIOD_TYPE_WEEKLY",
        "USAGE_PERIOD_TYPE_MONTHLY",
        "USAGE_PERIOD_TYPE_SOMETHING_NEW",
    ]));
    let body = json!({"config": {"creditUsagePercent": 40, "currentPeriod": {
        "type": kind, "start": rfc3339(start, micros, offset), "end": rfc3339(end, micros, offset)}}});
    let result = map_billing(body.to_string().as_bytes(), "prop");
    if end <= start {
        match result {
            Err(ProviderError::UnexpectedResponse { reason, .. }) => assert!(reason.contains("currentPeriod")),
            other => panic!("period {start}..{end}: expected unexpected response, got {other:?}"),
        }
        return;
    }
    let report = result.unwrap();
    assert_eq!(report.windows.len(), 1);
    let w = &report.windows[0];
    assert_eq!(w.resets_at, Some(UnixTime(end)));
    assert_eq!(w.duration_secs, Some(len as u64));
}

#[hegel::test(test_cases = 1000)]
fn percent_used_is_credit_usage_clamped(tc: TestCase) {
    let used = tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false));
    let body = json!({"config": {"creditUsagePercent": used, "currentPeriod": {
        "type": "USAGE_PERIOD_TYPE_WEEKLY", "start": "2026-12-01T00:00:00Z", "end": "2026-12-08T00:00:00Z"}}});
    let report = map_billing(body.to_string().as_bytes(), "prop").unwrap();
    assert_eq!(report.windows[0].percent_used.value(), used.clamp(0.0, 100.0));
}

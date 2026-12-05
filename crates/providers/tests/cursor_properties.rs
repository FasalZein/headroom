//! Property tests (Hegel) for the Cursor (Grok Build) mapper (ticket #9): the Window Reset is the
//! billing period end, the period length is end − start (one month without a usable start), and
//! percent used is used / limit × 100 clamped to 0–100, with no meter for a limit that is not positive.

use headroom_core::UnixTime;
use headroom_providers::cursor::{CurrentPeriod, billing_period, map_current_period, percent_of};
use hegel::TestCase;
use hegel::generators as gs;
use serde_json::json;

const MONTH_SECS: u64 = 30 * 24 * 3600;

#[hegel::test(test_cases = 2000)]
fn window_reset_is_period_end_and_length_is_end_minus_start(tc: TestCase) {
    let start_s = tc.draw(gs::integers::<i64>().min_value(0).max_value(4_000_000_000));
    let len_s = tc.draw(gs::integers::<i64>().min_value(-100).max_value(400 * 86_400));
    let end_s = start_s + len_s;
    let (reset, secs) = billing_period(Some(start_s as f64 * 1000.0), Some(end_s as f64 * 1000.0));
    assert_eq!(reset, Some(UnixTime(end_s)));
    if len_s > 0 {
        assert_eq!(secs, len_s as u64);
    } else {
        assert_eq!(secs, MONTH_SECS);
    }
}

#[hegel::test(test_cases = 2000)]
fn percent_is_used_over_limit_clamped(tc: TestCase) {
    let used = tc.draw(gs::integers::<i64>().min_value(-1_000_000).max_value(10_000_000));
    let limit = tc.draw(gs::integers::<i64>().min_value(-1_000).max_value(10_000_000));
    let body = json!({
        "billingCycleStart": "1764547200000",
        "billingCycleEnd": "1767225600000",
        "planUsage": {"totalSpend": used, "limit": limit},
        "enabled": true
    })
    .to_string();
    let got = map_current_period(body.as_bytes(), "u").unwrap();
    if limit <= 0 {
        assert_eq!(percent_of(used as f64, limit as f64), None);
        assert_eq!(got, CurrentPeriod::NeedsSummary);
        return;
    }
    let CurrentPeriod::Report(report) = got else {
        panic!("expected a report")
    };
    let expected = (used as f64 / limit as f64 * 100.0).clamp(0.0, 100.0);
    let w = &report.windows[0];
    assert_eq!(w.id, "cursor:total");
    assert_eq!(w.percent_used.value(), expected);
    assert_eq!(w.resets_at, Some(UnixTime(1_767_225_600)));
}

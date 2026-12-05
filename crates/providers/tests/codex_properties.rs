//! Property tests (Hegel) for the Codex mapper's normalisation (ticket #2): percent used is
//! clamped to 0–100 and the Window Reset time is preserved for any recorded-shape response.

use headroom_providers::codex::map_usage;
use hegel::TestCase;
use hegel::generators as gs;

#[hegel::test]
fn mapped_percent_is_clamped_and_reset_preserved(tc: TestCase) {
    let used = tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false));
    let reset = tc.draw(gs::integers::<i64>().min_value(-(1 << 52)).max_value(1 << 52));
    let seconds = tc.draw(gs::integers::<u32>());
    let body = serde_json::json!({
        "rate_limit": { "primary_window": { "used_percent": used, "limit_window_seconds": seconds, "reset_at": reset } }
    });
    let report = map_usage(body.to_string().as_bytes(), "generated").expect("valid shape maps");
    assert_eq!(report.windows.len(), 1);
    let w = &report.windows[0];
    assert!(
        (0.0..=100.0).contains(&w.percent_used.value()),
        "{used} -> {}",
        w.percent_used.value()
    );
    assert_eq!(w.resets_at.map(|t| t.0), Some(reset));
}

#[hegel::test]
fn non_numeric_percent_is_an_unexpected_response(tc: TestCase) {
    let s = tc.draw(gs::text());
    let body = serde_json::json!({ "rate_limit": { "primary_window": { "used_percent": s } } });
    assert!(map_usage(body.to_string().as_bytes(), "generated").is_err());
}

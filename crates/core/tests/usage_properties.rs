//! Property tests (Hegel) for usage report normalisation (ticket #2): percent clamped to 0–100,
//! Window Reset time preserved, a window whose Window Reset time passed is not current.

use headroom_core::{Percent, UnixTime, UsageReport, UsageWindow};
use hegel::Generator;
use hegel::TestCase;
use hegel::generators as gs;

fn window(id: &str, percent: f64, resets_at: Option<i64>) -> UsageWindow {
    UsageWindow {
        id: id.into(),
        label: id.into(),
        percent_used: Percent::clamped(percent).expect("finite percent"),
        resets_at: resets_at.map(UnixTime),
        duration_secs: None,
    }
}

// Requirement: percent used always lies in 0–100, whatever finite value the Provider sends.
#[hegel::test]
fn clamped_percent_is_within_0_and_100(tc: TestCase) {
    let v = tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false));
    let p = Percent::clamped(v).expect("finite values are accepted").value();
    assert!((0.0..=100.0).contains(&p), "{v} -> {p}");
}

// Requirement: an in-range percent is kept as sent, not rounded or shifted.
#[hegel::test]
fn in_range_percent_is_kept_exactly(tc: TestCase) {
    let v = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0));
    assert_eq!(Percent::clamped(v).expect("finite").value(), v);
}

// Requirement: out-of-range values clamp to the nearest bound.
#[hegel::test]
fn out_of_range_percent_clamps_to_nearest_bound(tc: TestCase) {
    let v = tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false));
    let p = Percent::clamped(v).expect("finite").value();
    if v < 0.0 {
        assert_eq!(p, 0.0);
    }
    if v > 100.0 {
        assert_eq!(p, 100.0);
    }
}

// Requirement: NaN and infinities are not percents; they are rejected, not clamped.
#[hegel::test]
fn non_finite_percent_is_rejected(tc: TestCase) {
    let v = tc.draw(gs::one_of(vec![
        gs::just(f64::NAN).boxed(),
        gs::just(f64::INFINITY).boxed(),
        gs::just(f64::NEG_INFINITY).boxed(),
    ]));
    assert!(Percent::clamped(v).is_err());
}

// User story 11: a window whose Window Reset time has passed is not shown as current; one whose
// reset is still ahead is; the reset time itself is preserved.
#[hegel::test]
fn window_is_current_only_before_its_reset(tc: TestCase) {
    let reset = tc.draw(gs::integers::<i64>());
    let now = tc.draw(gs::integers::<i64>());
    let w = window("w", 50.0, Some(reset));
    assert_eq!(w.is_current(UnixTime(now)), now < reset);
    assert_eq!(w.resets_at, Some(UnixTime(reset)));
}

// A window with no reported Window Reset never expires on its own.
#[hegel::test]
fn window_without_reset_is_always_current(tc: TestCase) {
    let now = tc.draw(gs::integers::<i64>());
    assert!(window("w", 10.0, None).is_current(UnixTime(now)));
}

// current_windows keeps exactly the windows whose reset is ahead, in report order.
#[hegel::test]
fn current_windows_filters_passed_resets_in_order(tc: TestCase) {
    let resets = tc.draw(gs::vecs(gs::optional(gs::integers::<i64>())));
    let now = tc.draw(gs::integers::<i64>());
    let report = UsageReport {
        subscription: None,
        windows: resets
            .iter()
            .enumerate()
            .map(|(i, r)| window(&i.to_string(), 1.0, *r))
            .collect(),
    };
    let got: Vec<String> = report.current_windows(UnixTime(now)).map(|w| w.id.clone()).collect();
    let want: Vec<String> = resets
        .iter()
        .enumerate()
        .filter(|(_, r)| r.is_none_or(|r| now < r))
        .map(|(i, _)| i.to_string())
        .collect();
    assert_eq!(got, want);
}

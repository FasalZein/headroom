//! Property tests (Hegel) for the Settings window's alert validation (ticket #23): thresholds are
//! accepted exactly when both lie in 1..=100 and warn < critical; lead days exactly when >= 0
//! (and at most a year); kept thresholds read back unchanged.

use headroom_core::{AlertThresholds, lead_days};
use hegel::TestCase;
use hegel::generators as gs;

// Requirement (#23 Tests): thresholds in 1–100 and ordered, for arbitrary input.
#[hegel::test(test_cases = 1000)]
fn thresholds_accept_exactly_ordered_values_in_range(tc: TestCase) {
    let warn = tc.draw(gs::integers::<i64>().min_value(-1000).max_value(1000));
    let critical = tc.draw(gs::integers::<i64>().min_value(-1000).max_value(1000));
    let valid = (1..=100).contains(&warn) && (1..=100).contains(&critical) && warn < critical;
    match AlertThresholds::new(warn, critical) {
        Some(t) => {
            assert!(valid, "{warn} {critical} accepted");
            assert_eq!((i64::from(t.warn()), i64::from(t.critical())), (warn, critical));
            // Kept as settings percents, they read back as the same thresholds.
            assert_eq!(AlertThresholds::from_percents(&t.percents()), Some(t));
        }
        None => assert!(!valid, "{warn} {critical} refused"),
    }
}

// Requirement (#23 Tests): lead days >= 0 for arbitrary input.
#[hegel::test(test_cases = 1000)]
fn lead_days_accept_exactly_zero_to_a_year(tc: TestCase) {
    let days = tc.draw(gs::integers::<i64>());
    match lead_days(days) {
        Some(d) => assert!((0..=366).contains(&days) && i64::from(d) == days, "{days}"),
        None => assert!(!(0..=366).contains(&days), "{days} refused"),
    }
}

#[test]
fn defaults_are_80_and_95() {
    assert_eq!(AlertThresholds::new(80, 95), Some(AlertThresholds::DEFAULT));
}

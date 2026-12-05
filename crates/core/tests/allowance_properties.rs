//! Property tests (Hegel) for ticket #10: percent derivation from a used/limit pair, and the
//! classification of an allowance as a Usage Window (it has a span of time) or a balance (it has
//! none, spec open question 4).

use headroom_core::{Allowance, Percent, PercentError, Reading, Span, UnixTime};
use hegel::Generator;
use hegel::TestCase;
use hegel::generators as gs;

fn finite(tc: &TestCase) -> f64 {
    tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false))
}

fn positive_limit(tc: &TestCase) -> f64 {
    tc.draw(
        gs::floats::<f64>()
            .min_value(f64::MIN_POSITIVE)
            .allow_infinity(false)
            .allow_nan(false),
    )
}

// Requirement: a percent derived from used/limit is always within 0–100, 0 when nothing (or
// less) is used, 100 when the limit is reached or passed.
#[hegel::test]
fn percent_of_is_within_bounds_and_saturates(tc: TestCase) {
    let used = finite(&tc);
    let limit = positive_limit(&tc);
    let p = Percent::of(used, limit).expect("finite used, positive limit").value();
    assert!((0.0..=100.0).contains(&p), "{used}/{limit} gave {p}");
    if used <= 0.0 {
        assert_eq!(p, 0.0);
    }
    if used >= limit {
        assert_eq!(p, 100.0);
    }
}

// Requirement: below the limit, the percent is used / limit * 100 (independent reference: the
// same ratio computed in f64 by the test, compared within rounding).
#[hegel::test]
fn percent_of_matches_ratio_below_limit(tc: TestCase) {
    let limit = tc.draw(gs::floats::<f64>().min_value(1e-6).max_value(1e12));
    let fraction = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(1.0));
    let used = limit * fraction;
    let p = Percent::of(used, limit).expect("valid pair").value();
    assert!(
        (p - fraction * 100.0).abs() <= 1e-9 * 100.0,
        "{used}/{limit}: {p} vs {}",
        fraction * 100.0
    );
}

// Requirement: using more never shows a lower percent (same limit).
#[hegel::test]
fn percent_of_is_monotone_in_used(tc: TestCase) {
    let (a, b) = (finite(&tc), finite(&tc));
    let limit = positive_limit(&tc);
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    assert!(Percent::of(lo, limit).unwrap().value() <= Percent::of(hi, limit).unwrap().value());
}

// Requirement: a limit that is zero, negative or not finite has no percent; a used value that is
// not finite is not a reading. Both are errors, never a made-up percent.
#[hegel::test]
fn percent_of_rejects_no_limit_and_non_finite_used(tc: TestCase) {
    let bad_limit = tc.draw(gs::one_of(vec![
        gs::floats::<f64>().max_value(0.0).allow_nan(false).boxed(),
        gs::just(f64::NAN).boxed(),
        gs::just(f64::INFINITY).boxed(),
    ]));
    assert!(matches!(
        Percent::of(finite(&tc), bad_limit),
        Err(PercentError::NoLimit(_))
    ));
    let bad_used = tc.draw(gs::sampled_from(vec![f64::NAN, f64::INFINITY, f64::NEG_INFINITY]));
    assert!(matches!(
        Percent::of(bad_used, positive_limit(&tc)),
        Err(PercentError::NotFinite(_))
    ));
}

// Requirement: a span exists exactly when a Window Reset or a positive length is known.
#[hegel::test]
fn span_exists_only_with_a_reset_or_a_length(tc: TestCase) {
    let reset = tc.draw(gs::optional(gs::integers::<i64>())).map(UnixTime);
    let length = tc.draw(gs::optional(gs::integers::<u64>()));
    let span = Span::new(reset, length);
    let has_length = length.is_some_and(|l| l > 0);
    assert_eq!(span.is_some(), reset.is_some() || has_length);
    if let Some(s) = span {
        assert_eq!(s.resets_at(), reset);
        assert_eq!(s.duration_secs(), length.filter(|l| *l > 0));
    }
}

// Spec open question 4: an allowance with a span of time is a Usage Window carrying the derived
// percent and the span; one without a span is a balance (what is left of the limit, never
// negative, never more than the limit), never a Usage Window.
#[hegel::test]
fn allowance_is_a_window_iff_it_has_a_span(tc: TestCase) {
    let used = finite(&tc);
    let limit = positive_limit(&tc);
    let reset = tc.draw(gs::optional(gs::integers::<i64>())).map(UnixTime);
    let length = tc.draw(gs::optional(gs::integers::<u64>()));
    let span = Span::new(reset, length);
    let reading = Allowance {
        id: "p:a".into(),
        label: "A".into(),
        used,
        limit,
        span,
    }
    .classify()
    .expect("valid pair");
    match (span, reading) {
        (Some(s), Reading::Window(w)) => {
            assert_eq!(w.percent_used, Percent::of(used, limit).unwrap());
            assert_eq!(w.resets_at, s.resets_at());
            assert_eq!(w.duration_secs, s.duration_secs());
            assert_eq!((w.id.as_str(), w.label.as_str()), ("p:a", "A"));
        }
        (None, Reading::Balance(b)) => {
            assert_eq!(b.limit_usd, Some(limit));
            assert!(b.remaining_usd >= 0.0 && b.remaining_usd <= limit, "{b:?}");
            assert_eq!(b.remaining_usd, (limit - used.max(0.0)).max(0.0));
        }
        (span, reading) => panic!("span {span:?} classified as {reading:?}"),
    }
}

// Requirement: an allowance whose pair has no percent is an error, whatever its span.
#[hegel::test]
fn allowance_without_a_limit_is_an_error(tc: TestCase) {
    let limit = tc.draw(gs::floats::<f64>().max_value(0.0).allow_nan(false));
    let span = Span::new(tc.draw(gs::optional(gs::integers::<i64>())).map(UnixTime), None);
    let a = Allowance {
        id: "p:a".into(),
        label: "A".into(),
        used: finite(&tc),
        limit,
        span,
    };
    assert!(a.classify().is_err());
}

//! Property tests (Hegel) for the Amp, Muse Code and OpenCode mappers (ticket #15): balance
//! classification (a dollar allowance with a billing period is a Usage Window, without one a
//! balance; spec open question 4), percents always within 0–100, and the OpenCode idle-session rule.

use headroom_core::UnixTime;
use headroom_providers::{amp, muse, opencode};
use hegel::TestCase;
use hegel::generators as gs;
use serde_json::json;

const NOW: i64 = 1_796_513_400;

fn amp_body(text: &str) -> Vec<u8> {
    json!({"result": {"displayText": text}}).to_string().into_bytes()
}

/// Dollars as Amp prints them: two decimals, thousands separated by commas.
fn dollars(cents: u64) -> String {
    let whole = (cents / 100).to_string();
    let mut grouped = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    format!("{grouped}.{:02}", cents % 100)
}

/// Tier allowance with a period → one window with the period's end and length; without → a
/// balance of exactly what is left of the limit. Never both.
#[hegel::test]
fn amp_tier_allowance_is_a_window_iff_a_period_dates_it(tc: TestCase) {
    let limit = tc.draw(gs::integers::<u64>().min_value(1).max_value(10_000_000));
    let left = tc.draw(gs::integers::<u64>().max_value(limit));
    let with_period = tc.draw(gs::booleans());
    let days = tc.draw(gs::integers::<i64>().min_value(1).max_value(60));
    let start = chrono::NaiveDate::from_ymd_opt(2026, 11, 9).unwrap();
    let end = start + chrono::Duration::days(days);
    let period = if with_period {
        format!(" - period {start} to {end}, ends in {days} days")
    } else {
        String::new()
    };
    let text = format!(
        "Amp Pro Tier: agent usage ${} of ${} remaining{period}",
        dollars(left),
        dollars(limit)
    );
    let r = amp::map_balance(&amp_body(&text), "u").unwrap();
    let (l, m) = (left as f64 / 100.0, limit as f64 / 100.0);
    if with_period {
        assert!(r.balances.is_empty());
        assert_eq!(r.windows.len(), 1);
        let w = &r.windows[0];
        let end_ts = end.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp();
        assert_eq!(w.resets_at, Some(UnixTime(end_ts)));
        assert_eq!(w.duration_secs, Some(days as u64 * 86_400));
        let want = (m - l) / m * 100.0;
        assert!(
            (w.percent_used.value() - want).abs() < 1e-6 * 100.0 / m + 1e-9,
            "{} vs {want}",
            w.percent_used.value()
        );
    } else {
        assert!(r.windows.is_empty());
        assert_eq!(r.balances.len(), 1);
        let b = &r.balances[0];
        assert!((b.remaining_usd - l).abs() < 0.005, "{} vs {l}", b.remaining_usd);
        assert_eq!(b.limit_usd, Some(m));
    }
}

/// "Amp Free: N% remaining" is N% left of a daily window.
#[hegel::test]
fn amp_free_percent_used_is_the_rest_of_100(tc: TestCase) {
    let left = tc.draw(gs::integers::<u32>().max_value(100));
    let r = amp::map_balance(&amp_body(&format!("Amp Free: {left}% remaining today")), "u").unwrap();
    assert_eq!(r.windows.len(), 1);
    assert_eq!(r.windows[0].percent_used.value(), 100.0 - f64::from(left));
    assert_eq!(r.windows[0].duration_secs, Some(86_400));
}

fn finite(tc: &TestCase) -> f64 {
    tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false))
}

/// Any finite percent Muse sends is shown within 0–100, equal to it when already inside; an
/// inactive subscription never shows windows.
#[hegel::test]
fn muse_percent_is_clamped_and_inactive_has_no_windows(tc: TestCase) {
    let (a, b) = (finite(&tc), finite(&tc));
    let active = tc.draw(gs::booleans());
    let body = json!({"is_subs_active": active, "subs_usage": {
        "window": {"used_percent": a, "resets_at": NOW}, "weekly": {"used_percent": b}}});
    let r = muse::map_key(body.to_string().as_bytes(), "u").unwrap();
    if !active {
        assert!(r.report.windows.is_empty());
        return;
    }
    assert_eq!(r.report.windows.len(), 2);
    for (w, sent) in r.report.windows.iter().zip([a, b]) {
        assert_eq!(w.percent_used.value(), sent.clamp(0.0, 100.0));
    }
}

/// OpenCode: percents within 0–100; a reset is dropped only for an unused rolling window whose
/// reset sits within 2 s of NOW + 5 h.
#[hegel::test]
fn opencode_reset_is_dropped_only_for_the_idle_session_placeholder(tc: TestCase) {
    let pct: f64 = tc.draw(gs::sampled_from(vec![0.0, 0.4, 1.0, 50.0, 100.0, 150.0, -3.0]));
    let offset = tc.draw(gs::integers::<i64>().min_value(-10).max_value(10));
    let reset = NOW + 5 * 3600 + offset;
    let at = |t: i64| chrono::DateTime::from_timestamp(t, 0).unwrap().to_rfc3339();
    let body = json!({"usage": {"rolling": {"percent": pct, "resetsAt": at(reset)},
        "weekly": {"percent": pct, "resetsAt": at(reset)}}});
    let r = opencode::map_usage(body.to_string().as_bytes(), "u", UnixTime(NOW)).unwrap();
    // The percent the API sent, clamped to 0–100.
    for w in &r.windows {
        assert_eq!(w.percent_used.value(), pct.clamp(0.0, 100.0));
    }
    let placeholder = pct <= 0.0 && offset.abs() <= 2;
    assert_eq!(
        r.windows[0].resets_at.is_none(),
        placeholder,
        "pct {pct} offset {offset}"
    );
    assert_eq!(r.windows[1].resets_at, Some(UnixTime(reset)), "weekly keeps its reset");
}

/// A Console sign-in's account id `<user>:<org>` gives back its workspace.
#[hegel::test]
fn opencode_org_round_trips_through_the_account_id(tc: TestCase) {
    let user = tc.draw(gs::text().max_size(20));
    let org = tc.draw(gs::text().min_size(1).max_size(20));
    if org.contains(':') {
        return;
    }
    assert_eq!(opencode::org_of(&format!("{user}:{org}")), Some(org.as_str()));
}

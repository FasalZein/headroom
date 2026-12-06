//! Property tests (Hegel) for the Devin GetUserStatus mapper (ticket #16): every percent used is
//! 100 − remaining clamped to 0–100, each window keeps its reported reset, the window set follows
//! hideDailyQuota, and the extra-usage balance is max(0, micros) / 1e6.

use headroom_core::UnixTime;
use headroom_providers::devin::map_user_status;
use hegel::TestCase;
use hegel::generators as gs;
use serde_json::{Map, Value, json};

#[hegel::test(test_cases = 2000)]
fn windows_are_remaining_flipped_and_clamped_with_their_resets(tc: TestCase) {
    let hide = tc.draw(gs::booleans());
    let mut plan = Map::new();
    let quota = |name: &str, plan: &mut Map<String, Value>| {
        let share = tc.draw(gs::optional(gs::integers::<i64>().min_value(-50).max_value(250)));
        let reset = tc.draw(gs::optional(
            gs::integers::<i64>().min_value(0).max_value(4_000_000_000),
        ));
        if let Some(s) = share {
            plan.insert(format!("{name}QuotaRemainingPercent"), json!(s));
        }
        if let Some(r) = reset {
            plan.insert(format!("{name}QuotaResetAtUnix"), json!(r.to_string()));
        }
        // None: no quota; else (percent used, reset).
        match (share, reset) {
            (None, None) => None,
            (None, Some(r)) => Some((100.0, Some(r))),
            (Some(s), r) => Some(((100.0 - s as f64).clamp(0.0, 100.0), r)),
        }
    };
    let daily = quota("daily", &mut plan);
    let weekly = quota("weekly", &mut plan);
    plan.insert("planInfo".into(), json!({"hideDailyQuota": hide}));
    let body = json!({"userStatus": {"planStatus": plan}}).to_string();
    let report = map_user_status(body.as_bytes(), "u").unwrap();
    let got: Vec<(String, f64, Option<i64>)> = report
        .windows
        .iter()
        .map(|w| (w.id.clone(), w.percent_used.value(), w.resets_at.map(|t: UnixTime| t.0)))
        .collect();
    let mut want = Vec::new();
    if hide {
        if let Some((p, r)) = weekly {
            want.push(("devin:weekly".to_string(), p, r));
        } else if let Some((p, _)) = daily {
            want.push(("devin:weekly".to_string(), p, None));
        }
    } else {
        if let Some((p, r)) = daily {
            want.push(("devin:daily".to_string(), p, r));
        }
        if let Some((p, r)) = weekly {
            want.push(("devin:weekly".to_string(), p, r));
        }
    }
    assert_eq!(got, want);
    for w in &report.windows {
        assert!((0.0..=100.0).contains(&w.percent_used.value()));
    }
}

#[hegel::test(test_cases = 1000)]
fn balance_is_micros_in_dollars_never_negative(tc: TestCase) {
    let micros = tc.draw(
        gs::integers::<i64>()
            .min_value(-10_000_000_000)
            .max_value(10_000_000_000_000),
    );
    let body = json!({"userStatus": {"planStatus": {"overageBalanceMicros": micros.to_string()}}}).to_string();
    let report = map_user_status(body.as_bytes(), "u").unwrap();
    assert_eq!(report.balances.len(), 1);
    let b = &report.balances[0];
    assert!(b.remaining_usd >= 0.0);
    assert_eq!(b.remaining_usd, (micros as f64).max(0.0) / 1_000_000.0);
    assert!(report.windows.is_empty());
}

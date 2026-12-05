//! Differential tests for the Cursor (Grok Build) mappers (ticket #9): recorded
//! DashboardService/GetCurrentPeriodUsage and cursor.com/api/usage-summary bodies, shaped like the
//! ones OpenUsage v0.8 parses, against expected values computed by hand (in the comments).

use headroom_core::{Percent, UnixTime, UsageReport, UsageWindow};
use headroom_providers::cursor::{CurrentPeriod, map_current_period, map_summary};

const DEC_1_2025: i64 = 1_764_547_200;
const JAN_1_2026: i64 = 1_767_225_600;
const DECEMBER_SECS: u64 = 31 * 86_400;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/cursor/{name}", env!("CARGO_MANIFEST_DIR"))).expect("fixture")
}

fn w(id: &str, label: &str, pct: f64) -> UsageWindow {
    UsageWindow {
        id: id.into(),
        label: label.into(),
        percent_used: Percent::clamped(pct).unwrap(),
        resets_at: Some(UnixTime(JAN_1_2026)),
        duration_secs: Some(DECEMBER_SECS),
    }
}

// Pro plan: totalSpend 1500 of limit 2000 cents = 75 %; pools as sent; on-demand 2500 of 10000 = 25 %;
// Window Reset at billingCycleEnd (ms 1767225600000 = 2026-01-01T00:00Z), period Dec 2025 = 31 days.
#[test]
fn current_period_pro_maps_to_total_pools_and_on_demand_resetting_at_period_end() {
    let got = map_current_period(&fixture("current-period-pro.json"), "u").unwrap();
    assert_eq!(
        got,
        CurrentPeriod::Report(UsageReport {
            reset_credits: None,
            subscription: None,
            balances: Vec::new(),
            windows: vec![
                w("cursor:total", "Total usage", 75.0),
                w("cursor:auto", "Cursor models", 40.5),
                w("cursor:api", "Other models", 12.0),
                w("cursor:on_demand", "On-demand", 25.0),
            ],
        })
    );
    assert_eq!(DEC_1_2025 + DECEMBER_SECS as i64, JAN_1_2026);
}

// A team seat whose plan usage has no limit and no percent: the usage-summary fallback is needed.
#[test]
fn current_period_without_limit_or_percent_asks_for_the_summary() {
    let got = map_current_period(&fixture("current-period-team-nolimit.json"), "u").unwrap();
    assert_eq!(got, CurrentPeriod::NeedsSummary);
}

// Enterprise summary: plan totalPercentUsed 6.25 %; on-demand 12345 of 200000 cents = 6.1725 %;
// membershipType is the Subscription; cycle end 2026-01-01T00:00Z.
#[test]
fn usage_summary_enterprise_maps_plan_percent_and_on_demand() {
    let got = map_summary(&fixture("usage-summary-enterprise.json"), "u").unwrap();
    assert_eq!(
        got,
        UsageReport {
            reset_credits: None,
            subscription: Some("enterprise".into()),
            balances: Vec::new(),
            windows: vec![
                w("cursor:total", "Total usage", 6.25),
                w("cursor:on_demand", "On-demand", 6.1725),
            ],
        }
    );
}

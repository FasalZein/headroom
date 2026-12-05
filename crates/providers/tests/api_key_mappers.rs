//! Differential tests for ticket #10: each API-key Provider's mapper, run through
//! `read_with_key` on recorded responses (shapes from OpenUsage v0.8 fixtures and Z.ai live
//! captures), against expected values checked by hand. Epochs were computed with
//! `date -u -j -f %Y-%m-%dT%H:%M:%S <time> +%s`, independently of the code under test.

use headroom_core::{
    ApiKeyProvider, Balance, HttpResponse, Percent, ProviderError, RecordedTransport, Secret, UnixTime, UsageReport,
    UsageWindow,
};
use headroom_providers::{OllamaProvider, OpenRouterProvider, ZaiProvider};

/// 2026-12-05T23:30:00Z, a Saturday.
const NOW: UnixTime = UnixTime(1_796_513_400);
const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"))).expect(path)
}

fn ok(path: &str) -> HttpResponse {
    HttpResponse::json(200, fixture(path))
}

fn window(id: &str, label: &str, pct: f64, resets: Option<i64>, secs: Option<u64>) -> UsageWindow {
    UsageWindow {
        id: id.into(),
        label: label.into(),
        percent_used: Percent::clamped(pct).unwrap(),
        resets_at: resets.map(UnixTime),
        duration_secs: secs,
    }
}

fn balance(id: &str, label: &str, left: f64, limit: Option<f64>) -> Balance {
    Balance {
        id: id.into(),
        label: label.into(),
        remaining_usd: left,
        limit_usd: limit,
    }
}

fn key() -> Secret {
    Secret::new("test-key-abcd")
}

fn ollama(balance_fixture: &str) -> (Result<headroom_core::KeyRead, ProviderError>, Vec<String>) {
    let http = RecordedTransport::new()
        .respond("https://ollama.com/api/balance", ok(balance_fixture))
        .respond("https://ollama.com/api/me", ok("ollama/me.json"));
    (OllamaProvider::new().read_with_key(&key(), &http, NOW), http.requests())
}

#[test]
fn ollama_pro_balance_maps_session_weekly_monthly_windows_and_purchased_balance() {
    let (read, requests) = ollama("ollama/balance-pro.json");
    let read = read.unwrap();
    assert_eq!(
        requests,
        ["https://ollama.com/api/balance", "https://ollama.com/api/me"]
    );
    assert_eq!(read.identity.label, "user@example.com");
    assert_eq!(read.identity.provider_account_id.as_deref(), Some("u1"));
    assert_eq!(
        read.report,
        UsageReport {
            reset_credits: None,
            subscription: Some("Pro".into()),
            windows: vec![
                // remaining 70% -> 30% used, resets 2026-12-06T03:00:00Z
                window("ollama:session", "Session", 30.0, Some(1_796_526_000), Some(5 * HOUR)),
                // remaining 90% -> 10% used, resets 2026-12-08T00:00:00Z
                window("ollama:weekly", "Weekly", 10.0, Some(1_796_688_000), Some(7 * DAY)),
                // $12.50 left of $20 -> $7.50 used = 37.5%; period 2026-11-14 .. 2026-12-14 (30 days)
                window("ollama:monthly", "Monthly", 37.5, Some(1_797_206_400), Some(30 * DAY)),
            ],
            balances: vec![balance("ollama:purchased", "Purchased credits", 3.25, None)],
        }
    );
}

#[test]
fn ollama_free_plan_has_no_windows_and_a_zero_purchased_balance() {
    let report = ollama("ollama/balance-free.json").0.unwrap().report;
    assert!(report.windows.is_empty(), "{report:?}");
    assert_eq!(
        report.balances,
        [balance("ollama:purchased", "Purchased credits", 0.0, None)]
    );
}

#[test]
fn ollama_monthly_allowance_without_a_period_is_a_balance() {
    let report = ollama("ollama/balance-no-period.json").0.unwrap().report;
    assert!(report.windows.is_empty(), "{report:?}");
    assert_eq!(
        report.balances,
        [balance("ollama:monthly", "Monthly", 12.5, Some(20.0))]
    );
}

#[test]
fn ollama_balance_without_included_is_an_unexpected_response() {
    let http = RecordedTransport::new().respond(
        "https://ollama.com/api/balance",
        HttpResponse::json(200, r#"{"purchased":{"balance_usd":0}}"#),
    );
    let err = OllamaProvider::new().read_with_key(&key(), &http, NOW).unwrap_err();
    assert!(err.to_string().contains("included is missing"), "{err}");
}

fn openrouter(key_fixture: &str, credits: HttpResponse) -> headroom_core::KeyRead {
    let http = RecordedTransport::new()
        .respond("https://openrouter.ai/api/v1/key", ok(key_fixture))
        .respond("https://openrouter.ai/api/v1/credits", credits);
    let read = OpenRouterProvider::with_env_key(None)
        .read_with_key(&key(), &http, NOW)
        .unwrap();
    assert_eq!(
        http.requests(),
        [
            "https://openrouter.ai/api/v1/key",
            "https://openrouter.ai/api/v1/credits"
        ]
    );
    read
}

#[test]
fn openrouter_standard_key_maps_limit_budget_free_requests_and_credit_balance() {
    let read = openrouter("openrouter/key-standard.json", ok("openrouter/credits.json"));
    assert_eq!(read.identity.label, "sk-or-v1-au7...890");
    assert_eq!(
        read.report,
        UsageReport {
            reset_credits: None,
            subscription: Some("Pay-as-you-go".into()),
            windows: vec![
                // $100 limit, $74.50 left -> 25.5%; monthly: resets 2027-01-01T00:00Z, December = 31 days
                window(
                    "openrouter:key-limit",
                    "Key limit",
                    25.5,
                    Some(1_798_761_600),
                    Some(31 * DAY)
                ),
                // $32.50 of $50 -> 65%; weekly from Monday: resets Mon 2026-12-07T00:00Z
                window("openrouter:budget", "Budget", 65.0, Some(1_796_601_600), Some(7 * DAY)),
                // 12 of 50 -> 24%; resets 2026-12-06T00:00Z
                window(
                    "openrouter:free-requests",
                    "Free requests",
                    24.0,
                    Some(1_796_515_200),
                    Some(DAY)
                ),
            ],
            // $100 bought - $22.25 used
            balances: vec![balance("openrouter:credits", "Credits", 77.75, None)],
        }
    );
}

#[test]
fn openrouter_limit_that_never_resets_is_a_balance_not_a_window() {
    let read = openrouter("openrouter/key-no-reset.json", ok("openrouter/credits-overdrawn.json"));
    assert_eq!(read.report.subscription.as_deref(), Some("Free"));
    assert!(read.report.windows.is_empty(), "{:?}", read.report);
    assert_eq!(
        read.report.balances,
        [
            balance("openrouter:key-limit", "Key limit", 7.5, Some(10.0)),
            // $10 bought, $12.50 used: nothing left, never negative
            balance("openrouter:credits", "Credits", 0.0, None),
        ]
    );
}

#[test]
fn openrouter_management_key_refused_credits_has_no_balance() {
    let read = openrouter(
        "openrouter/key-management.json",
        HttpResponse::json(403, r#"{"error":{"code":403,"message":"Forbidden"}}"#),
    );
    assert!(
        read.report.windows.is_empty() && read.report.balances.is_empty(),
        "{:?}",
        read.report
    );
}

fn zai(quota: &str) -> (Result<headroom_core::KeyRead, ProviderError>, Vec<String>) {
    let http = RecordedTransport::new()
        .respond("https://api.z.ai/api/monitor/usage/quota/limit", ok(quota))
        .respond(
            "https://api.z.ai/api/biz/subscription/list",
            ok("zai/subscription.json"),
        );
    (ZaiProvider::new().read_with_key(&key(), &http, NOW), http.requests())
}

#[test]
fn zai_pro_quota_maps_session_weekly_and_web_search_windows() {
    let (read, requests) = zai("zai/quota-pro.json");
    let read = read.unwrap();
    assert_eq!(
        requests,
        [
            "https://api.z.ai/api/monitor/usage/quota/limit",
            "https://api.z.ai/api/biz/subscription/list"
        ]
    );
    assert_eq!(read.identity.label, "Z.ai key …abcd");
    assert_eq!(
        read.report,
        UsageReport {
            reset_credits: None,
            subscription: Some("GLM Coding Pro".into()),
            windows: vec![
                // unit 3 (hour) x 5; nextResetTime ms floored to seconds
                window("zai:session", "5-hour", 17.0, Some(1_782_724_971), Some(5 * HOUR)),
                // unit 6 (week) x 1
                window("zai:weekly", "Weekly", 3.0, Some(1_783_305_486), Some(7 * DAY)),
                // 0 of 1000 searches, unit 5 (30-day month) x 1
                window(
                    "zai:web-searches",
                    "Web searches",
                    0.0,
                    Some(1_785_292_686),
                    Some(30 * DAY)
                ),
            ],
            balances: vec![],
        }
    );
}

#[test]
fn zai_credit_limit_quota_maps_session_without_reset_and_weekly() {
    let report = zai("zai/quota-lite-credit.json").0.unwrap().report;
    assert_eq!(
        report.windows,
        [
            window("zai:session", "5-hour", 0.0, None, Some(5 * HOUR)),
            window("zai:weekly", "Weekly", 98.0, Some(1_786_685_679), Some(7 * DAY)),
        ]
    );
}

#[test]
fn zai_key_without_a_coding_plan_reads_as_no_windows() {
    let report = zai("zai/quota-no-plan.json").0.unwrap().report;
    assert!(report.windows.is_empty() && report.balances.is_empty(), "{report:?}");
}

#[test]
fn zai_code_401_in_a_200_body_is_a_refused_key() {
    let err = zai("zai/quota-401.json").0.unwrap_err();
    assert!(matches!(err, ProviderError::LoginBroken { .. }), "{err}");
    assert!(err.to_string().starts_with("Z.ai: login broken"), "{err}");
}

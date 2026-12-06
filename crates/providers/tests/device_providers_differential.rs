//! Differential tests for ticket #15: the Amp, Muse Code and OpenCode mappers on recorded responses
//! against expected values checked by hand. Shapes come from OpenUsage 98d8243 (mapper docs and
//! tests); usage-expired-key.json is a live opencode.ai answer (2026-12-06). Epochs were computed
//! with `date -u -j -f %Y-%m-%dT%H:%M:%S <time> +%s`, independently of the code under test.

use std::path::Path;

use headroom_core::{Balance, HttpResponse, Provider, ProviderError, RecordedTransport, Secret, UnixTime, UsageReport};
use headroom_providers::{AmpProvider, OpenCodeProvider, amp, muse, opencode};

/// (id, label, percent used, reset, length) of one window.
type Row = (String, String, f64, Option<i64>, Option<u64>);

/// 2026-12-05T23:30:00Z.
const NOW: UnixTime = UnixTime(1_796_513_400);
const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"))).expect(path)
}

/// (id, label, percent used, reset, length) of each window.
fn windows(r: &UsageReport) -> Vec<Row> {
    r.windows
        .iter()
        .map(|w| {
            (
                w.id.clone(),
                w.label.clone(),
                (w.percent_used.value() * 1e6).round() / 1e6,
                w.resets_at.map(|t| t.0),
                w.duration_secs,
            )
        })
        .collect()
}

fn win(id: &str, label: &str, pct: f64, reset: Option<i64>, secs: Option<u64>) -> Row {
    (id.into(), label.into(), pct, reset, secs)
}

fn bal(id: &str, label: &str, left: f64, limit: Option<f64>) -> Balance {
    Balance {
        id: id.into(),
        label: label.into(),
        remaining_usd: left,
        limit_usd: limit,
    }
}

const AMP_URL: &str = "https://ampcode.com/api/internal?userDisplayBalanceInfo";

#[test]
fn amp_tier_with_period_is_usage_windows_and_credits_a_balance() {
    let r = amp::map_balance(&fixture("amp/tier-period.json"), AMP_URL).unwrap();
    assert_eq!(r.subscription.as_deref(), Some("Megawatt"));
    // Period 2026-11-09 to 2026-12-09: reset 1796774400, length 30 days.
    assert_eq!(
        windows(&r),
        vec![
            win("amp:agent", "Agent usage", 0.1, Some(1_796_774_400), Some(30 * DAY)),
            win("amp:orb", "Orb hours", 1.653333, Some(1_796_774_400), Some(30 * DAY)),
            win("amp:free", "Amp Free (daily)", 39.0, None, Some(DAY)),
        ]
    );
    // The workspace line is left out.
    assert_eq!(r.balances, vec![bal("amp:credits", "Individual credits", 57.45, None)]);
}

#[test]
fn amp_tier_without_period_is_a_balance() {
    let r = amp::map_balance(&fixture("amp/tier-no-period.json"), AMP_URL).unwrap();
    assert_eq!(r.subscription.as_deref(), Some("Megawatt"));
    assert!(r.windows.is_empty(), "{:?}", r.windows);
    assert_eq!(r.balances, vec![bal("amp:agent", "Agent usage", 5.0, Some(20.0))]);
}

#[test]
fn amp_free_in_dollars_and_comma_amounts() {
    let r = amp::map_balance(&fixture("amp/free-dollars.json"), AMP_URL).unwrap();
    assert_eq!(r.subscription.as_deref(), Some("Free"));
    assert_eq!(
        windows(&r),
        vec![win("amp:free", "Amp Free (daily)", 65.0, None, Some(DAY))]
    );
    assert_eq!(r.balances, vec![bal("amp:credits", "Individual credits", 1234.5, None)]);
}

#[test]
fn amp_text_with_no_known_line_is_an_unexpected_response() {
    let e = amp::map_balance(&fixture("amp/unknown.json"), AMP_URL).unwrap_err();
    assert!(matches!(e, ProviderError::UnexpectedResponse { .. }), "{e}");
}

#[test]
fn amp_read_posts_the_rpc_body_with_the_bearer() {
    let http = RecordedTransport::new().respond(AMP_URL, HttpResponse::json(200, fixture("amp/tier-period.json")));
    let account = signed_in_login(headroom_core::ProviderId::Amp, None);
    let r = AmpProvider::new().read_usage(&account, &http, NOW).unwrap();
    assert_eq!(r.windows.len(), 3);
    assert_eq!(http.requests(), vec![AMP_URL.to_owned()]);
}

const MUSE_URL: &str = "https://api.meta.ai/muse-code/key";

#[test]
fn muse_active_subscription_maps_session_and_weekly() {
    let r = muse::map_key(&fixture("muse/active.json"), MUSE_URL).unwrap();
    assert_eq!(r.email.as_deref(), Some("muse@example.com"));
    assert_eq!(r.report.subscription.as_deref(), Some("Muse Pro"));
    assert_eq!(
        windows(&r.report),
        vec![
            win("muse:window", "Session", 42.5, Some(1_796_520_600), Some(5 * HOUR)),
            win("muse:weekly", "Weekly", 10.0, Some(1_796_860_800), Some(7 * DAY)),
        ]
    );
    assert!(r.report.balances.is_empty());
}

#[test]
fn muse_without_usage_or_subscription_has_no_windows() {
    let idle = muse::map_key(&fixture("muse/idle.json"), MUSE_URL).unwrap();
    assert_eq!(idle.report.subscription.as_deref(), Some("Muse Pro"));
    assert!(idle.report.windows.is_empty());
    let none = muse::map_key(&fixture("muse/inactive.json"), MUSE_URL).unwrap();
    assert_eq!(none.report.subscription, None);
    assert!(none.report.windows.is_empty());
    assert_eq!(none.email.as_deref(), Some("nosub@example.com"));
}

#[test]
fn muse_errors_never_quote_the_model_key() {
    let body = br#"{"is_subs_active":true,"api_key":"mk-SECRET","subs_usage":{"window":{"used_percent":"x"}}}"#;
    let e = muse::map_key(body, MUSE_URL).unwrap_err().to_string();
    assert!(!e.contains("mk-SECRET"), "{e}");
    let e = muse::map_key(br#"{"api_key":"mk-SECRET" oops"#, MUSE_URL)
        .unwrap_err()
        .to_string();
    assert!(!e.contains("mk-SECRET"), "{e}");
}

const OC_USAGE: &str = "https://opencode.ai/zen/go/v1/usage";
const OC_STATUS: &str = "https://opencode.ai/console/api/go/status";

#[test]
fn opencode_usage_maps_session_weekly_monthly() {
    let r = opencode::map_usage(&fixture("opencode/usage.json"), OC_USAGE, NOW).unwrap();
    assert_eq!(
        windows(&r),
        vec![
            win("opencode:rolling", "Session", 12.0, Some(1_783_863_000), Some(5 * HOUR)),
            win("opencode:weekly", "Weekly", 8.0, Some(1_783_900_800), Some(7 * DAY)),
            win("opencode:monthly", "Monthly", 100.0, Some(1_785_842_312), None),
        ]
    );
}

#[test]
fn opencode_idle_session_drops_the_placeholder_reset_but_keeps_an_anchored_one() {
    // Idle: resetsAt = NOW + 5 h (+0.8 s) means "if you started now", not a reset.
    let idle = opencode::map_usage(&fixture("opencode/usage-idle.json"), OC_USAGE, NOW).unwrap();
    assert_eq!(
        windows(&idle)[0],
        win("opencode:rolling", "Session", 0.0, None, Some(5 * HOUR))
    );
    assert_eq!(windows(&idle)[1].3, Some(1_796_601_600));
    // Used under 1 %: 60 s inside the period, the reset is real.
    let anchored = opencode::map_usage(&fixture("opencode/usage-anchored.json"), OC_USAGE, NOW).unwrap();
    assert_eq!(windows(&anchored)[0].3, Some(1_796_531_340));
}

#[test]
fn opencode_plan_names() {
    for (product, plan) in [("go", "Go"), ("go-plus", "Go Plus"), ("go-teams", "Go Teams")] {
        let body = format!(r#"{{"product":"{product}"}}"#);
        assert_eq!(opencode::map_plan(body.as_bytes(), OC_STATUS).unwrap(), plan);
    }
    assert!(opencode::map_plan(br#"{"product":null}"#, OC_STATUS).is_err());
}

#[test]
fn opencode_detects_the_go_api_key_from_auth_json() {
    let path = Path::new("/home/u/.local/share/opencode/auth.json");
    let found = opencode::detect_in(&fixture("opencode/auth.json"), path).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].label, "OpenCode key …abcd");
    assert_eq!(found[0].access_token.expose(), "sk-test-opencode-go-abcd");
    assert_eq!(found[0].source, path);
    assert!(
        opencode::detect_in(br#"{"anthropic":{"type":"oauth"}}"#, path)
            .unwrap()
            .is_empty()
    );
    assert!(opencode::detect_in(b"not json", path).is_err());
}

#[test]
fn opencode_detect_reads_the_auth_file_and_a_missing_file_is_no_account() {
    let dir = std::env::temp_dir().join(format!("headroom-oc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("auth.json");
    std::fs::write(&file, fixture("opencode/auth.json")).unwrap();
    let found = OpenCodeProvider::new().with_auth_file(&file).detect().unwrap();
    assert_eq!(found.len(), 1);
    let none = OpenCodeProvider::new()
        .with_auth_file(dir.join("missing.json"))
        .detect()
        .unwrap();
    assert!(none.is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn opencode_detected_key_reads_usage_without_the_plan() {
    let http = RecordedTransport::new().respond(OC_USAGE, HttpResponse::json(200, fixture("opencode/usage.json")));
    let account = &opencode::detect_in(&fixture("opencode/auth.json"), Path::new("auth.json")).unwrap()[0];
    let r = OpenCodeProvider::new().read_usage(account, &http, NOW).unwrap();
    assert_eq!(r.windows.len(), 3);
    assert_eq!(r.subscription, None);
    assert_eq!(http.requests(), vec![OC_USAGE.to_owned()]);
}

#[test]
fn opencode_signed_in_reads_usage_and_plan_for_its_workspace() {
    let http = RecordedTransport::new()
        .respond(OC_USAGE, HttpResponse::json(200, fixture("opencode/usage.json")))
        .respond(OC_STATUS, HttpResponse::json(200, fixture("opencode/go-status.json")));
    let account = signed_in_login(headroom_core::ProviderId::OpenCode, Some("usr_1:org_9"));
    let r = OpenCodeProvider::new().read_usage(&account, &http, NOW).unwrap();
    assert_eq!(r.subscription.as_deref(), Some("Go Plus"));
    assert_eq!(http.requests(), vec![OC_USAGE.to_owned(), OC_STATUS.to_owned()]);
}

#[test]
fn opencode_expired_key_is_a_broken_login_with_opencodes_reason() {
    let http = RecordedTransport::new().respond(
        OC_USAGE,
        HttpResponse::json(401, fixture("opencode/usage-expired-key.json")),
    );
    let account = &opencode::detect_in(&fixture("opencode/auth.json"), Path::new("auth.json")).unwrap()[0];
    let e = OpenCodeProvider::new().read_usage(account, &http, NOW).unwrap_err();
    match e {
        ProviderError::LoginBroken { reason, .. } => assert!(reason.contains("This API key has expired"), "{reason}"),
        other => panic!("{other}"),
    }
}

#[test]
fn opencode_no_go_subscription_is_no_windows() {
    let http = RecordedTransport::new().respond(
        OC_USAGE,
        HttpResponse::json(403, fixture("opencode/usage-no-subscription.json")),
    );
    let account = &opencode::detect_in(&fixture("opencode/auth.json"), Path::new("auth.json")).unwrap()[0];
    let r = OpenCodeProvider::new().read_usage(account, &http, NOW).unwrap();
    assert!(r.windows.is_empty());
}

fn signed_in_login(provider: headroom_core::ProviderId, id: Option<&str>) -> headroom_core::DetectedAccount {
    headroom_core::DetectedAccount {
        provider,
        label: "x".into(),
        provider_account_id: id.map(str::to_owned),
        source: "keychain".into(),
        access_token: Secret::new("tok"),
        expires_at: None,
    }
}

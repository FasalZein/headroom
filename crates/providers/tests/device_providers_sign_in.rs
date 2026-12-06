//! Device-code sign-in of Amp, Muse Code and OpenCode against a scripted fake server (ticket #15):
//! the start request carries each Provider's client (and OpenCode's org scope), the user sees the
//! right confirm page, and the first read names the Account.

mod common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::{FakeClock, ScriptedTransport};
use headroom_core::{HttpResponse, UnixTime};
use headroom_providers::device_account::SignInError;
use headroom_providers::device_code::DeviceFlowError;
use headroom_providers::{AmpProvider, MuseProvider, OpenCodeProvider};
use serde_json::json;

const T0: i64 = 1_796_513_400;

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"))).expect(path)
}

fn start_answer() -> HttpResponse {
    HttpResponse::json(
        200,
        json!({"device_code": "dc-1", "user_code": "WXYZ-1234", "verification_uri": "https://example/verify",
               "expires_in": 600, "interval": 5})
        .to_string(),
    )
}

fn pending() -> HttpResponse {
    HttpResponse::json(400, json!({"error": "authorization_pending"}).to_string())
}

#[test]
fn amp_sign_in_shows_amps_confirm_page_and_names_the_account_from_the_jwt_and_usage_text() {
    let p = AmpProvider::new();
    let c = p.device_client();
    let exp = T0 + 300;
    let jwt = format!(
        "h.{}.s",
        URL_SAFE_NO_PAD.encode(json!({"sub": "user_01ABC", "exp": exp}).to_string())
    );
    let clock = FakeClock::at(T0);
    let http = ScriptedTransport::new(clock.clone())
        .answer(&c.start_url, start_answer())
        .answer(&c.token_url, pending())
        .answer(
            &c.token_url,
            HttpResponse::json(200, json!({"access_token": jwt, "refresh_token": "r-1"}).to_string()),
        )
        .answer(
            &p.balance_url(),
            HttpResponse::json(200, fixture("amp/tier-period.json")),
        );
    let mut shown = Vec::new();
    let signed = p
        .sign_in(&http, &clock, &mut |code| shown.push(code.link().to_owned()))
        .unwrap();
    assert_eq!(
        shown,
        vec!["https://ampcode.com/auth/cli/device?user_code=WXYZ-1234".to_owned()]
    );
    assert_eq!(signed.label, "amp@example.com");
    assert_eq!(signed.record.provider_account_id.as_deref(), Some("user_01ABC"));
    assert_eq!(signed.record.expires_at, Some(UnixTime(exp)));
    assert_eq!(signed.record.refresh_token.as_ref().map(|s| s.expose()), Some("r-1"));
    let sent = http.sent();
    assert_eq!(
        sent[0].url,
        "https://authapi.ampcode.com/user_management/authorize/device"
    );
    assert!(
        sent[0].body.contains("client_id=client_01JNSEYM3V0J5AXK4YXNXRXTGP"),
        "{}",
        sent[0].body
    );
    assert_eq!(
        sent.last().unwrap().body,
        r#"{"method":"userDisplayBalanceInfo","params":{}}"#
    );
}

#[test]
fn muse_sign_in_names_the_account_by_its_email() {
    let p = MuseProvider::new();
    let c = p.device_client();
    let clock = FakeClock::at(T0);
    let http = ScriptedTransport::new(clock.clone())
        .answer(&c.start_url, start_answer())
        .answer(
            &c.token_url,
            HttpResponse::json(200, json!({"access_token": "dca:tok", "expires_in": 3600}).to_string()),
        )
        .answer(&p.key_url(), HttpResponse::json(200, fixture("muse/active.json")));
    let signed = p.sign_in(&http, &clock, &mut |_| {}).unwrap();
    assert_eq!(signed.label, "muse@example.com");
    assert_eq!(signed.record.provider_account_id.as_deref(), Some("muse@example.com"));
    // Issued at T0 + 5 (one poll interval), valid for an hour.
    assert_eq!(signed.record.expires_at, Some(UnixTime(T0 + 5 + 3600)));
    let sent = http.sent();
    assert_eq!(sent[0].url, "https://auth.meta.com/oidc/device/authorization/");
    assert_eq!(sent[0].body, "client_id=1031625952748946", "no scope is sent");
    assert_eq!(sent.last().unwrap().authorization.as_deref(), Some("dca:tok"));
}

#[test]
fn opencode_sign_in_asks_for_a_workspace_and_keys_the_account_by_user_and_workspace() {
    let p = OpenCodeProvider::new();
    let c = p.device_client();
    let clock = FakeClock::at(T0);
    let http = ScriptedTransport::new(clock.clone())
        .answer(&c.start_url, start_answer())
        .answer(
            &c.token_url,
            HttpResponse::json(
                200,
                json!({"access_token": "oc-tok", "refresh_token": "oc-r", "expires_in": 3600, "org_id": "org_9"})
                    .to_string(),
            ),
        )
        .answer(
            &p.user_url(),
            HttpResponse::json(200, json!({"id": "usr_1", "email": "oc@example.com"}).to_string()),
        );
    let signed = p.sign_in(&http, &clock, &mut |_| {}).unwrap();
    assert_eq!(signed.label, "oc@example.com");
    assert_eq!(signed.record.provider_account_id.as_deref(), Some("usr_1:org_9"));
    let sent = http.sent();
    assert_eq!(sent[0].url, "https://opencode.ai/console/auth/device/code");
    assert_eq!(sent[0].body, "client_id=opencode-cli&supports_org_scope=true");
}

#[test]
fn opencode_token_without_a_workspace_is_not_signed_in() {
    let p = OpenCodeProvider::new();
    let c = p.device_client();
    let clock = FakeClock::at(T0);
    let http = ScriptedTransport::new(clock.clone())
        .answer(&c.start_url, start_answer())
        .answer(
            &c.token_url,
            HttpResponse::json(200, json!({"access_token": "oc-tok"}).to_string()),
        );
    let e = p.sign_in(&http, &clock, &mut |_| {}).unwrap_err();
    assert!(matches!(e, SignInError::Identity(_)), "{e}");
}

#[test]
fn a_denied_sign_in_stores_nothing_and_says_so() {
    let p = MuseProvider::new();
    let c = p.device_client();
    let clock = FakeClock::at(T0);
    let http = ScriptedTransport::new(clock.clone())
        .answer(&c.start_url, start_answer())
        .answer(
            &c.token_url,
            HttpResponse::json(400, json!({"error": "access_denied"}).to_string()),
        );
    let e = p.sign_in(&http, &clock, &mut |_| {}).unwrap_err();
    assert!(
        matches!(
            e,
            SignInError::Device {
                error: DeviceFlowError::Denied,
                ..
            }
        ),
        "{e}"
    );
    assert!(http.sent().iter().all(|s| s.url != p.key_url()));
}

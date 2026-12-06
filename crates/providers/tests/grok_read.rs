//! Grok (xAI) Provider through its public interface (ticket #14): a Detected Account from the Grok
//! CLI's auth.json is read with the X-XAI-Token-Auth header and never refreshed (no request to
//! auth.x.ai, an expired token sends nothing); the device-code sign-in names the Account from the
//! token's claims.

mod common;

use std::path::PathBuf;
use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::{FakeClock, ScriptedTransport};
use headroom_core::{
    AccountStatus, HttpRequest, HttpResponse, HttpTransport, Provider, ProviderError, Snapshot, TransportError,
    UnixTime,
};
use headroom_providers::GrokProvider;
use headroom_providers::grok;

const BILLING: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
const NOW: i64 = 1_796_400_000;

fn jwt(payload: &str) -> String {
    format!(
        "{}.{}.sig",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#),
        URL_SAFE_NO_PAD.encode(payload)
    )
}

fn grok_home(test: &str, auth: serde_json::Value) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("headroom-grok-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("auth.json"), auth.to_string()).unwrap();
    dir
}

fn login(exp: i64) -> serde_json::Value {
    serde_json::json!({
        "https://auth.x.ai::b1a00492-073a-47ea-816f-4c329264a828": {
            "key": jwt(&format!(r#"{{"exp":{exp},"sub":"user-42","email":"someone@example.com"}}"#)),
            "refresh_token": "refresh-never-used",
            "expires_at": "2026-12-06T00:00:00Z"
        }
    })
}

/// Logs every request with its headers and answers the billing URL from a fixture.
struct Recorder {
    body: Vec<u8>,
    sent: Mutex<Vec<HttpRequest>>,
}

impl HttpTransport for Recorder {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.sent.lock().unwrap().push(request.clone());
        if request.url == BILLING {
            Ok(HttpResponse::json(200, self.body.clone()))
        } else {
            Err(TransportError {
                url: request.url.clone(),
                reason: "not the billing URL".into(),
            })
        }
    }
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/grok/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[test]
fn detected_account_reads_credits_with_the_grok_cli_header_and_no_refresh() {
    let provider = GrokProvider::with_home(grok_home("live", login(NOW + 3600)));
    let http = Recorder {
        body: fixture("weekly-99.json"),
        sent: Mutex::new(Vec::new()),
    };
    let snap = Snapshot::read_all(&[&provider], &http, UnixTime(NOW));
    assert_eq!(snap.accounts.len(), 1);
    let a = &snap.accounts[0];
    assert_eq!(a.label, "someone@example.com");
    assert_eq!(a.id, "grok:user-42");
    let AccountStatus::Ok(report) = &a.status else {
        panic!("{:?}", a.status)
    };
    assert_eq!(report.windows.len(), 1);
    assert_eq!(report.windows[0].label, "Weekly");
    assert_eq!(report.windows[0].percent_used.value(), 99.0);
    // 2026-07-07T21:36:52.140114+00:00
    assert_eq!(report.windows[0].resets_at, Some(UnixTime(1_783_460_212)));
    let sent = http.sent.lock().unwrap();
    assert_eq!(sent.len(), 1, "one billing read, nothing else");
    assert_eq!(sent[0].url, BILLING);
    assert!(
        sent[0]
            .headers
            .iter()
            .any(|(k, v)| k == "X-XAI-Token-Auth" && v == "xai-grok-cli"),
        "{:?}",
        sent[0].headers
    );
    assert!(sent[0].bearer.is_some());
}

#[test]
fn expired_detected_token_is_login_broken_and_sends_nothing() {
    let provider = GrokProvider::with_home(grok_home("expired", login(NOW - 1)));
    let http = Recorder {
        body: Vec::new(),
        sent: Mutex::new(Vec::new()),
    };
    let snap = Snapshot::read_all(&[&provider], &http, UnixTime(NOW));
    assert!(matches!(
        snap.accounts[0].status,
        AccountStatus::Failed(ProviderError::LoginBroken { .. })
    ));
    assert!(
        http.sent.lock().unwrap().is_empty(),
        "no billing read and no token refresh"
    );
}

#[test]
fn no_auth_file_is_no_account_and_entries_without_a_token_are_skipped() {
    let empty = std::env::temp_dir().join(format!("headroom-grok-none-{}", std::process::id()));
    assert!(GrokProvider::with_home(&empty).detect().unwrap().is_empty());
    let home = grok_home(
        "nokey",
        serde_json::json!({"https://auth.x.ai::c": {"refresh_token": "r"}}),
    );
    assert!(GrokProvider::with_home(home).detect().unwrap().is_empty());
    let home = grok_home("bad", serde_json::json!(["not", "an", "object"]));
    assert!(GrokProvider::with_home(home).detect().is_err());
}

#[test]
fn device_code_sign_in_names_the_account_from_the_token() {
    let clock = FakeClock::at(NOW);
    let access = jwt(r#"{"sub":"user-42","email":"someone@example.com"}"#);
    let http = ScriptedTransport::new(clock.clone())
        .answer(
            "https://auth.x.ai/oauth2/device/code",
            HttpResponse::json(
                200,
                r#"{"device_code":"dc","user_code":"ABCD-EFGH","verification_uri":"https://accounts.x.ai/device","expires_in":600,"interval":5}"#,
            ),
        )
        .answer(
            grok::TOKEN_URL,
            HttpResponse::json(400, r#"{"error":"authorization_pending"}"#),
        )
        .answer(
            grok::TOKEN_URL,
            HttpResponse::json(
                200,
                format!(r#"{{"access_token":"{access}","refresh_token":"rt","expires_in":3600}}"#),
            ),
        );
    let mut shown = Vec::new();
    let signed = GrokProvider::from_env()
        .sign_in(&http, &clock, &mut |c| shown.push(c.user_code.clone()))
        .unwrap();
    assert_eq!(shown, ["ABCD-EFGH"]);
    assert_eq!(signed.label, "someone@example.com");
    assert_eq!(signed.record.provider_account_id.as_deref(), Some("user-42"));
    assert_eq!(signed.record.expires_at, Some(UnixTime(NOW + 10 + 3600)));
    let sent = http.sent();
    assert!(sent[0].body.contains("client_id=b1a00492-073a-47ea-816f-4c329264a828"));
    assert!(sent[0].body.contains("grok-cli%3Aaccess"), "{}", sent[0].body);
}

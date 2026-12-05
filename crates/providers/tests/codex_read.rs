//! Codex Detected Account through the Provider trait with the recorded-response test transport
//! (ticket #2 acceptance: expired or refused token shows login broken; no token-endpoint request).

use std::path::PathBuf;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use headroom_core::{AccountStatus, HttpResponse, Provider, ProviderError, RecordedTransport, Snapshot, UnixTime};
use headroom_providers::CodexProvider;

const USAGE: &str = "https://chatgpt.com/backend-api/wham/usage";
const NOW: i64 = 1_796_400_000;

fn jwt(payload: &str) -> String {
    format!(
        "{}.{}.sig",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#),
        URL_SAFE_NO_PAD.encode(payload)
    )
}

/// A temporary CODEX_HOME holding an auth.json with an access token that expires at `exp`.
fn codex_home(test: &str, exp: i64) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("headroom-test-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let auth = serde_json::json!({
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": jwt(r#"{"email":"someone@example.com"}"#),
            "access_token": jwt(&format!(r#"{{"exp":{exp}}}"#)),
            "refresh_token": "refresh-never-used",
            "account_id": "acct-123"
        },
        "last_refresh": "2026-11-20T07:36:38Z"
    });
    std::fs::write(dir.join("auth.json"), auth.to_string()).unwrap();
    dir
}

fn assert_only_usage_requests(http: &RecordedTransport) {
    for url in http.requests() {
        assert_eq!(url, USAGE, "a request other than wham/usage was sent");
        assert!(!url.contains("oauth") && !url.contains("token") && !url.contains("auth.openai.com"));
    }
}

#[test]
fn detected_account_with_live_token_reads_usage() {
    let provider = CodexProvider::with_home(codex_home("live", NOW + 3600));
    let body = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/codex/plus-both-windows.json"
    ))
    .unwrap();
    let http = RecordedTransport::new().respond(USAGE, HttpResponse::json(200, body));
    let snap = Snapshot::read_all(&[&provider], &http, UnixTime(NOW));
    assert_eq!(snap.accounts.len(), 1);
    assert_eq!(snap.accounts[0].label, "someone@example.com");
    let AccountStatus::Ok(report) = &snap.accounts[0].status else {
        panic!("{:?}", snap.accounts[0].status)
    };
    assert_eq!(report.windows.len(), 2);
    assert_eq!(http.requests(), vec![USAGE.to_owned()]);
}

#[test]
fn expired_detected_token_is_login_broken_and_sends_nothing() {
    let provider = CodexProvider::with_home(codex_home("expired", NOW - 1));
    let http = RecordedTransport::new();
    let snap = Snapshot::read_all(&[&provider], &http, UnixTime(NOW));
    assert!(
        matches!(
            snap.accounts[0].status,
            AccountStatus::Failed(ProviderError::LoginBroken { .. })
        ),
        "{:?}",
        snap.accounts[0].status
    );
    assert!(http.requests().is_empty(), "requests sent: {:?}", http.requests());
}

#[test]
fn refused_token_is_login_broken_and_never_refreshed() {
    for status in [401, 403] {
        let provider = CodexProvider::with_home(codex_home(&format!("refused{status}"), NOW + 3600));
        let http = RecordedTransport::new().respond(USAGE, HttpResponse::json(status, r#"{"detail":"nope"}"#));
        let snap = Snapshot::read_all(&[&provider], &http, UnixTime(NOW));
        assert!(
            matches!(
                snap.accounts[0].status,
                AccountStatus::Failed(ProviderError::LoginBroken { .. })
            ),
            "{status}: {:?}",
            snap.accounts[0].status
        );
        assert_eq!(http.requests().len(), 1);
        assert_only_usage_requests(&http);
    }
}

#[test]
fn rate_limited_read_backs_off_with_retry_after() {
    let provider = CodexProvider::with_home(codex_home("429", NOW + 3600));
    let mut resp = HttpResponse::json(429, "{}");
    resp.headers.push(("retry-after".into(), "120".into()));
    let http = RecordedTransport::new().respond(USAGE, resp);
    let account = provider.detect().unwrap().remove(0);
    assert_eq!(
        provider.read_usage(&account, &http, UnixTime(NOW)),
        Err(ProviderError::BackingOff {
            provider: headroom_core::ProviderId::Codex,
            retry_after_secs: Some(120)
        })
    );
}

#[test]
fn no_codex_login_means_no_accounts() {
    let dir = std::env::temp_dir().join(format!("headroom-test-empty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let provider = CodexProvider::with_home(&dir);
    let snap = Snapshot::read_all(&[&provider], &RecordedTransport::new(), UnixTime(NOW));
    assert!(snap.is_empty());
}

#[test]
fn api_key_only_login_is_not_a_chatgpt_account() {
    let dir = std::env::temp_dir().join(format!("headroom-test-apikey-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("auth.json"), r#"{"OPENAI_API_KEY":"sk-x","tokens":null}"#).unwrap();
    assert!(CodexProvider::with_home(&dir).detect().unwrap().is_empty());
}

#[test]
fn token_never_appears_in_debug_output() {
    let provider = CodexProvider::with_home(codex_home("debug", NOW + 3600));
    let account = provider.detect().unwrap().remove(0);
    let printed = format!("{account:?}");
    assert!(
        !printed.contains(&jwt(&format!(r#"{{"exp":{}}}"#, NOW + 3600))),
        "{printed}"
    );
}

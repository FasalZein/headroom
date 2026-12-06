//! Cursor (Grok Build) Provider through its public interface (ticket #9): a Detected Account from
//! a Cursor state database is read through a recorded transport, never with a token refresh;
//! a changed response marks only that Account; the browser sign-in poll stores a TokenRecord in
//! the secret store.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use headroom_core::secret_store::{ChunkedStore, MemoryEntries};
use headroom_core::{
    AccountId, AccountKey, HttpResponse, Provider, ProviderError, ProviderId, RecordedTransport, Secret, SecretStore,
    TokenRecord, UnixTime,
};
use headroom_providers::CursorProvider;
use headroom_providers::cursor::{BrowserSignIn, PollOutcome};

const USAGE: &str = "https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage";
const SUMMARY: &str = "https://cursor.com/api/usage-summary";
const NOW: UnixTime = UnixTime(1_765_000_000);

fn jwt(payload: &str) -> String {
    format!(
        "{}.{}.sig",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#),
        URL_SAFE_NO_PAD.encode(payload)
    )
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/cursor/{name}", env!("CARGO_MANIFEST_DIR"))).expect("fixture")
}

/// A Cursor state.vscdb like the app writes: ItemTable(key, value).
fn state_db(dir: &std::path::Path, token: &str) -> std::path::PathBuf {
    let path = dir.join("state.vscdb");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)")
        .unwrap();
    for (k, v) in [
        ("cursorAuth/accessToken", token),
        ("cursorAuth/refreshToken", token),
        ("cursorAuth/cachedEmail", "dev@example.com"),
        ("cursorAuth/stripeMembershipType", "pro"),
    ] {
        conn.execute("INSERT INTO ItemTable VALUES (?1, ?2)", [k, v]).unwrap();
    }
    path
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("headroom-cursor-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn detected(name: &str, exp: i64) -> (CursorProvider, headroom_core::DetectedAccount) {
    let token = jwt(&format!(r#"{{"sub":"auth0|user_abc","exp":{exp}}}"#));
    let provider = CursorProvider::with_state_db(state_db(&tmp(name), &token));
    let mut found = provider.detect().unwrap();
    assert_eq!(found.len(), 1);
    (provider, found.remove(0))
}

#[test]
fn state_database_login_is_a_detected_account_with_user_id_and_email() {
    let (_, a) = detected("detect", NOW.0 + 3600);
    assert_eq!(a.provider, ProviderId::Cursor);
    assert_eq!(a.label, "dev@example.com");
    assert_eq!(a.provider_account_id.as_deref(), Some("user_abc"));
    assert_eq!(a.expires_at, Some(UnixTime(NOW.0 + 3600)));
}

#[test]
fn missing_state_database_is_no_account() {
    let p = CursorProvider::with_state_db(tmp("none").join("state.vscdb"));
    assert!(p.detect().unwrap().is_empty());
}

// Acceptance: usage read for the Detected Account, no request to any token endpoint.
#[test]
fn detected_account_usage_is_read_without_any_token_request() {
    let (p, a) = detected("read", NOW.0 + 3600);
    let http = RecordedTransport::new().respond(USAGE, HttpResponse::json(200, fixture("current-period-pro.json")));
    let report = p.read_usage(&a, &http, NOW).unwrap();
    assert_eq!(report.windows[0].percent_used.value(), 75.0);
    assert_eq!(http.requests(), vec![USAGE.to_owned()]);
}

// Acceptance: an expired Detected Account token is a broken login; nothing is sent, no refresh.
#[test]
fn expired_detected_token_is_login_broken_and_sends_nothing() {
    let (p, a) = detected("expired", NOW.0 - 1);
    let http = RecordedTransport::new();
    assert!(matches!(
        p.read_usage(&a, &http, NOW),
        Err(ProviderError::LoginBroken { .. })
    ));
    assert!(http.requests().is_empty());
}

#[test]
fn team_seat_without_limit_falls_back_to_usage_summary() {
    let (p, a) = detected("summary", NOW.0 + 3600);
    let http = RecordedTransport::new()
        .respond(
            USAGE,
            HttpResponse::json(200, fixture("current-period-team-nolimit.json")),
        )
        .respond(
            SUMMARY,
            HttpResponse::json(200, fixture("usage-summary-enterprise.json")),
        );
    let report = p.read_usage(&a, &http, NOW).unwrap();
    assert_eq!(report.subscription.as_deref(), Some("enterprise"));
    assert_eq!(http.requests(), vec![USAGE.to_owned(), SUMMARY.to_owned()]);
}

// Acceptance: a changed response shape is "unexpected response" for the Cursor Account only.
#[test]
fn changed_response_shape_is_unexpected_response_for_cursor() {
    let (p, a) = detected("shape", NOW.0 + 3600);
    let http = RecordedTransport::new().respond(USAGE, HttpResponse::json(200, r#"{"usage":{"total":3}}"#));
    match p.read_usage(&a, &http, NOW) {
        Err(ProviderError::UnexpectedResponse { provider, reason, .. }) => {
            assert_eq!(provider, ProviderId::Cursor);
            assert!(reason.contains("planUsage"), "{reason}");
        }
        other => panic!("expected unexpected response, got {other:?}"),
    }
}

#[test]
fn http_401_is_login_broken() {
    let (p, a) = detected("401", NOW.0 + 3600);
    let http = RecordedTransport::new().respond(USAGE, HttpResponse::json(401, "{}"));
    assert!(matches!(
        p.read_usage(&a, &http, NOW),
        Err(ProviderError::LoginBroken { .. })
    ));
}

// Acceptance: browser sign-in adds an Account whose token goes to the secret store.
#[test]
fn browser_sign_in_poll_completes_and_the_record_is_stored() {
    let sign_in = BrowserSignIn::from_parts("verifier-123".into(), "11111111-2222-4333-8444-555555555555".into());
    // PKCE S256 of "verifier-123", computed independently with:
    // printf verifier-123 | openssl dgst -sha256 -binary | base64 | tr '+/' '-_' | tr -d '='
    assert_eq!(
        sign_in.challenge(),
        include_str!("fixtures/cursor/challenge.txt").trim()
    );
    assert!(
        sign_in
            .login_url()
            .starts_with("https://cursor.com/loginDeepControl?challenge=")
    );
    let poll = "https://api2.cursor.sh/auth/poll?uuid=11111111-2222-4333-8444-555555555555&verifier=verifier-123";
    let pending = RecordedTransport::new().respond(poll, HttpResponse::json(404, ""));
    assert!(matches!(sign_in.poll(&pending), PollOutcome::Pending));

    let access = jwt(r#"{"sub":"auth0|user_xyz","exp":1770000000}"#);
    let body = format!(r#"{{"accessToken":"{access}","refreshToken":"{access}","authId":"auth0|user_xyz"}}"#);
    let done = RecordedTransport::new().respond(poll, HttpResponse::json(200, body));
    let PollOutcome::Complete(record) = sign_in.poll(&done) else {
        panic!("expected complete")
    };
    assert_eq!(record.provider_account_id.as_deref(), Some("user_xyz"));
    assert_eq!(record.expires_at, Some(UnixTime(1_770_000_000)));

    let store = ChunkedStore::new(MemoryEntries::with_limit(2560), "test", 2560).unwrap();
    let key = AccountKey::for_account(&AccountId::new("cursor:user_xyz")).unwrap();
    store.write(&key, &record.encode()).unwrap();
    let back = TokenRecord::decode(&store.read(&key).unwrap().unwrap()).unwrap();
    assert_eq!(back, record);
}

// Requirement (ticket: Cursor token refresh): a refresh posts the stored refresh token with
// Cursor's client id to api2.cursor.sh/oauth/token and keeps the refresh token the answer omits;
// shouldLogout is a refused refresh.
#[test]
fn signed_in_refresh_posts_to_the_token_endpoint() {
    let provider = CursorProvider::with_state_db("/nonexistent/state.vscdb");
    let url = provider.token_url();
    assert_eq!(url, "https://api2.cursor.sh/oauth/token");
    let access = jwt(r#"{"sub":"auth0|user_1","exp":2000000000}"#);
    let old = TokenRecord {
        access_token: Secret::new("old"),
        refresh_token: Some(Secret::new("rt-1")),
        expires_at: Some(UnixTime(1)),
        provider_account_id: Some("user_1".into()),
    };
    let http = RecordedTransport::new().respond(
        &url,
        HttpResponse::json(200, format!(r#"{{"access_token":"{access}","shouldLogout":false}}"#)),
    );
    let fresh = provider.refresh(&old, &http).unwrap();
    assert_eq!(fresh.access_token.expose(), access);
    assert_eq!(fresh.refresh_token, Some(Secret::new("rt-1")));
    assert_eq!(fresh.expires_at, Some(UnixTime(2_000_000_000)));
    assert_eq!(http.requests(), vec![url.clone()]);
    let out = RecordedTransport::new().respond(
        &url,
        HttpResponse::json(200, r#"{"access_token":"","shouldLogout":true}"#),
    );
    assert!(provider.refresh(&old, &out).unwrap_err().contains("shouldLogout"));
}

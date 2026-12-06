//! Devin browser sign-in (ticket #16) against a fake browser and recorded Devin endpoints: the
//! redirect to 127.0.0.1/callback with the right state yields a code, the code exchange returns
//! the session token, GetUserStatus names the Account, and the token record lands in the secret
//! store under `devin:<email>/<team id>`. A redirect with a wrong state stores nothing.

use std::io::{Read, Write};
use std::time::Duration;

use headroom::devin::sign_in_devin;
use headroom_core::{
    AccountKey, AccountSource, ChunkedStore, HttpResponse, MAX_ENTRY_BYTES, MemoryEntries, ProviderId,
    RecordedTransport, SecretStore, TokenRecord,
};
use headroom_providers::DevinProvider;
use headroom_providers::devin::BrowserSignIn;

const TOKEN: &str = "https://api.devin.ai/auth/cli/token";
const STATUS: &str = "https://server.codeium.com/exa.seat_management_pb.SeatManagementService/GetUserStatus";

fn param(url: &str, name: &str) -> String {
    let q = url.split_once('?').unwrap().1;
    let v = q
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{name}=")))
        .unwrap();
    // url_encode output: only %XX escapes.
    let mut out = Vec::new();
    let b = v.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(&v[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

/// The browser: follows the redirect to the loopback with `state`.
fn browser(authorize: String, state_override: Option<&'static str>) {
    std::thread::spawn(move || {
        let redirect = param(&authorize, "redirect_uri");
        let state = state_override
            .map(str::to_owned)
            .unwrap_or_else(|| param(&authorize, "state"));
        let rest = redirect.strip_prefix("http://").unwrap();
        let (host, path) = rest.split_once('/').unwrap();
        let mut s = std::net::TcpStream::connect(host).unwrap();
        write!(
            s,
            "GET /{path}?code=the-code&state={state} HTTP/1.1\r\nHost: {host}\r\n\r\n"
        )
        .unwrap();
        let mut sink = String::new();
        let _ = s.read_to_string(&mut sink);
    });
}

fn http() -> RecordedTransport {
    RecordedTransport::new()
        .respond(TOKEN, HttpResponse::json(200, r#"{"token":"sess-1"}"#))
        .respond(
            STATUS,
            HttpResponse::json(
                200,
                r#"{"userStatus":{"email":"dev@example.com","teamId":"t1","planStatus":{}}}"#,
            ),
        )
}

#[test]
fn browser_sign_in_stores_the_session_token_under_the_account() {
    let secrets = ChunkedStore::new(MemoryEntries::with_limit(MAX_ENTRY_BYTES), "test", MAX_ENTRY_BYTES).unwrap();
    let http = http();
    let sign_in = BrowserSignIn::start().unwrap();
    let mut opened = String::new();
    let account = sign_in_devin(
        sign_in,
        &DevinProvider::with_credentials(None),
        &http,
        &secrets,
        Duration::from_secs(20),
        |url| {
            opened = url.clone();
            browser(url, None)
        },
    )
    .unwrap();
    assert!(opened.starts_with("https://app.devin.ai/auth/cli/continue?redirect_uri=http%3A%2F%2F127.0.0.1%3A"));
    assert!(opened.contains("code_challenge_method=S256"));
    assert_eq!(account.id.as_str(), "devin:dev@example.com/t1");
    assert_eq!(account.label, "dev@example.com");
    assert_eq!(
        (account.provider, account.source),
        (ProviderId::Devin, AccountSource::SignedIn)
    );
    let stored = secrets
        .read(&AccountKey::for_account(&account.id).unwrap())
        .unwrap()
        .unwrap();
    let record = TokenRecord::decode(&stored).unwrap();
    assert_eq!(record.access_token.expose(), "devin-session-token$sess-1");
    assert_eq!(record.refresh_token, None);
    assert_eq!(record.provider_account_id.as_deref(), Some("dev@example.com/t1"));
    assert_eq!(http.requests(), vec![TOKEN.to_string(), STATUS.to_string()]);
}

#[test]
fn a_redirect_with_a_wrong_state_stores_nothing() {
    let secrets = ChunkedStore::new(MemoryEntries::with_limit(MAX_ENTRY_BYTES), "test", MAX_ENTRY_BYTES).unwrap();
    let http = http();
    let err = sign_in_devin(
        BrowserSignIn::start().unwrap(),
        &DevinProvider::with_credentials(None),
        &http,
        &secrets,
        Duration::from_secs(20),
        |url| browser(url, Some("forged")),
    )
    .unwrap_err();
    assert!(err.contains("wrong state"), "{err}");
    assert!(http.requests().is_empty());
}

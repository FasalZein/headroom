//! Codex in-app sign-in (ticket #12): the browser flow on the loopback redirect, the device-code
//! fallback when the loopback port is taken, the token refresh before expiry, and the Account id
//! that matches the Detected Account of the same ChatGPT login. Example-based: these check the
//! wiring of the loopback listener, the token endpoint, the secret store and the identity claims
//! with fixed answers; the live flow needs a browser login (OWNER-STEPS of ticket #12).

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use headroom::codex_signed_in::{Endpoints, SignInUi, sign_in_codex};
use headroom_core::token_refresh::{Refresher, SignedInAccount};
use headroom_core::{
    AccountId, AccountKey, AccountSource, ChunkedStore, HttpRequest, HttpResponse, HttpTransport, MAX_ENTRY_BYTES,
    MemoryEntries, ProviderId, Secret, SecretStore, TokenRecord, TransportError, UnixTime,
};
use headroom_providers::codex_sign_in::DeviceEndpoints;
use headroom_providers::device_code::{Clock, DeviceCode};
use serde_json::json;

const NOW: i64 = 1_796_500_000;
const TOKEN_URL: &str = "https://auth.test/oauth/token";

fn jwt(account: &str, email: &str, exp: i64) -> String {
    let payload = json!({
        "exp": exp,
        "https://api.openai.com/auth": { "chatgpt_account_id": account, "chatgpt_plan_type": "plus" },
        "https://api.openai.com/profile": { "email": email },
    });
    format!("e30.{}.sig", URL_SAFE_NO_PAD.encode(payload.to_string()))
}

fn token_answer(account: &str, refresh: &str, exp: i64) -> HttpResponse {
    HttpResponse::json(
        200,
        json!({ "access_token": jwt(account, "me@example.com", exp), "refresh_token": refresh, "id_token": "x.y.z", "expires_in": 864000 })
            .to_string(),
    )
}

#[derive(Clone)]
struct FakeClock(Arc<Mutex<i64>>);

impl Clock for FakeClock {
    fn now(&self) -> UnixTime {
        UnixTime(*self.0.lock().unwrap())
    }
    fn sleep_until(&self, t: UnixTime) {
        let mut now = self.0.lock().unwrap();
        *now = (*now).max(t.0);
    }
}

/// Answers each URL from a queue (the last answer repeats) and logs (url, body).
#[derive(Default)]
struct Queue {
    answers: Mutex<HashMap<String, VecDeque<HttpResponse>>>,
    log: Mutex<Vec<(String, String)>>,
}

impl Queue {
    fn answer(self, url: &str, r: HttpResponse) -> Self {
        self.answers.lock().unwrap().entry(url.into()).or_default().push_back(r);
        self
    }
    fn sent(&self) -> Vec<(String, String)> {
        self.log.lock().unwrap().clone()
    }
}

impl HttpTransport for Queue {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let body = String::from_utf8_lossy(request.body.as_deref().unwrap_or_default()).into_owned();
        self.log.lock().unwrap().push((request.url.clone(), body));
        let mut answers = self.answers.lock().unwrap();
        let q = answers.get_mut(&request.url).ok_or_else(|| TransportError {
            url: request.url.clone(),
            reason: "no answer".into(),
        })?;
        Ok(if q.len() > 1 { q.pop_front() } else { q.front().cloned() }.unwrap())
    }
}

fn secrets() -> ChunkedStore<MemoryEntries> {
    ChunkedStore::new(MemoryEntries::with_limit(MAX_ENTRY_BYTES), "test", MAX_ENTRY_BYTES).unwrap()
}

fn endpoints(port: u16) -> Endpoints {
    let mut e = Endpoints::default();
    e.client.port = port;
    e.client.token_url = TOKEN_URL.into();
    e.device = DeviceEndpoints {
        usercode_url: "https://auth.test/deviceauth/usercode".into(),
        token_url: "https://auth.test/deviceauth/token".into(),
        verification_uri: "https://auth.test/codex/device".into(),
    };
    e
}

fn param<'a>(url: &'a str, name: &str) -> &'a str {
    url.split(['?', '&'])
        .find_map(|kv| kv.strip_prefix(&format!("{name}=")))
        .unwrap_or_else(|| panic!("{name} in {url}"))
}

/// Plays the browser: follows the authorize URL's redirect to the loopback listener.
struct Browser {
    opened: Vec<String>,
    device_codes: Vec<String>,
}

impl SignInUi for Browser {
    fn open(&mut self, url: &str) {
        self.opened.push(url.to_owned());
        let redirect = param(url, "redirect_uri").replace("%3A", ":").replace("%2F", "/");
        let state = param(url, "state").to_owned();
        let rest = redirect.strip_prefix("http://localhost:").unwrap().to_owned();
        let (port, path) = rest.split_once('/').unwrap();
        let (port, path) = (port.parse::<u16>().unwrap(), path.to_owned());
        std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(
                s,
                "GET /{path}?code=the-code&state={state} HTTP/1.1\r\nHost: localhost\r\n\r\n"
            )
            .unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
        });
    }
    fn device_code(&mut self, _why: &str, code: &DeviceCode) {
        self.device_codes
            .push(format!("{} {}", code.user_code, code.verification_uri));
    }
}

fn stored(store: &dyn SecretStore, id: &str) -> TokenRecord {
    let key = AccountKey::for_account(&AccountId::new(id)).unwrap();
    TokenRecord::decode(&store.read(&key).unwrap().unwrap()).unwrap()
}

#[test]
fn browser_sign_in_stores_the_token_record_under_the_chatgpt_account_id() {
    let http = Queue::default().answer(TOKEN_URL, token_answer("acct-1", "r1", NOW + 864000));
    let store = secrets();
    let clock = FakeClock(Arc::new(Mutex::new(NOW)));
    let mut ui = Browser {
        opened: vec![],
        device_codes: vec![],
    };
    let account = sign_in_codex(&endpoints(0), &http, &clock, &store, &mut ui).unwrap();
    assert_eq!(account.id.as_str(), "codex:acct-1");
    assert_eq!(account.provider, ProviderId::Codex);
    assert_eq!(account.source, AccountSource::SignedIn);
    assert_eq!(account.label, "me@example.com");
    assert!(ui.device_codes.is_empty(), "no device code when the browser flow runs");
    let url = &ui.opened[0];
    assert!(url.starts_with("https://auth.openai.com/oauth/authorize?client_id=app_EMoamEEZ73f0CkXaXp7hrann&"));
    for p in [
        "code_challenge_method=S256",
        "codex_cli_simplified_flow=true",
        "id_token_add_organizations=true",
    ] {
        assert!(url.contains(p), "{p} in {url}");
    }
    let record = stored(&store, "codex:acct-1");
    assert_eq!(record.refresh_token.as_ref().map(Secret::expose), Some("r1"));
    assert_eq!(
        record.expires_at,
        Some(UnixTime(NOW + 864000)),
        "expiry from the access token"
    );
    assert_eq!(record.provider_account_id.as_deref(), Some("acct-1"));
    let sent = http.sent();
    assert_eq!(sent.len(), 1);
    let body = &sent[0].1;
    assert!(
        body.starts_with("grant_type=authorization_code&code=the-code&"),
        "form body: {body}"
    );
    assert!(body.contains("code_verifier=") && !body.contains("state="), "{body}");
}

#[test]
fn taken_loopback_port_falls_back_to_the_device_code() {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let http = Queue::default()
        .answer(
            "https://auth.test/deviceauth/usercode",
            HttpResponse::json(
                200,
                r#"{"device_auth_id":"dev-1","user_code":"ABCD-1234","interval":"5"}"#,
            ),
        )
        .answer(
            "https://auth.test/deviceauth/token",
            HttpResponse::json(403, r#"{"error":{"code":"deviceauth_authorization_pending"}}"#),
        )
        .answer(
            "https://auth.test/deviceauth/token",
            HttpResponse::json(200, r#"{"authorization_code":"dc-code","code_verifier":"dc-verifier"}"#),
        )
        .answer(TOKEN_URL, token_answer("acct-2", "r2", NOW + 864000));
    let store = secrets();
    let clock = FakeClock(Arc::new(Mutex::new(NOW)));
    let mut ui = Browser {
        opened: vec![],
        device_codes: vec![],
    };
    let account = sign_in_codex(&endpoints(port), &http, &clock, &store, &mut ui).unwrap();
    assert_eq!(account.id.as_str(), "codex:acct-2");
    assert!(ui.opened.is_empty(), "no browser flow on a taken port");
    assert_eq!(
        ui.device_codes,
        vec!["ABCD-1234 https://auth.test/codex/device".to_string()]
    );
    let sent = http.sent();
    let urls: Vec<_> = sent.iter().map(|(u, _)| u.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://auth.test/deviceauth/usercode",
            "https://auth.test/deviceauth/token",
            "https://auth.test/deviceauth/token",
            TOKEN_URL
        ]
    );
    assert!(sent[1].1.contains(r#""device_auth_id":"dev-1""#));
    let exchange = &sent[3].1;
    assert!(exchange.contains("code=dc-code") && exchange.contains("code_verifier=dc-verifier"));
    assert!(
        exchange.contains("redirect_uri=https%3A%2F%2Fauth.openai.com%2Fdeviceauth%2Fcallback"),
        "{exchange}"
    );
    assert_eq!(*clock.0.lock().unwrap(), NOW + 10, "two polls, 5 s apart");
    assert_eq!(
        stored(&store, "codex:acct-2")
            .refresh_token
            .as_ref()
            .map(Secret::expose),
        Some("r2")
    );
    drop(taken);
}

#[test]
fn expired_token_is_refreshed_once_and_stored() {
    let store = secrets();
    let id = AccountId::new("codex:acct-1");
    let old = TokenRecord {
        access_token: Secret::new(jwt("acct-1", "me@example.com", NOW - 5)),
        refresh_token: Some(Secret::new("r1")),
        expires_at: Some(UnixTime(NOW - 5)),
        provider_account_id: Some("acct-1".into()),
    };
    store
        .write(&AccountKey::for_account(&id).unwrap(), &old.encode())
        .unwrap();
    let http = Queue::default().answer(TOKEN_URL, token_answer("acct-1", "r2", NOW + 864000));
    let client = endpoints(0).client;
    let account = SignedInAccount::new(&headroom_core::AccountRecord {
        id: id.clone(),
        provider: headroom_core::ProviderId::Codex,
        source: headroom_core::AccountSource::SignedIn,
        label: "me@example.com".into(),
        hidden: false,
    })
    .unwrap();
    let refresher = Refresher::new();
    let refresh = |r: &TokenRecord| headroom_providers::codex_sign_in::refresh(&client, r, &http, UnixTime(NOW));
    let fresh = refresher.current(&account, &store, UnixTime(NOW), &refresh).unwrap();
    assert_eq!(fresh.expires_at, Some(UnixTime(NOW + 864000)));
    assert_eq!(fresh.refresh_token.as_ref().map(Secret::expose), Some("r2"));
    let again = refresher
        .current(&account, &store, UnixTime(NOW + 1), &refresh)
        .unwrap();
    assert_eq!(again.refresh_token.as_ref().map(Secret::expose), Some("r2"));
    let sent = http.sent();
    assert_eq!(sent.len(), 1, "the stored fresh record is used, no second refresh");
    assert_eq!(
        sent[0].1,
        "grant_type=refresh_token&refresh_token=r1&client_id=app_EMoamEEZ73f0CkXaXp7hrann"
    );
}

#[test]
fn detected_account_of_the_same_login_gets_the_same_account_id() {
    let auth =
        json!({ "tokens": { "access_token": jwt("acct-1", "me@example.com", NOW + 10), "account_id": "acct-1" } });
    let detected =
        headroom_providers::codex::parse_auth(std::path::Path::new("auth.json"), auth.to_string().as_bytes())
            .unwrap()
            .unwrap();
    let http = Queue::default().answer(TOKEN_URL, token_answer("acct-1", "r1", NOW + 864000));
    let clock = FakeClock(Arc::new(Mutex::new(NOW)));
    let mut ui = Browser {
        opened: vec![],
        device_codes: vec![],
    };
    let account = sign_in_codex(&endpoints(0), &http, &clock, &secrets(), &mut ui).unwrap();
    assert_eq!(
        headroom_core::refresh::account_id(ProviderId::Codex, &detected),
        account.id.as_str()
    );
}

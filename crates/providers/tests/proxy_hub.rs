//! Proxy Hub Account Source (ticket #17) through the Claude, Codex and Grok Provider modules,
//! against a fake CLIProxyAPI that follows its management API (cliproxy-source
//! internal/api/handlers/management/api_tools.go and auth_files.go): auth-files lists the logins,
//! api-call relays a request with $TOKEN$ replaced by the stored token.
//!
//! The differential test reads every recorded upstream response once directly and once through
//! the hub; the usage reports (or errors) must be identical.

use std::path::Path;
use std::sync::Mutex;

use headroom_core::http::Method;
use headroom_core::proxy_hub::{self, HubError, HubTransport, HubUrl};
use headroom_core::refresh::{Engine, Trigger};
use headroom_core::{
    AccountSnapshot, AccountSource, AccountStatus, DetectedAccount, HttpRequest, HttpResponse, HttpTransport, Provider,
    ProviderError, ProviderId, Secret, Snapshot, TransportError, UnixTime, UsageReport,
};
use headroom_providers::{ClaudeProvider, CodexProvider, GrokProvider};
use serde_json::{Value, json};

const HUB: &str = "http://127.0.0.1:8317";
const KEY: &str = "management-key-123";
const NOW: i64 = 1_796_400_000;
const GROK_BILLING: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
/// The tokens the hub holds; Headroom must never send or see them.
const TOKENS: [(&str, &str); 3] = [
    ("idx-claude", "sk-ant-oat-REAL"),
    ("idx-codex", "codex-REAL"),
    ("idx-xai", "xai-REAL"),
];

/// Each request's URL, bearer and headers (sorted by name).
type Sent = Vec<(String, Option<String>, Vec<(String, String)>)>;

/// The Provider endpoints: answers each URL from a fixed list and logs the bearer it got.
struct Upstream {
    answers: Vec<(String, HttpResponse)>,
    sent: Mutex<Sent>,
}

impl Upstream {
    fn new(answers: Vec<(String, HttpResponse)>) -> Self {
        Self {
            answers,
            sent: Mutex::new(Vec::new()),
        }
    }
}

impl HttpTransport for Upstream {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let bearer = request.bearer.as_ref().map(|s| s.expose().to_owned());
        let mut headers = request.headers.clone();
        headers.sort();
        self.sent.lock().unwrap().push((request.url.clone(), bearer, headers));
        self.answers
            .iter()
            .find(|(url, _)| *url == request.url)
            .map(|(_, r)| r.clone())
            .ok_or_else(|| TransportError {
                url: request.url.clone(),
                reason: "no recorded response".into(),
            })
    }
}

/// One management request as the fake hub got it.
struct Logged {
    url: String,
    bearer: Option<String>,
    header_names: Vec<String>,
    body: String,
}

/// A fake CLIProxyAPI: management key check, auth-files, api-call with $TOKEN$ substitution.
struct FakeHub {
    files: Value,
    upstream: Upstream,
    log: Mutex<Vec<Logged>>,
}

impl FakeHub {
    fn new(files: Value, upstream: Upstream) -> Self {
        Self {
            files,
            upstream,
            log: Mutex::new(Vec::new()),
        }
    }
}

impl HttpTransport for FakeHub {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let body = String::from_utf8(request.body.clone().unwrap_or_default()).unwrap();
        let bearer = request.bearer.as_ref().map(|s| s.expose().to_owned());
        self.log.lock().unwrap().push(Logged {
            url: request.url.clone(),
            bearer: bearer.clone(),
            header_names: request.headers.iter().map(|(k, _)| k.clone()).collect(),
            body: body.clone(),
        });
        if bearer.as_deref() != Some(KEY) {
            return Ok(HttpResponse::json(401, r#"{"error":"invalid management key"}"#));
        }
        if request.url == format!("{HUB}/v0/management/auth-files") && request.method == Method::Get {
            return Ok(HttpResponse::json(200, self.files.to_string()));
        }
        assert_eq!(request.url, format!("{HUB}/v0/management/api-call"));
        let call: Value = serde_json::from_str(&body).unwrap();
        let index = call["auth_index"].as_str().unwrap();
        let token = TOKENS.iter().find(|(i, _)| *i == index).unwrap().1;
        let mut relayed = match call["method"].as_str().unwrap() {
            "GET" => HttpRequest::get(call["url"].as_str().unwrap()),
            m => panic!("unexpected method {m}"),
        };
        for (name, value) in call["header"].as_object().unwrap() {
            let value = value.as_str().unwrap();
            if name == "Authorization" {
                let substituted = value.replace("$TOKEN$", token);
                relayed = relayed.bearer(Secret::new(substituted.strip_prefix("Bearer ").unwrap()));
            } else {
                relayed = relayed.header(name, value);
            }
        }
        let Ok(answer) = self.upstream.send(&relayed) else {
            return Ok(HttpResponse::json(502, r#"{"error":"request failed"}"#));
        };
        let header: serde_json::Map<String, Value> =
            answer.headers.iter().map(|(k, v)| (k.clone(), json!([v]))).collect();
        Ok(HttpResponse::json(
            200,
            json!({
                "status_code": answer.status,
                "header": header,
                "body": String::from_utf8(answer.body).unwrap(),
            })
            .to_string(),
        ))
    }
}

fn fixture(provider: &str, name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/{provider}/{name}"))).unwrap()
}

fn home(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("headroom-hub-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Providers {
    claude: ClaudeProvider,
    codex: CodexProvider,
    grok: GrokProvider,
}

impl Providers {
    fn new() -> Self {
        Self {
            claude: ClaudeProvider::from_env(),
            codex: CodexProvider::with_home(home("codex")),
            grok: GrokProvider::with_home(home("grok")),
        }
    }

    fn all(&self) -> [&dyn Provider; 3] {
        [&self.claude, &self.codex, &self.grok]
    }
}

fn auth_files() -> Value {
    json!({"files": [
        {"id": "claude-a.json", "name": "claude-a.json", "provider": "claude", "type": "claude",
         "auth_index": "idx-claude", "email": "a@example.com", "disabled": false},
        {"id": "codex-b.json", "name": "codex-b.json", "provider": "codex", "type": "codex",
         "auth_index": "idx-codex", "email": "b@example.com", "disabled": false,
         "id_token": {"chatgpt_account_id": "acct-b", "plan_type": "plus"}},
        {"id": "xai-c.json", "name": "xai-c.json", "provider": "xai", "type": "xai",
         "auth_index": "idx-xai", "email": "c@example.com", "disabled": false},
        {"id": "gemini-d.json", "name": "gemini-d.json", "provider": "gemini",
         "auth_index": "idx-gemini", "email": "d@example.com", "disabled": false}
    ]})
}

fn upstream(p: &Providers) -> Upstream {
    Upstream::new(vec![
        (
            p.claude.usage_url(),
            HttpResponse::json(200, fixture("claude", "usage-live-max.json")),
        ),
        (
            p.claude.profile_url(),
            HttpResponse::json(200, fixture("claude", "profile-live-max.json")),
        ),
        (
            p.codex.usage_url(),
            HttpResponse::json(200, fixture("codex", "plus-both-windows.json")),
        ),
        (
            GROK_BILLING.into(),
            HttpResponse::json(200, fixture("grok", "monthly.json")),
        ),
    ])
}

fn hub_round(hub: &FakeHub, p: &Providers, engine: &Mutex<Engine>, key: &str) -> proxy_hub::HubRound {
    let url = HubUrl::parse(HUB).unwrap();
    proxy_hub::round(
        engine,
        &url,
        &Secret::new(key),
        &p.all(),
        hub,
        Trigger::Scheduled,
        &|| UnixTime(NOW),
    )
}

/// AC 1 + 2: Claude, Codex and xAI auth files each show as a Proxy Hub Account with the Usage
/// Windows of the relayed answers; every api-call carries $TOKEN$, never a real token, and the
/// management key only as the Authorization header.
#[test]
fn hub_accounts_read_through_api_call_with_the_token_placeholder() {
    let p = Providers::new();
    let hub = FakeHub::new(auth_files(), upstream(&p));
    let engine = Mutex::new(Engine::new(None));
    let round = hub_round(&hub, &p, &engine, KEY);
    assert_eq!(round.hub, Ok(()));
    let ids: Vec<_> = round.accounts.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["claude:a@example.com", "codex:acct-b", "grok:c@example.com"]);
    for a in &round.accounts {
        assert_eq!(a.source, AccountSource::ProxyHub);
        let AccountStatus::Ok(report) = &a.status else {
            panic!("{}: {:?}", a.id, a.status)
        };
        assert!(!report.windows.is_empty(), "{}: Usage Windows", a.id);
    }
    let log = hub.log.lock().unwrap();
    assert_eq!(
        log.iter().filter(|l| l.url.ends_with("/api-call")).count(),
        4,
        "claude usage + profile, codex, grok"
    );
    for l in log.iter() {
        assert_eq!(
            l.bearer.as_deref(),
            Some(KEY),
            "{}: management key as Authorization",
            l.url
        );
        assert!(!l.header_names.iter().any(|h| h.eq_ignore_ascii_case("authorization")));
        assert!(
            !l.body.contains(KEY),
            "{}: the management key is not in the body",
            l.url
        );
        for (_, token) in TOKENS {
            assert!(!l.body.contains(token), "{}: no real token", l.url);
        }
        if l.url.ends_with("/api-call") {
            let call: Value = serde_json::from_str(&l.body).unwrap();
            assert_eq!(call["header"]["Authorization"], "Bearer $TOKEN$");
        }
    }
    // The upstream got the hub's tokens, substituted by the hub.
    let sent = hub.upstream.sent.lock().unwrap();
    assert!(
        sent.iter()
            .all(|(_, b, _)| TOKENS.iter().any(|(_, t)| Some(*t) == b.as_deref()))
    );
    // Nothing printable carries the key.
    assert!(!format!("{round:?}").contains(KEY));
}

/// AC 2: the hub transport refuses to relay a real token or a cookie.
#[test]
fn hub_transport_refuses_a_request_with_a_real_token() {
    let p = Providers::new();
    let hub = FakeHub::new(auth_files(), upstream(&p));
    let url = HubUrl::parse(HUB).unwrap();
    let key = Secret::new(KEY);
    let relay = HubTransport {
        hub: &url,
        key: &key,
        auth_index: "idx-codex",
        inner: &hub,
    };
    let real = HttpRequest::get(p.codex.usage_url()).bearer(Secret::new("codex-REAL"));
    assert!(relay.send(&real).is_err());
    let cookie = HttpRequest::get(p.codex.usage_url())
        .bearer(Secret::new("$TOKEN$"))
        .cookie(Secret::new("session=REAL"));
    assert!(relay.send(&cookie).is_err());
    assert!(hub.log.lock().unwrap().is_empty(), "nothing reached the hub");
}

/// AC 3: a non-loopback hub URL is refused with a message naming the URL.
#[test]
fn non_loopback_hub_urls_are_refused_naming_the_url() {
    for url in [
        "http://192.168.1.20:8317",
        "https://hub.example.com",
        "http://127.0.0.1.example.com:8317",
        "http://user@127.0.0.1:8317",
        "http://[2001:db8::1]:8317",
        "http://127.0.0.1:0",
        "http://127.0.0.1:8317/v0",
        "ftp://127.0.0.1",
    ] {
        let e = HubUrl::parse(url).unwrap_err();
        assert!(e.to_string().contains(url), "{e}");
    }
    for url in [
        "http://127.0.0.1:8317",
        "http://localhost:8317/",
        "https://[::1]:8317",
        "http://127.8.0.1",
    ] {
        assert!(HubUrl::parse(url).is_ok(), "{url}");
    }
}

/// AC 4: a disabled auth file shows as disabled and is not read; a wrong management key shows
/// the hub, and every hub Account read before, as login broken.
#[test]
fn disabled_files_show_disabled_and_a_wrong_key_breaks_the_hub_login() {
    let p = Providers::new();
    let mut files = auth_files();
    files["files"][1]["disabled"] = json!(true);
    let hub = FakeHub::new(files, upstream(&p));
    let engine = Mutex::new(Engine::new(None));
    let round = hub_round(&hub, &p, &engine, KEY);
    let codex = round.accounts.iter().find(|a| a.id == "codex:acct-b").unwrap();
    assert!(
        matches!(codex.status, AccountStatus::Disabled { .. }),
        "{:?}",
        codex.status
    );
    assert!(
        !hub.upstream
            .sent
            .lock()
            .unwrap()
            .iter()
            .any(|(u, ..)| *u == p.codex.usage_url()),
        "a disabled file is not read"
    );

    let wrong = hub_round(&hub, &p, &engine, "wrong-key");
    let Err(e @ HubError::KeyRefused { .. }) = &wrong.hub else {
        panic!("{:?}", wrong.hub)
    };
    assert!(e.to_string().contains("login broken"), "{e}");
    assert_eq!(wrong.accounts.len(), 3);
    for a in &wrong.accounts {
        assert!(
            matches!(a.status, AccountStatus::Failed(ProviderError::LoginBroken { .. })),
            "{}: {:?}",
            a.id,
            a.status
        );
    }
}

fn snap(id: &str, provider: ProviderId, source: AccountSource, label: &str) -> AccountSnapshot {
    AccountSnapshot {
        id: id.into(),
        provider,
        source,
        label: label.into(),
        status: AccountStatus::Ok(UsageReport {
            subscription: None,
            windows: Vec::new(),
            balances: Vec::new(),
            reset_credits: None,
        }),
    }
}

/// AC 5: the same login as a Detected Account and on the hub shows once, as the hub's; an Account
/// signed in inside Headroom wins over the hub (spec, "Account identity").
#[test]
fn the_same_login_detected_and_on_the_hub_shows_once() {
    let p = Providers::new();
    let hub = FakeHub::new(auth_files(), upstream(&p));
    let engine = Mutex::new(Engine::new(None));
    let round = hub_round(&hub, &p, &engine, KEY);
    let mut snapshot = Snapshot {
        taken_at: UnixTime(NOW),
        accounts: vec![
            snap(
                "codex:acct-b",
                ProviderId::Codex,
                AccountSource::Detected,
                "b@example.com",
            ),
            // Claude Code's login file carries an account uuid the hub does not report: same e-mail.
            snap(
                "claude:uuid-1",
                ProviderId::Claude,
                AccountSource::Detected,
                "a@example.com",
            ),
            snap(
                "grok:c@example.com",
                ProviderId::Grok,
                AccountSource::SignedIn,
                "c@example.com",
            ),
            snap(
                "codex:acct-z",
                ProviderId::Codex,
                AccountSource::Detected,
                "z@example.com",
            ),
        ],
    };
    proxy_hub::merge(&mut snapshot, round.accounts);
    let mut got: Vec<_> = snapshot.accounts.iter().map(|a| (a.id.as_str(), a.source)).collect();
    got.sort_by_key(|(id, _)| id.to_string());
    assert_eq!(
        got,
        [
            ("claude:a@example.com", AccountSource::ProxyHub),
            ("codex:acct-b", AccountSource::ProxyHub),
            ("codex:acct-z", AccountSource::Detected),
            ("grok:c@example.com", AccountSource::SignedIn),
        ]
    );
}

/// Differential: each Provider mapper gives the same result read directly and read through the
/// hub, on every recorded upstream response and on 429 / 401 / 500 answers.
#[test]
fn hub_transport_and_direct_transport_give_identical_reports() {
    let p = Providers::new();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let list = |provider: &str, prefix: &str| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir.join(provider))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(prefix) && n.ends_with(".json") && !n.ends_with(".herdr.json"))
            .collect();
        names.sort();
        names
    };
    let mut cases: Vec<(ProviderId, Vec<(String, HttpResponse)>)> = Vec::new();
    for name in list("codex", "") {
        cases.push((
            ProviderId::Codex,
            vec![(p.codex.usage_url(), HttpResponse::json(200, fixture("codex", &name)))],
        ));
    }
    for name in list("grok", "") {
        cases.push((
            ProviderId::Grok,
            vec![(GROK_BILLING.into(), HttpResponse::json(200, fixture("grok", &name)))],
        ));
    }
    let profile = HttpResponse::json(200, fixture("claude", "profile-live-max.json"));
    for name in list("claude", "usage-") {
        cases.push((
            ProviderId::Claude,
            vec![
                (p.claude.usage_url(), HttpResponse::json(200, fixture("claude", &name))),
                (p.claude.profile_url(), profile.clone()),
            ],
        ));
    }
    let mut limited = HttpResponse::json(429, "{}");
    limited.headers.push(("retry-after".into(), "120".into()));
    for status in [limited, HttpResponse::json(401, "{}"), HttpResponse::json(500, "oops")] {
        cases.push((ProviderId::Codex, vec![(p.codex.usage_url(), status.clone())]));
        cases.push((ProviderId::Grok, vec![(GROK_BILLING.into(), status.clone())]));
        cases.push((
            ProviderId::Claude,
            vec![
                (p.claude.usage_url(), status.clone()),
                (p.claude.profile_url(), profile.clone()),
            ],
        ));
    }
    let url = HubUrl::parse(HUB).unwrap();
    let key = Secret::new(KEY);
    let mut compared = 0;
    for (provider_id, recorded) in cases {
        let providers = p.all();
        let provider = *providers.iter().find(|x| x.id() == provider_id).unwrap();
        let (index, token) = match provider_id {
            ProviderId::Claude => TOKENS[0],
            ProviderId::Codex => TOKENS[1],
            _ => TOKENS[2],
        };
        let account = |token: &str| DetectedAccount {
            provider: provider_id,
            label: "x@example.com".into(),
            provider_account_id: Some("acct-x".into()),
            source: "/dev/null".into(),
            access_token: Secret::new(token),
            expires_at: None,
        };
        let direct = Upstream::new(recorded.clone());
        let want = provider.read_usage(&account(token), &direct, UnixTime(NOW));
        let hub = FakeHub::new(auth_files(), Upstream::new(recorded.clone()));
        let relay = HubTransport {
            hub: &url,
            key: &key,
            auth_index: index,
            inner: &hub,
        };
        let got = provider.read_usage(&account("$TOKEN$"), &relay, UnixTime(NOW));
        let what: Vec<_> = recorded.iter().map(|(u, r)| (u.clone(), r.status)).collect();
        assert_eq!(got, want, "{provider_id:?} {what:?}");
        assert_eq!(
            *direct.sent.lock().unwrap(),
            *hub.upstream.sent.lock().unwrap(),
            "same upstream requests"
        );
        compared += 1;
    }
    assert!(compared >= 20, "compared {compared}");
}

/// Settings API: connect refuses a non-loopback URL and a wrong key and then stores nothing; a
/// good key goes to the keychain only, the URL and the listed Accounts to the state store.
#[test]
fn connect_stores_the_key_in_the_keychain_only_after_the_hub_answers() {
    use headroom_core::{ChunkedStore, MAX_ENTRY_BYTES, MemoryEntries, SecretStore, Store};
    let p = Providers::new();
    let hub = FakeHub::new(auth_files(), upstream(&p));
    let dir = home("store");
    let path = dir.join("state.sqlite3");
    let _ = std::fs::remove_file(&path);
    let store = Store::open(&path).unwrap();
    let secrets = ChunkedStore::new(MemoryEntries::with_limit(MAX_ENTRY_BYTES), "test", MAX_ENTRY_BYTES).unwrap();

    let far = proxy_hub::connect("http://10.0.0.5:8317", &Secret::new(KEY), &hub, &secrets, &store).unwrap_err();
    assert!(far.to_string().contains("http://10.0.0.5:8317"), "{far}");
    let wrong = proxy_hub::connect(HUB, &Secret::new("nope"), &hub, &secrets, &store).unwrap_err();
    assert!(wrong.to_string().contains("login broken"), "{wrong}");
    assert_eq!(store.proxy_hub().unwrap(), None);
    assert_eq!(secrets.read(&proxy_hub::key_entry()).unwrap(), None);
    assert_eq!(proxy_hub::configured(&store, &secrets).unwrap(), None);

    let listed = proxy_hub::connect(HUB, &Secret::new(KEY), &hub, &secrets, &store).unwrap();
    assert_eq!(listed.len(), 3);
    let (url, key) = proxy_hub::configured(&store, &secrets).unwrap().unwrap();
    assert_eq!(url.as_str(), HUB);
    assert_eq!(key.expose(), KEY);
    let records = store.accounts().unwrap();
    assert_eq!(records.len(), 3);
    assert!(records.iter().all(|r| r.source == AccountSource::ProxyHub));
    let raw = std::fs::read(&path).unwrap();
    assert!(
        !raw.windows(KEY.len()).any(|w| w == KEY.as_bytes()),
        "the key is not in the state store"
    );
}

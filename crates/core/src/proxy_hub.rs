//! The Proxy Hub Account Source (spec, "Account Sources"): a CLIProxyAPI on this machine that
//! holds Provider logins. Accounts come from `GET /v0/management/auth-files`; usage reads go
//! through `POST /v0/management/api-call` with the literal `Bearer $TOKEN$` header, which the hub
//! replaces with the token it holds, so Headroom never sees a Provider token. [`HubTransport`] is
//! the transport the existing Provider modules read through.

use std::fmt;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::Value;

use crate::account::{AccountId, AccountRecord, AccountSource};
use crate::http::{HttpRequest, HttpResponse, HttpTransport, Method, TransportError};
use crate::provider::{DetectedAccount, Provider, ProviderError, ProviderId};
use crate::refresh::{self, Engine, Trigger};
use crate::secret::Secret;
use crate::secret_store::{AccountKey, SecretStore};
use crate::snapshot::{AccountSnapshot, AccountStatus, Snapshot};
use crate::store::Store;
use crate::usage::UnixTime;

/// The placeholder CLIProxyAPI replaces with the Account's stored token. The only bearer value a
/// [`HubTransport`] relays.
pub const TOKEN_PLACEHOLDER: &str = "$TOKEN$";

/// The default hub address (design.md, Add account sheet).
pub const DEFAULT_HUB_URL: &str = "http://127.0.0.1:8317";

/// A Proxy Hub base URL on a loopback address (v1 accepts no other, spec open question 5):
/// `http` or `https`, host `localhost`, `127.0.0.0/8` or `[::1]`, an optional port, no path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubUrl(String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubUrlError {
    pub url: String,
    pub reason: &'static str,
}

impl fmt::Display for HubUrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Proxy Hub URL {:?} refused: {}", self.url, self.reason)
    }
}

impl std::error::Error for HubUrlError {}

impl HubUrl {
    pub fn parse(url: &str) -> Result<Self, HubUrlError> {
        let refuse = |reason| HubUrlError {
            url: url.to_owned(),
            reason,
        };
        let trimmed = url.trim();
        let rest = trimmed
            .strip_prefix("http://")
            .or_else(|| trimmed.strip_prefix("https://"))
            .ok_or_else(|| refuse("the URL must start with http:// or https://"))?;
        let authority = rest.strip_suffix('/').unwrap_or(rest);
        if authority.contains(['/', '?', '#']) {
            return Err(refuse("the URL must be the hub's address only, with no path"));
        }
        if authority.contains('@') {
            return Err(refuse("the URL must not carry a user name or password"));
        }
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (h, after) = v6
                .split_once(']')
                .ok_or_else(|| refuse("the IPv6 address has no closing ]"))?;
            match after {
                "" => (h, None),
                _ => (
                    h,
                    Some(
                        after
                            .strip_prefix(':')
                            .ok_or_else(|| refuse("unexpected text after the host"))?,
                    ),
                ),
            }
        } else {
            match authority.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (authority, None),
            }
        };
        if let Some(digits) = port
            && (!digits.bytes().all(|b| b.is_ascii_digit())
                || digits.parse::<u16>().is_ok_and(|p| p == 0)
                || digits.parse::<u16>().is_err())
        {
            return Err(refuse("the port is not a number from 1 to 65535"));
        }
        let loopback =
            host.eq_ignore_ascii_case("localhost") || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
        if !loopback {
            return Err(refuse(
                "Headroom connects only to a Proxy Hub on this machine (localhost, 127.0.0.1 or [::1]) in v1",
            ));
        }
        let scheme = if trimmed.starts_with("https://") {
            "https"
        } else {
            "http"
        };
        Ok(Self(format!("{scheme}://{}", authority.to_ascii_lowercase())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn auth_files_url(&self) -> String {
        format!("{}/v0/management/auth-files", self.0)
    }

    pub fn api_call_url(&self) -> String {
        format!("{}/v0/management/api-call", self.0)
    }
}

impl fmt::Display for HubUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One auth file on the hub whose Provider Headroom has a module for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubAccount {
    pub provider: ProviderId,
    /// The hub's handle for the login, sent with every api-call.
    pub auth_index: String,
    /// The auth file name, shown when the login has no e-mail.
    pub name: String,
    pub email: Option<String>,
    /// The Provider's own account id where the hub reports it (Codex: `chatgpt_account_id`).
    pub provider_account_id: Option<String>,
    pub disabled: bool,
}

impl HubAccount {
    /// The Provider account key: the Provider's own id, else the e-mail, else the hub's
    /// auth_index. The same login detected on this machine gets the same key where the hub
    /// reports the same identifier (spec, "Account identity").
    fn key(&self) -> String {
        self.provider_account_id
            .clone()
            .or_else(|| self.email.clone())
            .unwrap_or_else(|| format!("proxy-hub/{}", self.auth_index))
    }

    /// The stable Account id, `<provider key>:<account key>`.
    pub fn id(&self) -> String {
        format!("{}:{}", self.provider.key(), self.key())
    }

    pub fn label(&self) -> String {
        self.email.clone().unwrap_or_else(|| self.name.clone())
    }

    /// The account a Provider module reads: its token is the `$TOKEN$` placeholder, which only
    /// the hub can turn into the real one.
    pub fn as_detected(&self, hub: &HubUrl) -> DetectedAccount {
        DetectedAccount {
            provider: self.provider,
            label: self.label(),
            provider_account_id: Some(self.key()),
            source: PathBuf::from(format!("{hub}/{}", self.name)),
            access_token: Secret::new(TOKEN_PLACEHOLDER),
            expires_at: None,
        }
    }
}

/// The Provider module that reads a CLIProxyAPI provider type; `None` when Headroom has none.
pub fn provider_of(kind: &str) -> Option<ProviderId> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "claude" | "anthropic" => Some(ProviderId::Claude),
        "codex" => Some(ProviderId::Codex),
        "xai" | "grok" => Some(ProviderId::Grok),
        _ => None,
    }
}

/// Parses an auth-files answer: one [`HubAccount`] per auth file of a Provider Headroom reads,
/// disabled ones included. Auth files of other Providers are skipped. `url` names the request in
/// errors.
pub fn parse_auth_files(body: &[u8], url: &str) -> Result<Vec<HubAccount>, String> {
    let doc: Value = serde_json::from_slice(body).map_err(|e| format!("{url}: body is not JSON: {e}"))?;
    let files = doc
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{url}: no `files` array"))?;
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let mut out = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let kind = text(f.get("provider"))
            .or_else(|| text(f.get("type")))
            .unwrap_or_default();
        let Some(provider) = provider_of(&kind) else {
            continue;
        };
        let name = text(f.get("name"))
            .or_else(|| text(f.get("id")))
            .unwrap_or_else(|| format!("files[{i}]"));
        let auth_index = match f.get("auth_index") {
            Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_owned(),
            Some(Value::Number(n)) => n.to_string(),
            other => return Err(format!("{url}: auth file {name} has no auth_index (got {other:?})")),
        };
        let disabled = match f.get("disabled") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(other) => return Err(format!("{url}: auth file {name}: `disabled` is {other}, not a boolean")),
        };
        out.push(HubAccount {
            provider,
            auth_index,
            name,
            email: text(f.get("email")),
            provider_account_id: text(f.pointer("/id_token/chatgpt_account_id")),
            disabled,
        });
    }
    Ok(out)
}

/// Why the hub could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HubError {
    /// HTTP 401/403 to a management request: the management key is wrong.
    KeyRefused {
        url: String,
        status: u16,
    },
    Unreachable {
        url: String,
        reason: String,
    },
    Unexpected {
        url: String,
        reason: String,
    },
}

impl fmt::Display for HubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HubError::KeyRefused { url, status } => {
                write!(
                    f,
                    "Proxy Hub: login broken: {url} refused the management key (HTTP {status})"
                )
            }
            HubError::Unreachable { url, reason } => write!(f, "Proxy Hub: could not reach {url}: {reason}"),
            HubError::Unexpected { url, reason } => write!(f, "Proxy Hub: unexpected response from {url}: {reason}"),
        }
    }
}

impl std::error::Error for HubError {}

/// Lists the hub's Accounts. The management key goes only into the Authorization header.
pub fn list_accounts(hub: &HubUrl, key: &Secret, http: &dyn HttpTransport) -> Result<Vec<HubAccount>, HubError> {
    let url = hub.auth_files_url();
    let request = HttpRequest::get(&url)
        .header("Accept", "application/json")
        .bearer(key.clone());
    let response = http.send(&request).map_err(|e| HubError::Unreachable {
        url: url.clone(),
        reason: e.reason,
    })?;
    match response.status {
        200..=299 => parse_auth_files(&response.body, &url).map_err(|reason| HubError::Unexpected { url, reason }),
        401 | 403 => Err(HubError::KeyRefused {
            url,
            status: response.status,
        }),
        status => Err(HubError::Unexpected {
            url,
            reason: format!("HTTP {status}"),
        }),
    }
}

/// Relays a Provider module's request through the hub's api-call for one auth file. It refuses
/// any request whose bearer is not the `$TOKEN$` placeholder or that carries a cookie, so a real
/// Provider token can never be sent to the hub.
pub struct HubTransport<'a> {
    pub hub: &'a HubUrl,
    pub key: &'a Secret,
    pub auth_index: &'a str,
    pub inner: &'a dyn HttpTransport,
}

impl HttpTransport for HubTransport<'_> {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let fail = |reason: String| TransportError {
            url: request.url.clone(),
            reason,
        };
        if request.cookie.is_some() {
            return Err(fail("the Proxy Hub relays no cookie credentials".into()));
        }
        match &request.bearer {
            Some(b) if b.expose() == TOKEN_PLACEHOLDER => {}
            _ => return Err(fail("the Proxy Hub relays only requests whose token is $TOKEN$".into())),
        }
        let mut header = serde_json::Map::new();
        for (name, value) in &request.headers {
            if name.eq_ignore_ascii_case("authorization") {
                return Err(fail("the Proxy Hub relays no Authorization header of its own".into()));
            }
            header.insert(name.clone(), Value::String(value.clone()));
        }
        header.insert(
            "Authorization".into(),
            Value::String(format!("Bearer {TOKEN_PLACEHOLDER}")),
        );
        let mut call = serde_json::Map::new();
        call.insert("auth_index".into(), Value::String(self.auth_index.to_owned()));
        call.insert(
            "method".into(),
            Value::String(
                match request.method {
                    Method::Get => "GET",
                    Method::Post => "POST",
                }
                .into(),
            ),
        );
        call.insert("url".into(), Value::String(request.url.clone()));
        call.insert("header".into(), Value::Object(header));
        if let Some(body) = &request.body {
            let data = String::from_utf8(body.clone()).map_err(|_| fail("the request body is not UTF-8".into()))?;
            call.insert("data".into(), Value::String(data));
        }
        let api_call = self.hub.api_call_url();
        let relay = HttpRequest::post(&api_call, Value::Object(call).to_string())
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .bearer(self.key.clone());
        let answer = self
            .inner
            .send(&relay)
            .map_err(|e| fail(format!("Proxy Hub {api_call}: {}", e.reason)))?;
        if answer.status != 200 {
            return Err(fail(format!("Proxy Hub {api_call} answered HTTP {}", answer.status)));
        }
        let doc: Value = serde_json::from_slice(&answer.body)
            .map_err(|e| fail(format!("Proxy Hub {api_call}: body is not JSON: {e}")))?;
        let status = doc
            .get("status_code")
            .and_then(Value::as_u64)
            .and_then(|s| u16::try_from(s).ok())
            .ok_or_else(|| fail(format!("Proxy Hub {api_call}: no status_code")))?;
        let body = match doc.get("body") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::String(s)) => s.clone().into_bytes(),
            Some(other) => return Err(fail(format!("Proxy Hub {api_call}: body is {other}, not a string"))),
        };
        let mut headers = Vec::new();
        if let Some(map) = doc.get("header").and_then(Value::as_object) {
            for (name, values) in map {
                let value = match values {
                    Value::Array(vs) => vs.first().and_then(Value::as_str).unwrap_or_default().to_owned(),
                    Value::String(s) => s.clone(),
                    _ => continue,
                };
                headers.push((name.to_ascii_lowercase(), value));
            }
        }
        Ok(HttpResponse { status, headers, body })
    }
}

/// What one hub refresh found: the hub's state and its Accounts' readings.
#[derive(Clone, Debug, PartialEq)]
pub struct HubRound {
    pub hub: Result<(), HubError>,
    pub accounts: Vec<AccountSnapshot>,
}

/// One refresh of the hub's Accounts. Each enabled Account is read through its Provider module
/// and the refresh lifecycle (`refresh::read_account`), so the backoff and one-read-in-flight
/// rules hold for hub Accounts too. A disabled auth file is not read. When the hub refuses the
/// key, every hub Account read before shows the hub's broken login.
pub fn round(
    engine: &Mutex<Engine>,
    hub: &HubUrl,
    key: &Secret,
    providers: &[&dyn Provider],
    http: &dyn HttpTransport,
    trigger: Trigger,
    now: &dyn Fn() -> UnixTime,
) -> HubRound {
    let lock = || engine.lock().unwrap_or_else(|e| e.into_inner());
    let listed = match list_accounts(hub, key, http) {
        Ok(listed) => listed,
        Err(e) => {
            let known: Vec<AccountSnapshot> = lock()
                .latest_from(AccountSource::ProxyHub)
                .into_iter()
                .map(|a| AccountSnapshot {
                    status: match &e {
                        HubError::KeyRefused { status, .. } => AccountStatus::Failed(ProviderError::LoginBroken {
                            provider: a.provider,
                            reason: format!(
                                "the Proxy Hub at {hub} refused the management key (HTTP {status}); connect the hub again"
                            ),
                        }),
                        HubError::Unreachable { url, reason } => AccountStatus::Failed(ProviderError::Network {
                            provider: a.provider,
                            url: url.clone(),
                            reason: reason.clone(),
                        }),
                        HubError::Unexpected { url, reason } => {
                            AccountStatus::Failed(ProviderError::UnexpectedResponse {
                                provider: a.provider,
                                url: url.clone(),
                                reason: reason.clone(),
                            })
                        }
                    },
                    ..a
                })
                .collect();
            return HubRound {
                hub: Err(e),
                accounts: known,
            };
        }
    };
    let mut accounts = Vec::new();
    for h in listed {
        let id = h.id();
        if h.disabled {
            let a = AccountSnapshot {
                id,
                provider: h.provider,
                source: AccountSource::ProxyHub,
                label: h.label(),
                status: AccountStatus::Disabled {
                    reason: format!("auth file {} is disabled on the Proxy Hub at {hub}", h.name),
                },
            };
            lock().record(a.clone());
            accounts.push(a);
            continue;
        }
        let Some(provider) = providers.iter().find(|p| p.id() == h.provider) else {
            continue;
        };
        let relay = HubTransport {
            hub,
            key,
            auth_index: &h.auth_index,
            inner: http,
        };
        let account = h.as_detected(hub);
        refresh::read_account(
            engine,
            &id,
            AccountSource::ProxyHub,
            *provider,
            &account,
            &relay,
            trigger,
            now,
        );
        if let Some(a) = lock().latest(&id) {
            accounts.push(a.clone());
        }
    }
    HubRound { hub: Ok(()), accounts }
}

/// Puts the hub's Accounts into `snapshot` (spec, "Account identity"): a hub Account replaces a
/// Detected Account of the same login (same id, or same Provider and e-mail label) and gives way
/// to an Account signed in inside Headroom.
pub fn merge(snapshot: &mut Snapshot, hub: Vec<AccountSnapshot>) {
    let same = |a: &AccountSnapshot, b: &AccountSnapshot| {
        a.id == b.id || (a.provider == b.provider && a.label.contains('@') && a.label.eq_ignore_ascii_case(&b.label))
    };
    for h in hub {
        if snapshot
            .accounts
            .iter()
            .any(|a| a.source == AccountSource::SignedIn && same(a, &h))
        {
            continue;
        }
        snapshot
            .accounts
            .retain(|a| !(a.source != AccountSource::SignedIn && same(a, &h)));
        snapshot.accounts.push(h);
    }
}

/// The keychain entry of the hub's management key.
pub fn key_entry() -> AccountKey {
    AccountKey::for_account(&AccountId::new("proxy_hub")).expect("constant key is valid")
}

/// Why connecting a hub failed; nothing is stored then.
#[derive(Debug)]
pub enum ConnectError {
    Url(HubUrlError),
    Hub(HubError),
    Keychain(String),
    Store(String),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnectError::Url(e) => e.fmt(f),
            ConnectError::Hub(e) => e.fmt(f),
            ConnectError::Keychain(e) => write!(f, "Proxy Hub: could not store the management key: {e}"),
            ConnectError::Store(e) => write!(f, "Proxy Hub: could not save the hub: {e}"),
        }
    }
}

impl std::error::Error for ConnectError {}

/// Connects a Proxy Hub (the settings API the Add account sheet calls): checks the URL is
/// loopback, lists the hub's Accounts once with `key`, then stores the key in the keychain, the
/// URL in the state store and each listed Account (source ProxyHub). Nothing is stored on error.
pub fn connect(
    url: &str,
    key: &Secret,
    http: &dyn HttpTransport,
    secrets: &dyn SecretStore,
    store: &Store,
) -> Result<Vec<HubAccount>, ConnectError> {
    connect_then(url, key, http, secrets, |hub, listed| save(store, hub, listed))
}

/// `connect` with the state-store step left to `save` (usually `proxy_hub::save` under the
/// caller's store lock): the hub request and the keychain write run before it, so a caller can
/// hold its store lock only for the save, never across the network call.
pub fn connect_then(
    url: &str,
    key: &Secret,
    http: &dyn HttpTransport,
    secrets: &dyn SecretStore,
    save: impl FnOnce(&HubUrl, &[HubAccount]) -> Result<(), ConnectError>,
) -> Result<Vec<HubAccount>, ConnectError> {
    let hub = HubUrl::parse(url).map_err(ConnectError::Url)?;
    let listed = list_accounts(&hub, key, http).map_err(ConnectError::Hub)?;
    secrets
        .write(&key_entry(), key)
        .map_err(|e| ConnectError::Keychain(e.to_string()))?;
    save(&hub, &listed)?;
    Ok(listed)
}

/// Saves a connected hub: its URL and each listed Account (source ProxyHub) in the state store.
pub fn save(store: &Store, hub: &HubUrl, listed: &[HubAccount]) -> Result<(), ConnectError> {
    store
        .set_proxy_hub(Some(hub))
        .map_err(|e| ConnectError::Store(e.to_string()))?;
    for h in listed {
        store
            .add_account_if_new(&AccountRecord {
                id: AccountId::new(h.id()),
                provider: h.provider,
                source: AccountSource::ProxyHub,
                label: h.label(),
                hidden: false,
            })
            .map_err(|e| ConnectError::Store(e.to_string()))?;
    }
    Ok(())
}

/// The connected hub and its management key, if a hub is connected.
pub fn configured(store: &Store, secrets: &dyn SecretStore) -> Result<Option<(HubUrl, Secret)>, String> {
    with_key(store.proxy_hub().map_err(|e| e.to_string())?, secrets)
}

/// `hub` (the store's `proxy_hub()`, read by the caller) with its management key from `secrets`:
/// lets a caller drop its store lock before the keychain read.
pub fn with_key(hub: Option<HubUrl>, secrets: &dyn SecretStore) -> Result<Option<(HubUrl, Secret)>, String> {
    let Some(hub) = hub else {
        return Ok(None);
    };
    let key = secrets
        .read(&key_entry())
        .map_err(|e| format!("Proxy Hub {hub}: cannot read the management key: {e}"))?
        .ok_or_else(|| format!("Proxy Hub {hub}: no management key in the keychain; connect the hub again"))?;
    Ok(Some((hub, key)))
}

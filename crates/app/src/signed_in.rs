//! Accounts signed in inside Headroom: the Claude browser OAuth sign-in (tray menu Add account →
//! Claude, until the Settings window exists) and the one read path for every signed-in Account
//! (lifecycle, single-flight token refresh, usage read). Detected Accounts never come here.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use headroom_core::refresh::{LoginFingerprint, SignedInRead};
use headroom_core::token_refresh::{self, Refresher, SignedInAccount};
use headroom_core::{
    AccountId, AccountKey, AccountRecord, AccountSource, ApiKeyProvider, DetectedAccount, HttpRequest, HttpResponse,
    HttpTransport, Provider, ProviderError, ProviderId, SecretStore, TokenRecord, TransportError, UnixTime,
    UsageReport,
};
use headroom_providers::oauth::{self, PendingSignIn};
use headroom_providers::{
    AmpProvider, ClaudeProvider, CodexProvider, CursorProvider, OllamaProvider, OpenRouterProvider, ZaiProvider,
};
use headroom_providers::{codex_sign_in, copilot, grok};

use crate::keychain::BUNDLE_ID;

const RELOGIN: &str = "sign in again with Add account → Claude";

/// Runs one browser sign-in: `open` gets the authorize URL; waits up to 5 minutes for the
/// redirect and stores the token record in `secrets`. The caller saves the returned Account in
/// the state store (not held locked during the wait).
pub fn sign_in_claude(
    provider: &ClaudeProvider,
    http: &dyn HttpTransport,
    secrets: &dyn SecretStore,
    now: UnixTime,
    open: impl FnOnce(String),
) -> Result<AccountRecord, String> {
    let pending = PendingSignIn::start(oauth::claude_client())?;
    open(pending.authorize_url());
    let code = pending.wait_for_code(Duration::from_secs(300))?;
    let mut record = pending.exchange(&code, http, now)?;
    let (label, uuid) = provider
        .read_identity(&record.access_token, http)
        .map_err(|e| e.to_string())?;
    let key = uuid
        .clone()
        .or(record.provider_account_id.clone())
        .unwrap_or(label.clone());
    record.provider_account_id = record.provider_account_id.or(uuid);
    let account = AccountRecord {
        id: AccountId::new(format!("{}:{key}", ProviderId::Claude.key())),
        provider: ProviderId::Claude,
        source: AccountSource::SignedIn,
        label,
        hidden: false,
    };
    let entry = AccountKey::for_account(&account.id).map_err(|e| e.to_string())?;
    secrets.write(&entry, &record.encode()).map_err(|e| e.to_string())?;
    Ok(account)
}

/// What reads the Accounts signed in inside Headroom, one reader per Provider that has one.
pub struct Readers<'a> {
    pub claude: &'a ClaudeProvider,
    pub cursor: &'a CursorProvider,
    pub openrouter: &'a OpenRouterProvider,
    pub codex: &'a CodexProvider,
    pub amp: &'a AmpProvider,
    pub grok: &'a dyn Provider,
    pub devin: &'a dyn Provider,
    pub muse: &'a dyn Provider,
    pub opencode: &'a dyn Provider,
}

/// The single-flight token refresh shared by every round (one gate per Account).
pub fn refresher() -> &'static Refresher {
    static R: OnceLock<Refresher> = OnceLock::new();
    R.get_or_init(Refresher::new)
}

/// The Accounts signed in inside Headroom as a refresh round's second Account Source
/// (`refresh::round`): the round's lifecycle decides whether each is read; a read loads the token
/// record, refreshes it when it expires (single flight, stored before use) and reads usage.
pub fn reads<'a>(
    accounts: &[AccountRecord],
    readers: &'a Readers<'a>,
    http: &'a dyn HttpTransport,
    secrets: &'a dyn SecretStore,
    refresher: &'a Refresher,
    now: &'a dyn Fn() -> UnixTime,
) -> Vec<SignedInRead<'a>> {
    accounts
        .iter()
        .filter_map(|record| SignedInAccount::new(record).map(|account| (account, record)))
        .map(|(account, record)| {
            let provider = account.provider();
            let login = token_refresh::load(&account, secrets)
                .map(|stored| LoginFingerprint::of(&login(record, stored)))
                .map_err(|reason| ProviderError::LoginBroken {
                    provider,
                    reason: format!("{reason}; {}", relogin(provider)),
                });
            let record = record.clone();
            SignedInRead {
                id: record.id.to_string(),
                provider,
                label: record.label.clone(),
                login,
                read: Box::new(move || read_one(&account, &record, readers, http, secrets, refresher, now)),
            }
        })
        .collect()
}

fn relogin(provider: ProviderId) -> String {
    format!("sign in again with Add account → {}", provider.name())
}

/// The stored record as the login the Provider modules read.
fn login(record: &AccountRecord, token: TokenRecord) -> DetectedAccount {
    DetectedAccount {
        provider: record.provider,
        label: record.label.clone(),
        provider_account_id: token.provider_account_id,
        source: format!("keychain:{BUNDLE_ID}/{}", record.id).into(),
        access_token: token.access_token,
        expires_at: token.expires_at,
    }
}

/// A transport that remembers how the last request it sent ended: the token refresh's answer
/// decides between a refused login and a failure worth retrying.
struct Watch<'a> {
    inner: &'a dyn HttpTransport,
    last: Mutex<Option<Result<HttpResponse, TransportError>>>,
}

impl HttpTransport for Watch<'_> {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let result = self.inner.send(request);
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(result.clone());
        result
    }
}

/// Why a token refresh failed, as a read outcome: no answer or a 5xx is a network failure (read
/// again on the next round), 429 backs off, a 2xx that is not a refusal is an unexpected response
/// (the answer could not be parsed), anything else (400 invalid_grant, 401, 403, a 2xx the
/// Provider refuses, no request at all) is a broken login.
pub fn refresh_failure(
    provider: ProviderId,
    answer: Option<&Result<HttpResponse, TransportError>>,
    reason: String,
) -> ProviderError {
    match answer {
        Some(Err(e)) => ProviderError::Network {
            provider,
            url: e.url.clone(),
            reason: format!("token refresh: {}", e.reason),
        },
        Some(Ok(r)) if r.status == 429 => ProviderError::BackingOff {
            provider,
            retry_after_secs: r.header("retry-after").and_then(|v| v.trim().parse().ok()),
        },
        Some(Ok(r)) if r.status >= 500 => ProviderError::Network {
            provider,
            url: String::new(),
            reason: format!("token refresh: {reason}"),
        },
        Some(Ok(r)) if (200..=299).contains(&r.status) && !refused(&r.body) => ProviderError::UnexpectedResponse {
            provider,
            url: String::new(),
            reason: format!("token refresh: {reason}"),
        },
        _ => ProviderError::LoginBroken {
            provider,
            reason: format!("{reason}; {}", relogin(provider)),
        },
    }
}

/// Whether a 2xx token answer refuses the refresh: Cursor's `shouldLogout: true` or an OAuth
/// `error` field. Any other 2xx that failed is an answer Headroom could not parse.
fn refused(body: &[u8]) -> bool {
    let Ok(doc) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    doc.get("shouldLogout").and_then(serde_json::Value::as_bool) == Some(true)
        || doc.get("error").is_some_and(|e| !e.is_null())
}

/// One read: the current token record (refreshed first when it expires), then the usage read.
fn read_one(
    account: &SignedInAccount,
    record: &AccountRecord,
    readers: &Readers<'_>,
    http: &dyn HttpTransport,
    secrets: &dyn SecretStore,
    refresher: &Refresher,
    now: &dyn Fn() -> UnixTime,
) -> Result<UsageReport, ProviderError> {
    let provider = account.provider();
    let watch = Watch {
        inner: http,
        last: Mutex::new(None),
    };
    let refresh = |r: &TokenRecord| match provider {
        ProviderId::Claude => oauth::refresh(&oauth::claude_client(), r, &watch, now()),
        ProviderId::Cursor => readers.cursor.refresh(r, &watch),
        ProviderId::Codex => codex_sign_in::refresh(&codex_sign_in::codex_client(), r, &watch, now()),
        ProviderId::Grok => grok::refresh(r, &watch, now()),
        ProviderId::Amp => readers.amp.refresh(r, &watch, now()),
        other => Err(format!("{}: no token refresh", other.name())),
    };
    let token = refresher.current(account, secrets, now(), &refresh).map_err(|reason| {
        let last = watch.last.lock().unwrap_or_else(|e| e.into_inner());
        refresh_failure(provider, last.as_ref(), reason)
    })?;
    let login = login(record, token);
    match provider {
        ProviderId::Claude => readers
            .claude
            .read_with_token(&login.access_token, http, now(), RELOGIN),
        ProviderId::Cursor => readers.cursor.read_usage(&login, http, now()),
        ProviderId::Copilot => copilot::read_usage(&login, http, now()),
        ProviderId::Ollama => OllamaProvider::new()
            .read_with_key(&login.access_token, http, now())
            .map(|r| r.report),
        ProviderId::OpenRouter => readers
            .openrouter
            .read_with_key(&login.access_token, http, now())
            .map(|r| r.report),
        ProviderId::Zai => ZaiProvider::new()
            .read_with_key(&login.access_token, http, now())
            .map(|r| r.report),
        ProviderId::Codex => readers
            .codex
            .read_with(&login, http, now(), crate::codex_signed_in::RELOGIN),
        ProviderId::Amp => readers.amp.read_usage(&login, http, now()),
        ProviderId::Grok => readers.grok.read_usage(&login, http, now()),
        ProviderId::Devin => readers.devin.read_usage(&login, http, now()),
        ProviderId::Muse => readers.muse.read_usage(&login, http, now()),
        ProviderId::OpenCode => readers.opencode.read_usage(&login, http, now()),
    }
}

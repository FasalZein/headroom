//! Accounts signed in inside Headroom: the Claude browser OAuth sign-in (tray menu Add account →
//! Claude, until the Settings window exists) and the one read path for every signed-in Account
//! (lifecycle, single-flight token refresh, usage read). Detected Accounts never come here.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use headroom_core::refresh::{Engine, Event, LoginFingerprint, Outcome, Trigger};
use headroom_core::token_refresh::{self, Refresher, SignedInAccount};
use headroom_core::{
    AccountId, AccountKey, AccountRecord, AccountSnapshot, AccountSource, AccountStatus, ApiKeyProvider,
    DetectedAccount, HttpTransport, Provider, ProviderError, ProviderId, SecretStore, TokenRecord, UnixTime,
    UsageReport,
};
use headroom_providers::oauth::{self, PendingSignIn};
use headroom_providers::{
    ClaudeProvider, CodexProvider, CursorProvider, OllamaProvider, OpenRouterProvider, ZaiProvider,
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
    pub grok: &'a dyn Provider,
    pub devin: &'a dyn Provider,
}

/// The single-flight token refresh shared by every round (one gate per Account).
pub fn refresher() -> &'static Refresher {
    static R: OnceLock<Refresher> = OnceLock::new();
    R.get_or_init(Refresher::new)
}

/// Reads each Account signed in inside Headroom through the refresh lifecycle in `engine`, the
/// same one Detected Accounts go through (one read in flight, backoff, login broken, popup-open
/// skip): only a read the lifecycle allows loads the token record, refreshes it when it expires
/// (single flight, stored before use) and reads usage. A skipped Account keeps its latest reading.
#[allow(clippy::too_many_arguments)]
pub fn read_signed_in(
    engine: &Mutex<Engine>,
    accounts: &[AccountRecord],
    readers: &Readers<'_>,
    http: &dyn HttpTransport,
    secrets: &dyn SecretStore,
    refresher: &Refresher,
    trigger: Trigger,
    now: &dyn Fn() -> UnixTime,
) -> Vec<AccountSnapshot> {
    let lock = || engine.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for record in accounts {
        let Some(account) = SignedInAccount::new(record) else {
            continue;
        };
        let provider = account.provider();
        if matches!(provider, ProviderId::Amp | ProviderId::Muse | ProviderId::OpenCode) {
            eprintln!(
                "headroom: {}: no in-app sign-in reader yet; {} skipped",
                provider.name(),
                record.id
            );
            continue;
        }
        let id = record.id.as_str();
        let status = match token_refresh::load(&account, secrets) {
            Err(reason) => AccountStatus::Failed(ProviderError::LoginBroken {
                provider,
                reason: format!("{reason}; {}", relogin(provider)),
            }),
            Ok(stored) => {
                let due = Event::Due {
                    trigger,
                    now: now(),
                    login: LoginFingerprint::of(&login(record, stored)),
                };
                if !lock().apply(id, due) {
                    match lock().latest(id) {
                        Some(a) => a.status.clone(),
                        None => continue,
                    }
                } else {
                    let result = read_one(&account, record, readers, http, secrets, refresher, now);
                    let outcome = Outcome::of(&result);
                    lock().apply(id, Event::Finished { outcome, now: now() });
                    match result {
                        Ok(report) => AccountStatus::Ok(report),
                        Err(e) => AccountStatus::Failed(e),
                    }
                }
            }
        };
        let a = AccountSnapshot {
            id: id.to_owned(),
            provider,
            source: AccountSource::SignedIn,
            label: record.label.clone(),
            status,
        };
        lock().record(a.clone());
        out.push(a);
    }
    out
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
    let refresh = |r: &TokenRecord| match provider {
        ProviderId::Claude => oauth::refresh(&oauth::claude_client(), r, http, now()),
        ProviderId::Cursor => readers.cursor.refresh(r, http),
        ProviderId::Codex => codex_sign_in::refresh(&codex_sign_in::codex_client(), r, http, now()),
        ProviderId::Grok => grok::refresh(r, http, now()),
        other => Err(format!("{}: no token refresh", other.name())),
    };
    let token = refresher
        .current(account, secrets, now(), &refresh)
        .map_err(|reason| ProviderError::LoginBroken {
            provider,
            reason: format!("{reason}; {}", relogin(provider)),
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
        ProviderId::Grok => readers.grok.read_usage(&login, http, now()),
        ProviderId::Devin => readers.devin.read_usage(&login, http, now()),
        ProviderId::Amp | ProviderId::Muse | ProviderId::OpenCode => {
            unreachable!("{} signed-in Accounts are skipped before the read", provider.name())
        }
    }
}

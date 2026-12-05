//! Claude Accounts signed in inside Headroom: browser OAuth sign-in (tray menu Add account →
//! Claude, until the Settings window exists), the token record in the OS keychain, refresh when
//! the access token expires, and usage reads. Detected Accounts never come here.

use std::time::Duration;

use headroom_core::{
    AccountId, AccountKey, AccountRecord, AccountSnapshot, AccountSource, AccountStatus, HttpTransport, ProviderError,
    ProviderId, SecretStore, TokenRecord, UnixTime,
};
use headroom_providers::ClaudeProvider;
use headroom_providers::oauth::{self, PendingSignIn};

const RELOGIN: &str = "sign in again with Add account → Claude";
/// Refresh this long before the recorded expiry, so a read never races it.
const REFRESH_MARGIN_SECS: i64 = 60;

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

/// The token record of a signed-in Account, refreshed (and stored again) when it expires.
pub fn current_record(
    id: &AccountId,
    http: &dyn HttpTransport,
    secrets: &dyn SecretStore,
    now: UnixTime,
) -> Result<TokenRecord, String> {
    let entry = AccountKey::for_account(id).map_err(|e| e.to_string())?;
    let stored = secrets
        .read(&entry)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no keychain entry for {id}"))?;
    let record = TokenRecord::decode(&stored).map_err(|e| e.to_string())?;
    match record.expires_at {
        Some(exp) if exp.0 <= now.0 + REFRESH_MARGIN_SECS => {
            let fresh = oauth::refresh(&oauth::claude_client(), &record, http, now)?;
            secrets.write(&entry, &fresh.encode()).map_err(|e| e.to_string())?;
            Ok(fresh)
        }
        _ => Ok(record),
    }
}

/// Reads every signed-in Claude Account in `accounts`.
pub fn read_claude_accounts(
    accounts: &[AccountRecord],
    provider: &ClaudeProvider,
    http: &dyn HttpTransport,
    secrets: &dyn SecretStore,
    now: UnixTime,
) -> Vec<AccountSnapshot> {
    accounts
        .iter()
        .filter(|a| a.provider == ProviderId::Claude && a.source == AccountSource::SignedIn)
        .map(|a| {
            let status = match current_record(&a.id, http, secrets, now) {
                Err(reason) => AccountStatus::Failed(ProviderError::LoginBroken {
                    provider: ProviderId::Claude,
                    reason: format!("{reason}; {RELOGIN}"),
                }),
                Ok(record) => match provider.read_with_token(&record.access_token, http, now, RELOGIN) {
                    Ok(report) => AccountStatus::Ok(report),
                    Err(e) => AccountStatus::Failed(e),
                },
            };
            AccountSnapshot {
                id: a.id.to_string(),
                provider: ProviderId::Claude,
                source: AccountSource::SignedIn,
                label: a.label.clone(),
                status,
            }
        })
        .collect()
}

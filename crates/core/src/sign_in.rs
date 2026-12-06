//! The shared API-key sign-in (spec, "Account Sources"): validate the key with one usage read,
//! then store it in the keychain and add the Account.

use std::fmt;

use crate::account::{AccountId, AccountRecord, AccountSource};
use crate::http::HttpTransport;
use crate::provider::{ApiKeyProvider, ProviderError, ProviderId};
use crate::secret::Secret;
use crate::secret_store::{AccountKey, AccountKeyError, SecretStore, SecretStoreError};
use crate::store::{Store, StoreError};
use crate::token_record::TokenRecord;
use crate::usage::{UnixTime, UsageReport};

/// Why an API-key sign-in added no Account. Nothing is stored in any of these cases.
#[derive(Debug)]
pub enum SignInError {
    /// The key field was empty (or only white space).
    EmptyKey {
        provider: ProviderId,
    },
    /// The Provider refused the key (HTTP 401/403).
    KeyRefused {
        provider: ProviderId,
        reason: String,
    },
    /// The validating read failed for another reason (network, rate limit, changed response).
    ReadFailed(ProviderError),
    /// The Account id cannot be a keychain entry name.
    AccountKey(AccountKeyError),
    Keychain(SecretStoreError),
    State(StoreError),
    /// A replacement key read as a different Account than the one it was meant for; nothing was
    /// written.
    OtherAccount {
        provider: ProviderId,
    },
}

impl fmt::Display for SignInError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignInError::EmptyKey { provider } => write!(f, "{}: enter an API key", provider.name()),
            SignInError::KeyRefused { provider, reason } => {
                write!(f, "{}: the API key was refused: {reason}", provider.name())
            }
            SignInError::ReadFailed(e) => write!(f, "API key not checked: {e}"),
            SignInError::AccountKey(e) => write!(f, "API key not stored: {e}"),
            SignInError::Keychain(e) => write!(f, "API key not stored in the keychain: {e}"),
            SignInError::State(e) => write!(f, "Account not added: {e}"),
            SignInError::OtherAccount { provider } => write!(
                f,
                "{}: that key belongs to another account; nothing was changed",
                provider.name()
            ),
        }
    }
}

impl std::error::Error for SignInError {}

/// An Account added by an API-key sign-in, with the reading that validated its key.
#[derive(Clone, Debug, PartialEq)]
pub struct SignedIn {
    pub account: AccountRecord,
    pub report: UsageReport,
}

/// Signs in to `provider` with `key`: reads usage once to validate it, then stores the key in
/// `secrets` under the Account's key and adds the Account to `store`. A refused key or a failed
/// read stores nothing.
pub fn sign_in_with_api_key(
    provider: &dyn ApiKeyProvider,
    key: Secret,
    http: &dyn HttpTransport,
    secrets: &dyn SecretStore,
    store: &Store,
    now: UnixTime,
) -> Result<SignedIn, SignInError> {
    sign_in_with_api_key_then(provider, key, http, secrets, now, |a| store.add_account_if_new(a))
}

/// `sign_in_with_api_key` with the state store reached only through `add`, after the read and
/// the keychain write: the app holds its store lock for that step alone.
pub fn sign_in_with_api_key_then(
    provider: &dyn ApiKeyProvider,
    key: Secret,
    http: &dyn HttpTransport,
    secrets: &dyn SecretStore,
    now: UnixTime,
    add: impl FnOnce(&AccountRecord) -> Result<(), crate::StoreError>,
) -> Result<SignedIn, SignInError> {
    sign_in_with_api_key_for(provider, key, http, secrets, now, None, add)
}

/// `sign_in_with_api_key_then` for a key replacing Account `expected`'s (Replace key…): a key
/// that reads as another Account is refused before the keychain or the store is touched.
pub fn sign_in_with_api_key_for(
    provider: &dyn ApiKeyProvider,
    key: Secret,
    http: &dyn HttpTransport,
    secrets: &dyn SecretStore,
    now: UnixTime,
    expected: Option<&AccountId>,
    add: impl FnOnce(&AccountRecord) -> Result<(), crate::StoreError>,
) -> Result<SignedIn, SignInError> {
    let id = provider.id();
    let key = Secret::new(key.expose().trim());
    if key.expose().is_empty() {
        return Err(SignInError::EmptyKey { provider: id });
    }
    let read = provider.read_with_key(&key, http, now).map_err(|e| match e {
        ProviderError::LoginBroken { provider, reason } => SignInError::KeyRefused { provider, reason },
        other => SignInError::ReadFailed(other),
    })?;
    let ident = read
        .identity
        .provider_account_id
        .as_deref()
        .unwrap_or(&read.identity.label);
    let account_id = AccountId::new(format!("{}:{ident}", id.key()));
    if expected.is_some_and(|e| *e != account_id) {
        return Err(SignInError::OtherAccount { provider: id });
    }
    let entry = AccountKey::for_account(&account_id).map_err(SignInError::AccountKey)?;
    let record = TokenRecord {
        access_token: key,
        refresh_token: None,
        expires_at: None,
        provider_account_id: read.identity.provider_account_id.clone(),
    };
    secrets.write(&entry, &record.encode()).map_err(SignInError::Keychain)?;
    let account = AccountRecord {
        id: account_id,
        provider: id,
        source: AccountSource::SignedIn,
        label: read.identity.label,
        hidden: false,
    };
    // A second sign-in to the same Account replaces its key and keeps its label and hidden flag.
    if let Err(e) = add(&account) {
        // The Account was not added: leave no key behind for it.
        let _ = secrets.delete(&entry);
        return Err(SignInError::State(e));
    }
    Ok(SignedIn {
        account,
        report: read.report,
    })
}

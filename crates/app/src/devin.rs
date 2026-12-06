//! Devin Accounts signed in inside Headroom (tray menu Add account → Devin, until the Settings
//! window exists): the browser sign-in, then the session token in the OS keychain under
//! `AccountKey::for_account("devin:<email>[/<team id>]")`. The app reads them like the other
//! signed-in Accounts (main.rs `read_signed_in`); Devin session tokens are never refreshed.

use std::time::Duration;

use headroom_core::{AccountId, AccountKey, AccountRecord, AccountSource, HttpTransport, ProviderId, SecretStore};
use headroom_providers::DevinProvider;
use headroom_providers::devin::{BrowserSignIn, identity};

/// Runs one Devin browser sign-in: `open` gets the authorize URL; waits up to `timeout` for the
/// redirect, exchanges the code, reads the Account's e-mail with the new token and stores the token
/// record in `secrets`. The caller saves the returned Account in the state store.
pub fn sign_in_devin(
    sign_in: BrowserSignIn,
    provider: &DevinProvider,
    http: &dyn HttpTransport,
    secrets: &dyn SecretStore,
    timeout: Duration,
    open: impl FnOnce(String),
) -> Result<AccountRecord, String> {
    open(sign_in.authorize_url());
    let code = sign_in.wait_for_code(timeout)?;
    let mut record = sign_in.exchange(&code, http)?;
    let body = provider
        .read_status(&record.access_token, http)
        .map_err(|e| format!("Devin signed in but the account read failed: {e}"))?;
    let (label, account_id) = identity(&body).map_err(|e| format!("Devin GetUserStatus after sign-in: {e}"))?;
    record.provider_account_id = Some(account_id.clone());
    let account = AccountRecord {
        id: AccountId::new(format!("{}:{account_id}", ProviderId::Devin.key())),
        provider: ProviderId::Devin,
        source: AccountSource::SignedIn,
        label,
        hidden: false,
    };
    let entry = AccountKey::for_account(&account.id).map_err(|e| e.to_string())?;
    secrets.write(&entry, &record.encode()).map_err(|e| e.to_string())?;
    Ok(account)
}

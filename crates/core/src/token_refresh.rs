//! Token refresh for Accounts signed in inside Headroom (spec, "Secrets"): at most one refresh in
//! flight per Account (a second caller waits and uses the record the first one stored), and the
//! new record is written to the secret store before anyone uses it, so a rotated refresh token is
//! never sent twice. Only a [`SignedInAccount`] reaches a token endpoint; a Detected Account has no
//! way in (ADR 0003).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::account::{AccountId, AccountRecord, AccountSource};
use crate::provider::ProviderId;
use crate::secret_store::{AccountKey, SecretStore};
use crate::token_record::TokenRecord;
use crate::usage::UnixTime;

/// Refresh this long before the recorded expiry, so a read never races it.
pub const REFRESH_MARGIN_SECS: i64 = 60;

/// An Account whose Account Source is `SignedIn`: the only kind whose token Headroom refreshes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedInAccount {
    id: AccountId,
    provider: ProviderId,
}

impl SignedInAccount {
    /// The signed-in Account of `record`; None for any other Account Source.
    pub fn new(record: &AccountRecord) -> Option<Self> {
        (record.source == AccountSource::SignedIn).then(|| Self {
            id: record.id.clone(),
            provider: record.provider,
        })
    }

    pub fn id(&self) -> &AccountId {
        &self.id
    }

    pub fn provider(&self) -> ProviderId {
        self.provider
    }
}

/// Whether `record` must be refreshed before a read at `now`.
pub fn needs_refresh(record: &TokenRecord, now: UnixTime) -> bool {
    record.refresh_token.is_some()
        && record
            .expires_at
            .is_some_and(|exp| exp.0 <= now.0.saturating_add(REFRESH_MARGIN_SECS))
}

/// The stored token record of a signed-in Account.
pub fn load(account: &SignedInAccount, secrets: &dyn SecretStore) -> Result<TokenRecord, String> {
    let entry = AccountKey::for_account(&account.id).map_err(|e| e.to_string())?;
    let stored = secrets
        .read(&entry)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no keychain entry for {}", account.id))?;
    TokenRecord::decode(&stored).map_err(|e| e.to_string())
}

/// Single-flight token refresh, one gate per Account.
#[derive(Debug, Default)]
pub struct Refresher {
    gates: Mutex<BTreeMap<AccountId, Arc<Mutex<()>>>>,
}

impl Refresher {
    pub fn new() -> Self {
        Self::default()
    }

    /// The Account's current token record: the stored one, or, when it expires within
    /// [`REFRESH_MARGIN_SECS`] of `now`, the one `refresh` returns, written to `secrets` first.
    /// Callers for the same Account wait for a refresh in flight and then read what it stored.
    /// Deletes the Account's stored token record (Remove). Holds the Account's gate, so a refresh
    /// in flight stores its record first and the delete comes after: a removed Account's entry is
    /// never written back.
    pub fn forget(&self, account: &SignedInAccount, secrets: &dyn SecretStore) -> Result<(), String> {
        let gate = self.gate(account);
        let _held = gate.lock().unwrap_or_else(|e| e.into_inner());
        let entry = AccountKey::for_account(&account.id).map_err(|e| e.to_string())?;
        secrets
            .delete(&entry)
            .map_err(|e| format!("keychain entry of {} not deleted: {e}", account.id))
    }

    fn gate(&self, account: &SignedInAccount) -> Arc<Mutex<()>> {
        self.gates
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(account.id.clone())
            .or_default()
            .clone()
    }

    pub fn current(
        &self,
        account: &SignedInAccount,
        secrets: &dyn SecretStore,
        now: UnixTime,
        refresh: &dyn Fn(&TokenRecord) -> Result<TokenRecord, String>,
    ) -> Result<TokenRecord, String> {
        let gate = self.gate(account);
        let _held = gate.lock().unwrap_or_else(|e| e.into_inner());
        // Read under the gate: a refresh that finished while we waited has stored its record.
        let record = load(account, secrets)?;
        if !needs_refresh(&record, now) {
            return Ok(record);
        }
        let fresh = refresh(&record)?;
        let entry = AccountKey::for_account(&account.id).map_err(|e| e.to_string())?;
        secrets
            .write(&entry, &fresh.encode())
            .map_err(|e| format!("refreshed token for {} not stored: {e}", account.id))?;
        Ok(fresh)
    }
}

//! The Snapshot: the current usage of every Account.

use serde::{Deserialize, Serialize};

pub use crate::account::AccountSource;
use crate::http::HttpTransport;
use crate::provider::{DetectionError, Provider, ProviderError, ProviderId};
use crate::usage::{UnixTime, UsageReport};

/// What Headroom knows about one Account after a read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum AccountStatus {
    Ok(UsageReport),
    /// The read failed; the error says why.
    Failed(ProviderError),
    /// A local login exists but could not be read.
    Unreadable(DetectionError),
    /// The login is switched off where it is kept (a disabled Proxy Hub auth file); not read.
    Disabled {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountSnapshot {
    /// Stable Account id: `<provider key>:<Provider account id>`, or the login label when the
    /// login carries no account id, or the login file for a login that cannot be read.
    pub id: String,
    pub provider: ProviderId,
    pub source: AccountSource,
    pub label: String,
    pub status: AccountStatus,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub taken_at: UnixTime,
    pub accounts: Vec<AccountSnapshot>,
}

impl Snapshot {
    /// Detects every Provider's local logins and reads each Account's usage once.
    pub fn read_all(providers: &[&dyn Provider], http: &dyn HttpTransport, now: UnixTime) -> Self {
        let mut accounts = Vec::new();
        for provider in providers {
            match provider.detect() {
                Err(e) => accounts.push(AccountSnapshot {
                    id: format!("{}:{}", provider.id().key(), e.source.display()),
                    provider: provider.id(),
                    source: AccountSource::Detected,
                    label: e.source.display().to_string(),
                    status: AccountStatus::Unreadable(e),
                }),
                Ok(found) => {
                    for account in found {
                        let status = match provider.read_usage(&account, http, now) {
                            Ok(report) => AccountStatus::Ok(report),
                            Err(e) => AccountStatus::Failed(e),
                        };
                        let key = account.provider_account_id.as_deref().unwrap_or(&account.label);
                        accounts.push(AccountSnapshot {
                            id: format!("{}:{key}", provider.id().key()),
                            provider: provider.id(),
                            source: AccountSource::Detected,
                            label: account.label,
                            status,
                        });
                    }
                }
            }
        }
        Self {
            taken_at: now,
            accounts,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty()
    }

    /// Puts an Account signed in inside Headroom into the Snapshot. Every Account with the same
    /// id (the same Provider account id reached through another Account Source, such as the
    /// Detected Account of the same login) is dropped, so it shows once, as the in-app one (spec:
    /// Account identity). Accounts with other ids stay as they are.
    pub fn put_signed_in(&mut self, account: AccountSnapshot) {
        self.accounts.retain(|a| a.id != account.id);
        self.accounts.push(account);
    }
}

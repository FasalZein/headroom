//! The Snapshot: the current usage of every Account.

use crate::http::HttpTransport;
use crate::provider::{DetectionError, Provider, ProviderError, ProviderId};
use crate::usage::{UnixTime, UsageReport};

/// What Headroom knows about one Account after a read.
#[derive(Clone, Debug, PartialEq)]
pub enum AccountStatus {
    Ok(UsageReport),
    /// The read failed; the error says why.
    Failed(ProviderError),
    /// A local login exists but could not be read.
    Unreadable(DetectionError),
}

/// Where an Account's login comes from (GLOSSARY: Account Source).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccountSource {
    /// Signed in inside Headroom; its token lives in the OS keychain.
    SignedIn,
    /// A Detected Account: a login another tool keeps on this machine.
    Detected,
    /// Read through a Proxy Hub.
    ProxyHub,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountSnapshot {
    /// Stable Account id: `<provider key>:<Provider account id>`, or the login label when the
    /// login carries no account id, or the login file for a login that cannot be read.
    pub id: String,
    pub provider: ProviderId,
    pub source: AccountSource,
    pub label: String,
    pub status: AccountStatus,
}

#[derive(Clone, Debug, PartialEq)]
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
}

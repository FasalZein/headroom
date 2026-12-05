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

#[derive(Clone, Debug, PartialEq)]
pub struct AccountSnapshot {
    pub provider: ProviderId,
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
                    provider: provider.id(),
                    label: e.source.display().to_string(),
                    status: AccountStatus::Unreadable(e),
                }),
                Ok(found) => {
                    for account in found {
                        let status = match provider.read_usage(&account, http, now) {
                            Ok(report) => AccountStatus::Ok(report),
                            Err(e) => AccountStatus::Failed(e),
                        };
                        accounts.push(AccountSnapshot {
                            provider: provider.id(),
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

//! Accounts as Headroom keeps them across restarts: id, Provider, Account Source, label and
//! hidden flag. No secrets: tokens live in the OS keychain or in the tool that owns them.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::provider::ProviderId;

/// A stable Account id, such as `codex:acct-123`: the same string as `AccountSnapshot::id`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AccountId(String);

impl AccountId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where an Account's login comes from (GLOSSARY.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountSource {
    SignedIn,
    Detected,
    ProxyHub,
}

impl AccountSource {
    pub fn key(self) -> &'static str {
        match self {
            AccountSource::SignedIn => "signed_in",
            AccountSource::Detected => "detected",
            AccountSource::ProxyHub => "proxy_hub",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "signed_in" => Some(AccountSource::SignedIn),
            "detected" => Some(AccountSource::Detected),
            "proxy_hub" => Some(AccountSource::ProxyHub),
            _ => None,
        }
    }
}

/// One Account in the local state store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRecord {
    pub id: AccountId,
    pub provider: ProviderId,
    pub source: AccountSource,
    /// The label shown to the user; starts as the login label, the user may rename it.
    pub label: String,
    /// Hidden Accounts stay out of the popup and the tray text.
    pub hidden: bool,
}

//! What the device-code Providers (Amp, Muse Code, OpenCode) share after the device-code flow:
//! the signed-in Account to store and the sign-in error.

use std::fmt;

use headroom_core::{ProviderError, ProviderId, TokenRecord, UnixTime};

use crate::device_code::{DeviceFlowError, DeviceToken};

/// An Account signed in inside Headroom: its label and the token record for the keychain.
#[derive(Clone, Debug)]
pub struct SignedIn {
    pub provider: ProviderId,
    pub label: String,
    /// `provider_account_id` is always set.
    pub record: TokenRecord,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInError {
    Device {
        provider: ProviderId,
        error: DeviceFlowError,
    },
    /// The first read with the new token failed, so the Account was not added.
    Identity(ProviderError),
}

impl fmt::Display for SignInError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignInError::Device { provider, error } => write!(f, "{}: device sign-in: {error}", provider.name()),
            SignInError::Identity(e) => write!(f, "sign-in finished but the first read failed: {e}"),
        }
    }
}

impl std::error::Error for SignInError {}

/// The token record for a device token issued at `now`; `expires_at` overrides `expires_in`
/// where the token itself says when it lapses (a JWT `exp`).
pub fn record(token: DeviceToken, now: UnixTime, expires_at: Option<UnixTime>, account_id: String) -> TokenRecord {
    TokenRecord {
        expires_at: expires_at.or(token
            .expires_in
            .map(|s| UnixTime(now.0.saturating_add(i64::try_from(s).unwrap_or(i64::MAX))))),
        access_token: token.access_token,
        refresh_token: token.refresh_token,
        provider_account_id: Some(account_id),
    }
}

//! Headroom core: the domain model shared by every Provider module and the app.
//!
//! Terms follow GLOSSARY.md. Core depends on no UI, no Provider module internals and no
//! Usage Feed (spec, "Workspace and crates").

pub mod account;
pub mod alerts;
pub mod display;
pub mod http;
pub mod notify;
pub mod provider;
pub mod proxy_hub;
pub mod refresh;
pub mod renewal;
pub mod secret;
pub mod secret_store;
pub mod sign_in;
pub mod snapshot;
pub mod spend;
pub mod store;
pub mod token_record;
pub mod token_refresh;
pub mod update;
pub mod usage;

pub use account::{AccountId, AccountRecord};
pub use alerts::{AlertThresholds, lead_days};
pub use http::{HttpRequest, HttpResponse, HttpTransport, RecordedTransport, TransportError};
pub use provider::{
    ApiKeyProvider, DetectedAccount, DetectionError, KeyIdentity, KeyRead, Provider, ProviderError, ProviderId,
    SignInMethod,
};
pub use renewal::{CivilDate, InvalidDate, Recurrence, RenewalSchedule};
pub use secret::Secret;
pub use secret_store::{
    AccountKey, AccountKeyError, ChunkedStore, ChunkedStoreError, EntryStore, MAX_ENTRY_BYTES, MemoryEntries,
    SecretStore, SecretStoreError,
};
pub use sign_in::{SignInError, SignedIn, sign_in_with_api_key, sign_in_with_api_key_then};
pub use snapshot::{AccountSnapshot, AccountSource, AccountStatus, Snapshot};
pub use store::{
    Appearance, HistorySample, MAX_PINNED, PinRefused, PopupCorner, PopupShortcut, RefreshInterval, RenewalDate,
    Settings, Store, StoreError, TimeFormat,
};
pub use token_record::{RecordError, TokenRecord};
pub use usage::{Allowance, Balance, Percent, PercentError, Reading, Span, UnixTime, UsageReport, UsageWindow};

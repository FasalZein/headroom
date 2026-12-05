//! Headroom core: the domain model shared by every Provider module and the app.
//!
//! Terms follow GLOSSARY.md. Core depends on no UI, no Provider module internals and no
//! Usage Feed (spec, "Workspace and crates").

pub mod http;
pub mod provider;
pub mod secret;
pub mod snapshot;
pub mod usage;

pub use http::{HttpRequest, HttpResponse, HttpTransport, RecordedTransport, TransportError};
pub use provider::{DetectedAccount, DetectionError, Provider, ProviderError, ProviderId, SignInMethod};
pub use secret::Secret;
pub use snapshot::{AccountSnapshot, AccountSource, AccountStatus, Snapshot};
pub use usage::{Percent, PercentError, UnixTime, UsageReport, UsageWindow};

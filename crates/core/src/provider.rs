//! The Provider trait, first version: identify, detect local logins, read usage.
//! In-app sign-in, token refresh and Reset Credits join the trait with their tickets.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::http::HttpTransport;
use crate::secret::Secret;
use crate::usage::{UnixTime, UsageReport};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Codex,
    /// Cursor, renamed Grok Build in November 2026 (cursor.com: "Cursor is now Grok Build").
    Cursor,
    Copilot,
    Ollama,
    OpenRouter,
    Zai,
    Claude,
    /// Grok (xAI), the Grok CLI's credits; not Grok Build (that is `Cursor`).
    Grok,
    Amp,
    /// Muse Code, Meta's coding agent.
    Muse,
    /// OpenCode Go, the OpenCode Console subscription.
    OpenCode,
    Devin,
}

impl ProviderId {
    pub fn name(self) -> &'static str {
        match self {
            ProviderId::Codex => "Codex",
            ProviderId::Cursor => "Grok Build (Cursor)",
            ProviderId::Copilot => "GitHub Copilot",
            ProviderId::Ollama => "Ollama",
            ProviderId::OpenRouter => "OpenRouter",
            ProviderId::Zai => "Z.ai",
            ProviderId::Claude => "Claude",
            ProviderId::Grok => "Grok",
            ProviderId::Amp => "Amp",
            ProviderId::Muse => "Muse Code",
            ProviderId::OpenCode => "OpenCode",
            ProviderId::Devin => "Devin",
        }
    }

    /// The name where space is tight (Add account tiles, Dashboard refill lanes): Cursor is
    /// "Grok Build", and "Grok Build (formerly Cursor)" goes in the tooltip (docs/design.md).
    pub fn short_name(self) -> &'static str {
        match self {
            ProviderId::Cursor => "Grok Build",
            p => p.name(),
        }
    }

    /// Stable lowercase key used in Account ids and the Usage Feed, such as `codex`.
    pub fn key(self) -> &'static str {
        match self {
            ProviderId::Codex => "codex",
            ProviderId::Cursor => "cursor",
            ProviderId::Copilot => "copilot",
            ProviderId::Ollama => "ollama",
            ProviderId::OpenRouter => "openrouter",
            ProviderId::Zai => "zai",
            ProviderId::Claude => "claude",
            ProviderId::Grok => "grok",
            ProviderId::Amp => "amp",
            ProviderId::Muse => "muse",
            ProviderId::OpenCode => "opencode",
            ProviderId::Devin => "devin",
        }
    }

    /// The Provider whose `key()` this is (the state store's stored form).
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "codex" => Some(ProviderId::Codex),
            "cursor" => Some(ProviderId::Cursor),
            "copilot" => Some(ProviderId::Copilot),
            "ollama" => Some(ProviderId::Ollama),
            "openrouter" => Some(ProviderId::OpenRouter),
            "zai" => Some(ProviderId::Zai),
            "claude" => Some(ProviderId::Claude),
            "grok" => Some(ProviderId::Grok),
            "amp" => Some(ProviderId::Amp),
            "muse" => Some(ProviderId::Muse),
            "opencode" => Some(ProviderId::OpenCode),
            "devin" => Some(ProviderId::Devin),
            _ => None,
        }
    }

    /// The tool a user signs in again with when a Detected Account's login is broken.
    pub fn local_tool(self) -> &'static str {
        match self {
            ProviderId::Codex => "the Codex CLI",
            ProviderId::Cursor => "Grok Build (Cursor) or its CLI",
            ProviderId::Copilot => "your editor's Copilot plugin or the GitHub CLI (gh auth login)",
            ProviderId::OpenRouter => "the OPENROUTER_API_KEY environment variable",
            // No Detected Account source: the key was entered in Headroom.
            ProviderId::Ollama | ProviderId::Zai => "Headroom with a new API key",
            ProviderId::Claude => "Claude Code",
            ProviderId::Grok => "the Grok CLI (grok login)",
            // Signed in inside Headroom only: the device-code sign-in is the way back.
            ProviderId::Amp | ProviderId::Muse => "Headroom (Add account)",
            ProviderId::OpenCode => "the OpenCode CLI (opencode auth login, with a new OpenCode Console API key)",
            ProviderId::Devin => "the Devin CLI (devin auth login)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInMethod {
    BrowserOAuth,
    DeviceCode,
    ApiKey,
}

/// An Account found from a login another tool keeps on this machine. Headroom reads its token
/// and never refreshes, rewrites or deletes it (ADR 0003).
#[derive(Clone, Debug)]
pub struct DetectedAccount {
    pub provider: ProviderId,
    /// The login label shown to the user (for example the e-mail).
    pub label: String,
    /// The Provider's own account id, where the login carries one.
    pub provider_account_id: Option<String>,
    /// The file the login came from; for a login held in an environment variable, a path
    /// `$NAME` naming that variable.
    pub source: PathBuf,
    pub access_token: Secret,
    /// The access token's expiry, where the login records one.
    pub expires_at: Option<UnixTime>,
}

/// A local login exists but cannot be read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectionError {
    pub provider: ProviderId,
    pub source: PathBuf,
    pub reason: String,
}

impl fmt::Display for DetectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: cannot read login {}: {}",
            self.provider.name(),
            self.source.display(),
            self.reason
        )
    }
}

impl std::error::Error for DetectionError {}

/// Why a usage read failed. Each message names the Provider, the request and the bad value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderError {
    /// HTTP 401/403, or a Detected Account token that has expired.
    LoginBroken { provider: ProviderId, reason: String },
    /// HTTP 429, with Retry-After in seconds when sent.
    BackingOff {
        provider: ProviderId,
        retry_after_secs: Option<u64>,
    },
    /// The request got no HTTP answer.
    Network {
        provider: ProviderId,
        url: String,
        reason: String,
    },
    /// The answer no longer matches what the module expects (the endpoint changed).
    UnexpectedResponse {
        provider: ProviderId,
        url: String,
        reason: String,
    },
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProviderError::LoginBroken { provider, reason } => write!(f, "{}: login broken: {reason}", provider.name()),
            ProviderError::BackingOff {
                provider,
                retry_after_secs: Some(s),
            } => {
                write!(f, "{}: rate limited, retry after {s}s", provider.name())
            }
            ProviderError::BackingOff {
                provider,
                retry_after_secs: None,
            } => write!(f, "{}: rate limited", provider.name()),
            ProviderError::Network { provider, url, reason } => {
                write!(f, "{}: GET {url} failed: {reason}", provider.name())
            }
            ProviderError::UnexpectedResponse { provider, url, reason } => {
                write!(f, "{}: unexpected response from {url}: {reason}", provider.name())
            }
        }
    }
}

impl std::error::Error for ProviderError {}

/// Who an API key belongs to, as the Provider reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyIdentity {
    /// The login label shown to the user (an e-mail, the key's own label).
    pub label: String,
    /// The Provider's own account id, where it reports one.
    pub provider_account_id: Option<String>,
}

/// One read with an API key: whose key it is and the usage it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyRead {
    pub identity: KeyIdentity,
    pub report: UsageReport,
}

/// A Provider whose Accounts sign in with an API key. An API key does not expire and is never
/// refreshed; a refused key is a broken login.
pub trait ApiKeyProvider: Provider {
    /// Reads usage and identity with `key` through `http`.
    fn read_with_key(&self, key: &Secret, http: &dyn HttpTransport, now: UnixTime) -> Result<KeyRead, ProviderError>;
}

/// One Provider module.
pub trait Provider: Send + Sync {
    fn id(&self) -> ProviderId;

    /// The in-app sign-in methods the Provider allows.
    fn sign_in_methods(&self) -> &'static [SignInMethod];

    /// Logins for this Provider that tools on this machine already hold. Never refreshes a token.
    /// A missing login is an empty list; a login that exists but cannot be read is an error.
    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError>;

    /// Reads the Account's usage through `http`. A Detected Account token that expired before
    /// `now` is a broken login; no request is sent for it.
    fn read_usage(
        &self,
        account: &DetectedAccount,
        http: &dyn HttpTransport,
        now: UnixTime,
    ) -> Result<UsageReport, ProviderError>;
}

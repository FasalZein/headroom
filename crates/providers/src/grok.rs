//! Grok (xAI): Detected Accounts from the Grok CLI's `~/.grok/auth.json` (`$GROK_HOME`), read only;
//! device-code sign-in at auth.x.ai; usage from cli-chat-proxy.grok.com/v1/billing?format=credits,
//! whose creditUsagePercent over currentPeriod becomes one Usage Window.

use std::fmt;
use std::path::{Path, PathBuf};

use headroom_core::{
    DetectedAccount, DetectionError, HttpRequest, HttpTransport, Percent, Provider, ProviderError, ProviderId, Secret,
    SignInMethod, TokenRecord, UnixTime, UsageReport, UsageWindow,
};
use serde_json::Value;

use crate::device_code::{self, Clock, DeviceClient, DeviceCode, DeviceFlowError};
use crate::jwt;

const P: ProviderId = ProviderId::Grok;
const BILLING_URL: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
/// The Grok CLI's public OAuth client at auth.x.ai (OpenUsage v0.8 GrokLogin, 98d8243).
pub const CLIENT_ID: &str = "b1a00492-073a-47ea-816f-4c329264a828";
const SCOPE: &str = "openid email offline_access grok-cli:access";
const DEVICE_URL: &str = "https://auth.x.ai/oauth2/device/code";
pub const TOKEN_URL: &str = "https://auth.x.ai/oauth2/token";
/// The value the Grok CLI sends in `X-XAI-Token-Auth`; the billing endpoint needs it.
const TOKEN_AUTH: &str = "xai-grok-cli";
const WINDOW_ID: &str = "grok:credits";

pub struct GrokProvider {
    /// The Grok CLI's home (`$GROK_HOME` or `~/.grok`); None when no home is known.
    home: Option<PathBuf>,
    billing_url: String,
}

impl GrokProvider {
    /// Reads logins from `$GROK_HOME/auth.json`, else `~/.grok/auth.json`.
    pub fn from_env() -> Self {
        let home = std::env::var_os("GROK_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|h| h.join(".grok")));
        Self {
            home,
            billing_url: BILLING_URL.into(),
        }
    }

    /// Reads logins from `home/auth.json`.
    pub fn with_home(home: impl Into<PathBuf>) -> Self {
        Self {
            home: Some(home.into()),
            billing_url: BILLING_URL.into(),
        }
    }

    /// Points usage reads at another URL (a local fake server). Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_billing_url(mut self, url: impl Into<String>) -> Self {
        self.billing_url = url.into();
        self
    }

    pub fn billing_url(&self) -> &str {
        &self.billing_url
    }

    /// The device-code sign-in at auth.x.ai: shows the code through `show`, then names the Account
    /// from the access token's claims (`email`, `sub`). Stores nothing.
    pub fn sign_in(
        &self,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        show: &mut dyn FnMut(&DeviceCode),
    ) -> Result<SignedIn, SignInError> {
        let token = device_code::sign_in(http, clock, &device_client(), show).map_err(SignInError::Device)?;
        let claims = jwt::claims(token.access_token.expose()).ok();
        let claim = |k: &str| {
            claims
                .as_ref()
                .and_then(|c| c.get(k))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let email = claim("email");
        let account_id = claim("sub").or_else(|| email.clone()).ok_or(SignInError::NoIdentity)?;
        let expires_at = token
            .expires_in
            .map(|s| UnixTime(clock.now().0.saturating_add(s.min(i64::MAX as u64) as i64)))
            .or_else(|| jwt_expiry(token.access_token.expose()));
        Ok(SignedIn {
            label: email.unwrap_or_else(|| account_id.clone()),
            record: TokenRecord {
                access_token: token.access_token,
                refresh_token: token.refresh_token,
                expires_at,
                provider_account_id: Some(account_id),
            },
        })
    }
}

/// The auth.x.ai device-code client.
pub fn device_client() -> DeviceClient {
    DeviceClient {
        start_url: DEVICE_URL.into(),
        token_url: TOKEN_URL.into(),
        client_id: CLIENT_ID.into(),
        scope: Some(SCOPE.into()),
        start_fields: Vec::new(),
        headers: vec![("User-Agent".into(), "headroom".into())],
    }
}

/// A finished device-code sign-in, not stored yet.
#[derive(Clone, Debug)]
pub struct SignedIn {
    pub label: String,
    /// `provider_account_id` is always set (the token's `sub`, else its `email`).
    pub record: TokenRecord,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInError {
    Device(DeviceFlowError),
    /// The access token names no account (no `sub` or `email` claim).
    NoIdentity,
}

impl fmt::Display for SignInError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignInError::Device(e) => write!(f, "{}: device sign-in: {e}", P.name()),
            SignInError::NoIdentity => write!(
                f,
                "{}: the access token from {TOKEN_URL} has neither a sub nor an email claim",
                P.name()
            ),
        }
    }
}

impl std::error::Error for SignInError {}

/// Refreshes the token record of an Account signed in inside Headroom (form POST to auth.x.ai,
/// as the Grok CLI does). Never call it for a Detected Account.
pub fn refresh(record: &TokenRecord, http: &dyn HttpTransport, now: UnixTime) -> Result<TokenRecord, String> {
    let refresh = record
        .refresh_token
        .as_ref()
        .ok_or("the stored Grok token record has no refresh token")?;
    let request = HttpRequest::post_form(
        TOKEN_URL,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", CLIENT_ID),
            ("refresh_token", refresh.expose()),
        ],
    )
    .header("Accept", "application/json");
    let response = http
        .send(&request)
        .map_err(|e| format!("POST {TOKEN_URL} failed: {}", e.reason))?;
    if !(200..=299).contains(&response.status) {
        return Err(format!("POST {TOKEN_URL} answered HTTP {}", response.status));
    }
    let doc: Value =
        serde_json::from_slice(&response.body).map_err(|e| format!("POST {TOKEN_URL}: body is not JSON: {e}"))?;
    let access = doc
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("POST {TOKEN_URL}: access_token is missing or empty"))?;
    let expires_at = doc
        .get("expires_in")
        .and_then(Value::as_u64)
        .map(|s| UnixTime(now.0.saturating_add(s.min(i64::MAX as u64) as i64)))
        .or_else(|| jwt_expiry(access));
    Ok(TokenRecord {
        access_token: Secret::new(access),
        refresh_token: doc
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(Secret::new)
            .or_else(|| record.refresh_token.clone()),
        expires_at,
        provider_account_id: record.provider_account_id.clone(),
    })
}

fn jwt_expiry(token: &str) -> Option<UnixTime> {
    jwt::claims(token)
        .ok()?
        .get("exp")
        .and_then(Value::as_i64)
        .map(UnixTime)
}

fn detection_error(source: &Path, reason: impl Into<String>) -> DetectionError {
    DetectionError {
        provider: P,
        source: source.to_owned(),
        reason: reason.into(),
    }
}

/// Parses the Grok CLI's auth.json: an object of entries (key `<issuer>::<client id>`), each with
/// the access token in `key`. Entries without a token are skipped; the token is never refreshed.
pub fn parse_auth(source: &Path, bytes: &[u8]) -> Result<Vec<DetectedAccount>, DetectionError> {
    let doc: Value = serde_json::from_slice(bytes).map_err(|e| detection_error(source, format!("not JSON: {e}")))?;
    let entries = doc
        .as_object()
        .ok_or_else(|| detection_error(source, "not a JSON object of login entries"))?;
    let mut found = Vec::new();
    for (name, entry) in entries {
        let Some(token) = entry
            .get("key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        let claims = jwt::claims(token).ok().or_else(|| {
            entry
                .get("id_token")
                .and_then(Value::as_str)
                .and_then(|t| jwt::claims(t).ok())
        });
        let claim = |k: &str| {
            claims
                .as_ref()
                .and_then(|c| c.get(k))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let email = claim("email");
        let sub = claim("sub");
        let entry_expiry = ["expires_at", "expires"]
            .iter()
            .find_map(|k| entry.get(*k).and_then(Value::as_str))
            .and_then(crate::api_key::parse_rfc3339)
            .map(UnixTime);
        found.push(DetectedAccount {
            provider: P,
            label: email
                .clone()
                .or_else(|| sub.clone())
                .unwrap_or_else(|| "Grok account".into()),
            provider_account_id: sub.or(email).or_else(|| Some(name.clone())),
            source: source.to_owned(),
            access_token: Secret::new(token),
            expires_at: jwt_expiry(token).or(entry_expiry),
        });
    }
    Ok(found)
}

/// The Usage Window label for a currentPeriod type.
fn period_label(kind: Option<&str>) -> &'static str {
    match kind {
        Some("USAGE_PERIOD_TYPE_WEEKLY") => "Weekly",
        Some("USAGE_PERIOD_TYPE_MONTHLY") => "Monthly",
        Some("USAGE_PERIOD_TYPE_DAILY") => "Daily",
        _ => "Credits",
    }
}

/// Maps a billing?format=credits body to a usage report: creditUsagePercent over currentPeriod
/// becomes one Usage Window whose Window Reset is the period end and whose span is end − start.
/// proto-JSON leaves zero fields out, so an absent creditUsagePercent is 0 %. `url` names the
/// request in errors.
pub fn map_billing(body: &[u8], url: &str) -> Result<UsageReport, ProviderError> {
    let bad = |reason: String| ProviderError::UnexpectedResponse {
        provider: P,
        url: url.into(),
        reason,
    };
    let doc: Value = serde_json::from_slice(body).map_err(|e| bad(format!("body is not JSON: {e}")))?;
    let config = doc
        .get("config")
        .filter(|c| c.is_object())
        .ok_or_else(|| bad("config is missing or not an object".into()))?;
    let period = config
        .get("currentPeriod")
        .filter(|c| c.is_object())
        .ok_or_else(|| bad("config.currentPeriod is missing or not an object".into()))?;
    let time = |key: &str| -> Result<i64, ProviderError> {
        let v = period
            .get(key)
            .ok_or_else(|| bad(format!("config.currentPeriod.{key} is missing")))?;
        v.as_str()
            .and_then(|s| crate::api_key::parse_rfc3339(s.trim()))
            .ok_or_else(|| bad(format!("config.currentPeriod.{key} is not an RFC 3339 time: {v}")))
    };
    let (start, end) = (time("start")?, time("end")?);
    if end <= start {
        return Err(bad(format!(
            "config.currentPeriod ends at {end}, not after its start {start}"
        )));
    }
    let used = match config.get("creditUsagePercent") {
        None => 0.0,
        Some(v) => v
            .as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
            .ok_or_else(|| bad(format!("config.creditUsagePercent is not a number: {v}")))?,
    };
    let percent_used = Percent::clamped(used).map_err(|e| bad(format!("config.creditUsagePercent: {e}")))?;
    Ok(UsageReport {
        subscription: None,
        windows: vec![UsageWindow {
            id: WINDOW_ID.into(),
            label: period_label(period.get("type").and_then(Value::as_str)).into(),
            percent_used,
            resets_at: Some(UnixTime(end)),
            duration_secs: Some((end - start) as u64),
        }],
        balances: Vec::new(),
        reset_credits: None,
    })
}

/// Reads one Grok Account's credits. Used for Detected Accounts and Accounts signed in inside
/// Headroom; an access token that expired before `now` is a broken login and sends no request.
pub fn read_usage(
    account: &DetectedAccount,
    billing_url: &str,
    http: &dyn HttpTransport,
    now: UnixTime,
) -> Result<UsageReport, ProviderError> {
    if let Some(exp) = account.expires_at
        && exp <= now
    {
        return Err(ProviderError::LoginBroken {
            provider: P,
            reason: format!(
                "the access token from {} expired at {}; sign in again in {}",
                account.source.display(),
                exp.0,
                P.local_tool()
            ),
        });
    }
    let url = billing_url.to_owned();
    let request = HttpRequest::get(&url)
        .header("Accept", "application/json")
        .header("User-Agent", "headroom")
        .header("X-XAI-Token-Auth", TOKEN_AUTH)
        .bearer(account.access_token.clone());
    let response = http.send(&request).map_err(|e| ProviderError::Network {
        provider: P,
        url: url.clone(),
        reason: e.reason,
    })?;
    match response.status {
        200..=299 => map_billing(&response.body, &url),
        // A team login has no personal credits pool (OpenUsage: HTTP 412 "No personal team"):
        // the Account is fine and has no Usage Window.
        412 if String::from_utf8_lossy(&response.body)
            .to_ascii_lowercase()
            .contains("no personal team") =>
        {
            Ok(UsageReport {
                subscription: None,
                windows: Vec::new(),
                balances: Vec::new(),
                reset_credits: None,
            })
        }
        401 | 403 => Err(ProviderError::LoginBroken {
            provider: P,
            reason: format!(
                "GET {url} answered HTTP {}; sign in again in {}",
                response.status,
                P.local_tool()
            ),
        }),
        429 => Err(ProviderError::BackingOff {
            provider: P,
            retry_after_secs: response.header("retry-after").and_then(|v| v.trim().parse().ok()),
        }),
        status => Err(ProviderError::UnexpectedResponse {
            provider: P,
            url,
            reason: format!("HTTP {status}"),
        }),
    }
}

impl Provider for GrokProvider {
    fn id(&self) -> ProviderId {
        P
    }

    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[SignInMethod::DeviceCode]
    }

    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError> {
        let Some(home) = &self.home else { return Ok(Vec::new()) };
        let path = home.join("auth.json");
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(detection_error(&path, e.to_string())),
        };
        parse_auth(&path, &bytes)
    }

    fn read_usage(
        &self,
        account: &DetectedAccount,
        http: &dyn HttpTransport,
        now: UnixTime,
    ) -> Result<UsageReport, ProviderError> {
        read_usage(account, &self.billing_url, http, now)
    }
}

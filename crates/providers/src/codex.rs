//! Codex / ChatGPT: Detected Account from the Codex CLI's auth.json, usage from wham/usage.

use std::path::{Path, PathBuf};

use headroom_core::{
    DetectedAccount, DetectionError, HttpRequest, HttpTransport, Percent, Provider, ProviderError, ProviderId, Secret,
    SignInMethod, UnixTime, UsageReport, UsageWindow,
};
use serde_json::Value;

use crate::jwt;

const BASE_URL: &str = "https://chatgpt.com";
const USAGE_PATH: &str = "/backend-api/wham/usage";
const HOUR: u64 = 3600;
const P: ProviderId = ProviderId::Codex;

pub struct CodexProvider {
    /// The Codex CLI's home directory (`$CODEX_HOME` or `~/.codex`); None when no home is known.
    home: Option<PathBuf>,
    base_url: String,
}

impl CodexProvider {
    /// Reads logins from `$CODEX_HOME/auth.json`, else `~/.codex/auth.json`.
    pub fn from_env() -> Self {
        let home = std::env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|h| h.join(".codex")));
        Self {
            home,
            base_url: BASE_URL.into(),
        }
    }

    /// Reads logins from `home/auth.json`.
    pub fn with_home(home: impl Into<PathBuf>) -> Self {
        Self {
            home: Some(home.into()),
            base_url: BASE_URL.into(),
        }
    }

    /// Points usage reads at another origin (a local fake server). Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// The origin (`https://chatgpt.com`, or a test server): Reset Credit spends go there.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn usage_url(&self) -> String {
        format!("{}{USAGE_PATH}", self.base_url)
    }
}

fn detection_error(source: &Path, reason: impl Into<String>) -> DetectionError {
    DetectionError {
        provider: P,
        source: source.to_owned(),
        reason: reason.into(),
    }
}

/// Parses a Codex CLI auth.json. None when it holds no ChatGPT login (API-key mode).
pub fn parse_auth(source: &Path, bytes: &[u8]) -> Result<Option<DetectedAccount>, DetectionError> {
    let doc: Value = serde_json::from_slice(bytes).map_err(|e| detection_error(source, format!("not JSON: {e}")))?;
    let Some(tokens) = doc.get("tokens").filter(|t| !t.is_null()) else {
        return Ok(None);
    };
    let access = tokens
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| detection_error(source, "tokens.access_token is missing or not a string"))?;
    let expires_at = jwt::claims(access)
        .map_err(|e| detection_error(source, format!("tokens.access_token: {e}")))?
        .get("exp")
        .and_then(Value::as_i64)
        .map(UnixTime);
    let account_id = tokens.get("account_id").and_then(Value::as_str).map(str::to_owned);
    let email = tokens
        .get("id_token")
        .and_then(Value::as_str)
        .and_then(|t| jwt::claims(t).ok())
        .and_then(|c| c.get("email").and_then(Value::as_str).map(str::to_owned));
    let label = email
        .or_else(|| account_id.clone())
        .unwrap_or_else(|| "Codex account".into());
    Ok(Some(DetectedAccount {
        provider: P,
        label,
        provider_account_id: account_id,
        source: source.to_owned(),
        access_token: Secret::new(access),
        expires_at,
    }))
}

fn window_label(slot: &str, seconds: Option<u64>) -> String {
    match seconds {
        Some(s) if s == 5 * HOUR => "5-hour".into(),
        Some(s) if s == 7 * 24 * HOUR => "Weekly".into(),
        Some(s) if s > 0 => format!("{}-hour", (s as f64 / HOUR as f64).round() as u64),
        _ => format!("{}{}", slot[..1].to_ascii_uppercase(), &slot[1..]),
    }
}

/// Maps a wham/usage response body to a usage report. `url` names the request in errors.
pub fn map_usage(body: &[u8], url: &str) -> Result<UsageReport, ProviderError> {
    let bad = |reason: String| ProviderError::UnexpectedResponse {
        provider: P,
        url: url.into(),
        reason,
    };
    let doc: Value = serde_json::from_slice(body).map_err(|e| bad(format!("body is not JSON: {e}")))?;
    if !doc.is_object() {
        return Err(bad(format!("body is not a JSON object: {doc}")));
    }
    let subscription = doc.get("plan_type").and_then(Value::as_str).map(str::to_owned);
    let mut windows = Vec::new();
    // rate_limit: null means the plan has no Usage Windows; a body without the key no longer
    // matches the endpoint (herdr treats both as "no windows").
    let rl = doc
        .get("rate_limit")
        .ok_or_else(|| bad("rate_limit is missing".into()))?;
    if !rl.is_null() {
        if !rl.is_object() {
            return Err(bad(format!("rate_limit is not an object: {rl}")));
        }
        for slot in ["primary", "secondary"] {
            let key = format!("{slot}_window");
            let Some(w) = rl.get(&key).filter(|v| !v.is_null()) else {
                continue;
            };
            if !w.is_object() {
                return Err(bad(format!("rate_limit.{key} is not an object: {w}")));
            }
            // used_percent: null reports no reading for this window; a missing key is a changed shape.
            let used = w
                .get("used_percent")
                .ok_or_else(|| bad(format!("rate_limit.{key}.used_percent is missing")))?;
            if used.is_null() {
                continue;
            }
            let used = used
                .as_f64()
                .ok_or_else(|| bad(format!("rate_limit.{key}.used_percent is not a number: {used}")))?;
            let percent_used =
                Percent::clamped(used).map_err(|e| bad(format!("rate_limit.{key}.used_percent: {e}")))?;
            let duration_secs = match w.get("limit_window_seconds").filter(|v| !v.is_null()) {
                None => None,
                Some(v) => Some(v.as_u64().ok_or_else(|| {
                    bad(format!(
                        "rate_limit.{key}.limit_window_seconds is not a whole number: {v}"
                    ))
                })?),
            };
            let resets_at = match w.get("reset_at").filter(|v| !v.is_null()) {
                None => None,
                Some(v) => Some(UnixTime(
                    v.as_f64()
                        .ok_or_else(|| bad(format!("rate_limit.{key}.reset_at is not a number: {v}")))?
                        .floor() as i64,
                )),
            };
            windows.push(UsageWindow {
                id: format!("codex:{slot}"),
                label: window_label(slot, duration_secs),
                percent_used,
                resets_at,
                duration_secs: duration_secs.filter(|s| *s > 0),
            });
        }
    }
    // Reset Credits: rate_limit_reset_credits.available_count (herdr codexCountOf). A body without
    // it reports no count; a count that is not a whole number is a changed shape.
    let reset_credits = match doc
        .get("rate_limit_reset_credits")
        .filter(|v| !v.is_null())
        .map(|c| c.get("available_count").filter(|v| !v.is_null()))
    {
        None | Some(None) => None,
        Some(Some(v)) => Some(
            v.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| bad(format!("rate_limit_reset_credits.available_count is not a count: {v}")))?,
        ),
    };
    Ok(UsageReport {
        subscription,
        windows,
        balances: Vec::new(),
        reset_credits,
    })
}

impl Provider for CodexProvider {
    fn id(&self) -> ProviderId {
        P
    }

    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[SignInMethod::BrowserOAuth, SignInMethod::DeviceCode]
    }

    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError> {
        let Some(home) = &self.home else { return Ok(Vec::new()) };
        let path = home.join("auth.json");
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(detection_error(&path, e.to_string())),
        };
        Ok(parse_auth(&path, &bytes)?.into_iter().collect())
    }

    fn read_usage(
        &self,
        account: &DetectedAccount,
        http: &dyn HttpTransport,
        now: UnixTime,
    ) -> Result<UsageReport, ProviderError> {
        self.read_with(account, http, now, &format!("sign in again in {}", P.local_tool()))
    }
}

impl CodexProvider {
    /// Reads usage with `account`'s token; `relogin` tells the user how to sign in again after a
    /// broken login (the Codex CLI for a Detected Account, Add account → Codex for an in-app one).
    pub fn read_with(
        &self,
        account: &DetectedAccount,
        http: &dyn HttpTransport,
        now: UnixTime,
        relogin: &str,
    ) -> Result<UsageReport, ProviderError> {
        if let Some(exp) = account.expires_at
            && exp <= now
        {
            return Err(ProviderError::LoginBroken {
                provider: P,
                reason: format!(
                    "the access token in {} expired at {}; {relogin}",
                    account.source.display(),
                    exp.0,
                ),
            });
        }
        let url = self.usage_url();
        let mut request = HttpRequest::get(&url)
            .header("Accept", "application/json")
            .header("User-Agent", "headroom")
            .bearer(account.access_token.clone());
        if let Some(id) = &account.provider_account_id {
            request = request.header("ChatGPT-Account-Id", id);
        }
        let response = http.send(&request).map_err(|e| ProviderError::Network {
            provider: P,
            url: url.clone(),
            reason: e.reason,
        })?;
        match response.status {
            200..=299 => map_usage(&response.body, &url),
            401 | 403 => Err(ProviderError::LoginBroken {
                provider: P,
                reason: format!("GET {url} answered HTTP {}; {relogin}", response.status),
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
}

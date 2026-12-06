//! Devin: the Detected Account from the Devin CLI's ~/.local/share/devin/credentials.toml (read
//! only), the browser sign-in at app.devin.ai/auth/cli/continue (PKCE, loopback on 127.0.0.1,
//! code exchange at api.devin.ai/auth/cli/token), and usage from the Connect RPC
//! SeatManagementService/GetUserStatus on server.codeium.com (or the CLI's api_server_url).
//! Endpoints and field names follow OpenUsage 98d8243 (Sources/OpenUsage/Providers/Devin).

use std::path::PathBuf;
use std::time::Duration;

use headroom_core::{
    Balance, DetectedAccount, DetectionError, HttpRequest, HttpTransport, Percent, Provider, ProviderError, ProviderId,
    Secret, SignInMethod, TokenRecord, UnixTime, UsageReport, UsageWindow,
};
use serde_json::{Value, json};

use crate::oauth::{Loopback, pkce_challenge, random_token, url_encode};

pub const API_SERVER: &str = "https://server.codeium.com";
const STATUS_PATH: &str = "/exa.seat_management_pb.SeatManagementService/GetUserStatus";
const AUTHORIZE_URL: &str = "https://app.devin.ai/auth/cli/continue";
const TOKEN_URL: &str = "https://api.devin.ai/auth/cli/token";
/// Devin's API servers take the session token, with this prefix, as the API key.
const SESSION_PREFIX: &str = "devin-session-token$";
/// The client version OpenUsage reports (DevinUsageClient.cloudCompatVersion).
const CLIENT_VERSION: &str = "1.108.2";
const DAY_SECS: u64 = 24 * 3600;
const WEEK_SECS: u64 = 7 * DAY_SECS;
/// Label of the CLI login: credentials.toml names no user.
const CLI_LABEL: &str = "Devin CLI login";
const P: ProviderId = ProviderId::Devin;

pub struct DevinProvider {
    /// The Devin CLI's credentials.toml; None when no home is known.
    credentials: Option<PathBuf>,
    /// Replaces every API server (the CLI's and the default). Test builds only.
    server_override: Option<String>,
}

impl DevinProvider {
    /// Reads ~/.local/share/devin/credentials.toml.
    pub fn from_env() -> Self {
        Self::with_credentials(std::env::home_dir().map(|h| h.join(".local/share/devin/credentials.toml")))
    }

    /// Reads only the given credentials file (tests and fixtures).
    pub fn with_credentials(path: Option<PathBuf>) -> Self {
        Self {
            credentials: path,
            server_override: None,
        }
    }

    /// Points every usage read at a local fake server. Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_server(mut self, url: impl Into<String>) -> Self {
        self.server_override = Some(url.into());
        self
    }

    /// The API server of an Account: the override, the CLI's api_server_url (for a login from
    /// credentials.toml), else server.codeium.com.
    fn server_for(&self, account: &DetectedAccount) -> String {
        if let Some(s) = &self.server_override {
            return s.clone();
        }
        let from_file = (Some(&account.source) == self.credentials.as_ref())
            .then(|| std::fs::read_to_string(&account.source).ok())
            .flatten()
            .and_then(|text| parse_credentials(&text).ok())
            .and_then(|c| c.api_server_url);
        from_file.unwrap_or_else(|| API_SERVER.to_string())
    }

    /// Reads GetUserStatus with `api_key` on the default server (or the override): the sign-in's
    /// identity read.
    pub fn read_status(&self, api_key: &Secret, http: &dyn HttpTransport) -> Result<Vec<u8>, ProviderError> {
        let server = self.server_override.clone().unwrap_or_else(|| API_SERVER.to_string());
        user_status(&server, api_key, http)
    }
}

/// What the Devin CLI keeps in credentials.toml.
#[derive(Debug)]
pub struct CliCredentials {
    pub api_key: Secret,
    /// An https API server other than the default, where the CLI names one.
    pub api_server_url: Option<String>,
}

/// Parses credentials.toml: `windsurf_api_key` (required) and `api_server_url` (optional; only
/// an https URL is used, so a token never goes out in clear text).
pub fn parse_credentials(text: &str) -> Result<CliCredentials, String> {
    let table: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| format!("not TOML: {}", e.message()))?;
    let api_key = match table.get("windsurf_api_key") {
        Some(toml::Value::String(s)) if !s.trim().is_empty() => Secret::new(s.trim()),
        Some(toml::Value::String(_)) => return Err("windsurf_api_key is empty".into()),
        Some(other) => return Err(format!("windsurf_api_key is a {}, not a string", other.type_str())),
        None => return Err("windsurf_api_key is missing".into()),
    };
    let api_server_url = match table.get("api_server_url") {
        None => None,
        Some(toml::Value::String(s)) if s.trim().is_empty() => None,
        Some(toml::Value::String(s)) if s.trim().starts_with("https://") => {
            Some(s.trim().trim_end_matches('/').to_string())
        }
        Some(toml::Value::String(s)) => return Err(format!("api_server_url is not an https URL: {s}")),
        Some(other) => return Err(format!("api_server_url is a {}, not a string", other.type_str())),
    };
    Ok(CliCredentials {
        api_key,
        api_server_url,
    })
}

fn user_status(server: &str, api_key: &Secret, http: &dyn HttpTransport) -> Result<Vec<u8>, ProviderError> {
    let url = format!("{server}{STATUS_PATH}");
    let body = json!({
        "metadata": {
            "apiKey": api_key.expose(),
            "ideName": "devin",
            "ideVersion": CLIENT_VERSION,
            "extensionName": "devin",
            "extensionVersion": CLIENT_VERSION,
            "locale": "en",
        }
    });
    let request = HttpRequest::post(&url, body.to_string())
        .header("Content-Type", "application/json")
        .header("Connect-Protocol-Version", "1");
    let response = http.send(&request).map_err(|e| ProviderError::Network {
        provider: P,
        url: url.clone(),
        reason: e.reason,
    })?;
    match response.status {
        200..=299 => Ok(response.body),
        401 | 403 => Err(ProviderError::LoginBroken {
            provider: P,
            reason: format!(
                "{url} answered HTTP {}; sign in again in {}",
                response.status,
                P.local_tool()
            ),
        }),
        429 => Err(ProviderError::BackingOff {
            provider: P,
            retry_after_secs: response.header("retry-after").and_then(|v| v.trim().parse().ok()),
        }),
        status => Err(unexpected(&url, format!("HTTP {status}"))),
    }
}

fn unexpected(url: &str, reason: String) -> ProviderError {
    ProviderError::UnexpectedResponse {
        provider: P,
        url: url.to_string(),
        reason,
    }
}

/// A JSON number or a numeric string (proto3 JSON sends int64 as a string).
fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        _ => None,
    }
}

/// One quota: the share left (0 when proto3 JSON omitted it beside a reset) and its reset.
struct Quota {
    remaining: f64,
    resets_at: Option<UnixTime>,
}

fn quota(plan: &Value, remaining_key: &str, reset_key: &str, url: &str) -> Result<Option<Quota>, ProviderError> {
    let resets_at = match plan.get(reset_key) {
        None | Some(Value::Null) => None,
        Some(v) => Some(UnixTime(
            number(v).ok_or_else(|| unexpected(url, format!("planStatus.{reset_key} is not a number: {v}")))? as i64,
        )),
    };
    match plan.get(remaining_key) {
        // Proto3 JSON omits a zero: a quota with a reset and no share has none left.
        None | Some(Value::Null) => Ok(resets_at.map(|r| Quota {
            remaining: 0.0,
            resets_at: Some(r),
        })),
        Some(v) => {
            let remaining =
                number(v).ok_or_else(|| unexpected(url, format!("planStatus.{remaining_key} is not a number: {v}")))?;
            Ok(Some(Quota { remaining, resets_at }))
        }
    }
}

fn window(id: &str, label: &str, q: &Quota, duration: u64, url: &str) -> Result<UsageWindow, ProviderError> {
    Ok(UsageWindow {
        id: format!("devin:{id}"),
        label: label.into(),
        percent_used: Percent::clamped(100.0 - q.remaining)
            .map_err(|e| unexpected(url, format!("{label} quota: {e}")))?,
        resets_at: q.resets_at,
        duration_secs: Some(duration),
    })
}

/// Maps a GetUserStatus answer to Usage Windows: the daily and weekly quotas (reported as the
/// share left, shown as used), and the overage balance in dollars. A plan that hides its daily
/// quota shows one Weekly window: the weekly quota, else the daily share without its reset.
/// `url` names the request in errors.
pub fn map_user_status(body: &[u8], url: &str) -> Result<UsageReport, ProviderError> {
    let doc: Value = serde_json::from_slice(body).map_err(|e| unexpected(url, format!("body is not JSON: {e}")))?;
    let status = doc
        .get("userStatus")
        .filter(|v| v.is_object())
        .ok_or_else(|| unexpected(url, "userStatus is missing".into()))?;
    let empty = json!({});
    let plan = status.get("planStatus").unwrap_or(&empty);
    let info = plan.get("planInfo").unwrap_or(&empty);
    let daily = quota(plan, "dailyQuotaRemainingPercent", "dailyQuotaResetAtUnix", url)?;
    let weekly = quota(plan, "weeklyQuotaRemainingPercent", "weeklyQuotaResetAtUnix", url)?;
    let mut windows = Vec::new();
    if info.get("hideDailyQuota").and_then(Value::as_bool) == Some(true) {
        let shown = weekly.or(daily.map(|d| Quota {
            remaining: d.remaining,
            resets_at: None,
        }));
        if let Some(q) = shown {
            windows.push(window("weekly", "Weekly", &q, WEEK_SECS, url)?);
        }
    } else {
        if let Some(q) = daily {
            windows.push(window("daily", "Daily", &q, DAY_SECS, url)?);
        }
        if let Some(q) = weekly {
            windows.push(window("weekly", "Weekly", &q, WEEK_SECS, url)?);
        }
    }
    let mut balances = Vec::new();
    if let Some(v) = plan.get("overageBalanceMicros") {
        let micros = number(v)
            .ok_or_else(|| unexpected(url, format!("planStatus.overageBalanceMicros is not a number: {v}")))?;
        balances.push(Balance {
            id: "devin:extra".into(),
            label: "Extra usage balance".into(),
            remaining_usd: micros.max(0.0) / 1_000_000.0,
            limit_usd: None,
        });
    }
    let subscription = info
        .get("planName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok(UsageReport {
        subscription,
        windows,
        balances,
        reset_credits: None,
    })
}

/// Who a GetUserStatus answer belongs to: (label, Provider account id). The id is
/// `<email>` or `<email>/<team id>`, as OpenUsage keys Devin Accounts.
pub fn identity(body: &[u8]) -> Result<(String, String), String> {
    let doc: Value = serde_json::from_slice(body).map_err(|e| format!("body is not JSON: {e}"))?;
    let email = doc
        .pointer("/userStatus/email")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("userStatus.email is missing")?;
    let id = match doc
        .pointer("/userStatus/teamId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        Some(team) => format!("{email}/{team}"),
        None => email.to_string(),
    };
    Ok((email.to_string(), id))
}

impl Provider for DevinProvider {
    fn id(&self) -> ProviderId {
        P
    }

    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[SignInMethod::BrowserOAuth]
    }

    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError> {
        let Some(path) = &self.credentials else {
            return Ok(Vec::new());
        };
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => {
                return Err(DetectionError {
                    provider: P,
                    source: path.clone(),
                    reason: e.to_string(),
                });
            }
        };
        let creds = parse_credentials(&text).map_err(|reason| DetectionError {
            provider: P,
            source: path.clone(),
            reason,
        })?;
        Ok(vec![DetectedAccount {
            provider: P,
            label: CLI_LABEL.into(),
            provider_account_id: None,
            source: path.clone(),
            access_token: creds.api_key,
            expires_at: None,
        }])
    }

    fn read_usage(
        &self,
        account: &DetectedAccount,
        http: &dyn HttpTransport,
        _now: UnixTime,
    ) -> Result<UsageReport, ProviderError> {
        let server = self.server_for(account);
        let body = user_status(&server, &account.access_token, http)?;
        map_user_status(&body, &format!("{server}{STATUS_PATH}"))
    }
}

/// One Devin browser sign-in: open [`BrowserSignIn::authorize_url`], wait for the loopback
/// redirect, exchange the code for the session token.
pub struct BrowserSignIn {
    verifier: Secret,
    loopback: Loopback,
    authorize_url: String,
    token_url: String,
}

impl BrowserSignIn {
    /// Binds the loopback redirect (Devin accepts only `http://127.0.0.1:<port>/callback`) and
    /// makes a fresh PKCE verifier and state.
    pub fn start() -> Result<Self, String> {
        Ok(Self {
            verifier: Secret::new(random_token(32)?),
            loopback: Loopback::bind("127.0.0.1", 0, "/callback")?,
            authorize_url: AUTHORIZE_URL.into(),
            token_url: TOKEN_URL.into(),
        })
    }

    /// Points the code exchange at a local fake server. Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_token_url(mut self, url: impl Into<String>) -> Self {
        self.token_url = url.into();
        self
    }

    pub fn redirect_uri(&self) -> &str {
        self.loopback.redirect_uri()
    }

    /// The page the user opens in the browser.
    pub fn authorize_url(&self) -> String {
        format!(
            "{}?redirect_uri={}&state={}&prompt=select_account&code_challenge={}&code_challenge_method=S256&cli_pkce_marker=1",
            self.authorize_url,
            url_encode(self.loopback.redirect_uri()),
            url_encode(self.loopback.state()),
            pkce_challenge(self.verifier.expose()),
        )
    }

    pub fn wait_for_code(&self, timeout: Duration) -> Result<Secret, String> {
        self.loopback.wait_for_code(timeout)
    }

    /// Exchanges the code for the session token: the API key Devin's servers take, prefixed
    /// `devin-session-token$`. Devin session tokens carry no expiry and no refresh token.
    pub fn exchange(&self, code: &Secret, http: &dyn HttpTransport) -> Result<TokenRecord, String> {
        let url = &self.token_url;
        let body = json!({ "code": code.expose(), "code_verifier": self.verifier.expose() });
        let request = HttpRequest::post(url, body.to_string())
            .header("Content-Type", "application/json")
            .header("Accept", "application/json");
        let response = http
            .send(&request)
            .map_err(|e| format!("POST {url} failed: {}", e.reason))?;
        if !(200..=299).contains(&response.status) {
            return Err(format!("POST {url} answered HTTP {}", response.status));
        }
        let doc: Value =
            serde_json::from_slice(&response.body).map_err(|e| format!("POST {url}: body is not JSON: {e}"))?;
        let token = doc
            .get("token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("POST {url}: token is missing or empty"))?;
        let api_key = if token.starts_with(SESSION_PREFIX) {
            token.to_string()
        } else {
            format!("{SESSION_PREFIX}{token}")
        };
        Ok(TokenRecord {
            access_token: Secret::new(api_key),
            refresh_token: None,
            expires_at: None,
            provider_account_id: None,
        })
    }
}

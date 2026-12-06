//! Claude: Detected Account from Claude Code's login (macOS Keychain item, credentials file or
//! CLAUDE_CODE_OAUTH_TOKEN), usage from api.anthropic.com/api/oauth/usage and /profile.
//! Detected tokens are read and never refreshed: this module sends no token-endpoint request.

use std::path::{Path, PathBuf};

use headroom_core::{
    DetectedAccount, DetectionError, HttpRequest, HttpTransport, Percent, Provider, ProviderError, ProviderId, Secret,
    SignInMethod, UnixTime, UsageReport, UsageWindow,
};
use serde_json::Value;

const BASE_URL: &str = "https://api.anthropic.com";
/// One request gives the windows and the Reset Credit grants (cedar_ember); skip_spend reads only.
const USAGE_PATH: &str = "/api/oauth/usage?cedar_ember=1&skip_spend=1";
const PROFILE_PATH: &str = "/api/oauth/profile";
/// Claude Code's keychain item (service name) on macOS when CLAUDE_CONFIG_DIR is not set.
pub const KEYCHAIN_SERVICE: &str = "Claude Code-credentials";
pub const ENV_TOKEN: &str = "CLAUDE_CODE_OAUTH_TOKEN";
/// The usage endpoint reports Reset Credit grants only to recent Claude Code versions
/// (`ineligible_reason: cli_version` otherwise), so requests name a current one.
pub(crate) const USER_AGENT: &str = "claude-cli/2.1.332 (external, cli)";
const HOUR: u64 = 3600;
const WEEK: u64 = 7 * 24 * HOUR;
const P: ProviderId = ProviderId::Claude;

/// Reads one generic-password item by service name. Read only.
pub trait KeychainReader: Send + Sync {
    /// The item's secret bytes; None when no such item exists.
    fn read(&self, service: &str) -> Result<Option<Vec<u8>>, String>;
}

/// macOS: runs `security find-generic-password -s <service> -w` (the first read shows the system
/// access prompt). Elsewhere there is no Claude Code keychain item to read.
pub struct SystemKeychain;

impl KeychainReader for SystemKeychain {
    #[cfg(target_os = "macos")]
    fn read(&self, service: &str) -> Result<Option<Vec<u8>>, String> {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", service, "-w"])
            .output()
            .map_err(|e| format!("cannot run /usr/bin/security: {e}"))?;
        match out.status.code() {
            Some(0) => {
                let mut bytes = out.stdout;
                while bytes.last().is_some_and(|b| *b == b'\n') {
                    bytes.pop();
                }
                Ok(Some(bytes))
            }
            // errSecItemNotFound
            Some(44) => Ok(None),
            code => Err(format!(
                "security find-generic-password -s {service:?} exited with {code:?}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn read(&self, _service: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}

pub struct ClaudeProvider {
    /// `$CLAUDE_CONFIG_DIR` or `~/.claude`: holds `.credentials.json`.
    config_dir: Option<PathBuf>,
    /// `$CLAUDE_CONFIG_DIR/.claude.json` or `~/.claude.json`: login label and account id.
    login_file: Option<PathBuf>,
    env_token: Option<Secret>,
    /// None when CLAUDE_CONFIG_DIR names another profile, whose keychain item has another name.
    keychain: Option<Box<dyn KeychainReader>>,
    base_url: String,
}

impl ClaudeProvider {
    pub fn from_env() -> Self {
        let custom = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let home = std::env::home_dir();
        let (config_dir, login_file) = match &custom {
            Some(dir) => (Some(dir.clone()), Some(dir.join(".claude.json"))),
            None => (
                home.as_ref().map(|h| h.join(".claude")),
                home.as_ref().map(|h| h.join(".claude.json")),
            ),
        };
        Self {
            config_dir,
            login_file,
            env_token: std::env::var(ENV_TOKEN).ok().filter(|t| !t.is_empty()).map(Secret::new),
            keychain: custom
                .is_none()
                .then(|| Box::new(SystemKeychain) as Box<dyn KeychainReader>),
            base_url: BASE_URL.into(),
        }
    }

    /// Explicit sources, for tests and other profiles.
    pub fn with_sources(
        config_dir: impl Into<PathBuf>,
        login_file: impl Into<PathBuf>,
        env_token: Option<Secret>,
        keychain: Option<Box<dyn KeychainReader>>,
    ) -> Self {
        Self {
            config_dir: Some(config_dir.into()),
            login_file: Some(login_file.into()),
            env_token,
            keychain,
            base_url: BASE_URL.into(),
        }
    }

    /// Points usage reads at another origin (a local fake server). Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn usage_url(&self) -> String {
        format!("{}{USAGE_PATH}", self.base_url)
    }

    /// The API origin (`https://api.anthropic.com`, or a test server): Reset Credit spends go there.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn profile_url(&self) -> String {
        format!("{}{PROFILE_PATH}", self.base_url)
    }

    /// Reads usage and profile with `token`. `relogin` says where to sign in again on 401/403.
    pub fn read_with_token(
        &self,
        token: &Secret,
        http: &dyn HttpTransport,
        now: UnixTime,
        relogin: &str,
    ) -> Result<UsageReport, ProviderError> {
        let usage_url = self.usage_url();
        let usage = get_json(http, &usage_url, token, relogin)?;
        let profile_url = self.profile_url();
        let profile = get_json(http, &profile_url, token, relogin)?;
        let mut report = map_usage(&usage, &usage_url, now)?;
        report.subscription = map_profile(&profile, &profile_url)?;
        Ok(report)
    }
}

impl ClaudeProvider {
    /// The login label (e-mail) and account id of `token`'s owner, from api/oauth/profile.
    pub fn read_identity(
        &self,
        token: &Secret,
        http: &dyn HttpTransport,
    ) -> Result<(String, Option<String>), ProviderError> {
        let url = self.profile_url();
        let body = get_json(http, &url, token, "sign in again")?;
        let doc: Value = serde_json::from_slice(&body).map_err(|e| bad(&url, format!("body is not JSON: {e}")))?;
        let email = doc.pointer("/account/email").and_then(non_empty);
        let uuid = doc.pointer("/account/uuid").and_then(non_empty);
        Ok((email.unwrap_or_else(|| "Claude account".into()), uuid))
    }
}

fn get_json(http: &dyn HttpTransport, url: &str, token: &Secret, relogin: &str) -> Result<Vec<u8>, ProviderError> {
    let request = HttpRequest::get(url)
        .header("Accept", "application/json")
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("User-Agent", USER_AGENT)
        .bearer(token.clone());
    let response = http.send(&request).map_err(|e| ProviderError::Network {
        provider: P,
        url: url.into(),
        reason: e.reason,
    })?;
    match response.status {
        200..=299 => Ok(response.body),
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
            url: url.into(),
            reason: format!("HTTP {status}"),
        }),
    }
}

fn detection_error(source: &Path, reason: impl Into<String>) -> DetectionError {
    DetectionError {
        provider: P,
        source: source.to_owned(),
        reason: reason.into(),
    }
}

/// Parses Claude Code credentials JSON (keychain item or .credentials.json). None when it holds
/// no Claude subscription login (for example only `mcpOAuth`).
pub fn parse_credentials(source: &Path, bytes: &[u8]) -> Result<Option<(Secret, Option<UnixTime>)>, DetectionError> {
    let doc: Value = serde_json::from_slice(bytes).map_err(|e| detection_error(source, format!("not JSON: {e}")))?;
    let Some(oauth) = doc.get("claudeAiOauth").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let access = oauth
        .get("accessToken")
        .and_then(Value::as_str)
        .ok_or_else(|| detection_error(source, "claudeAiOauth.accessToken is missing or not a string"))?;
    let expires_at = match oauth.get("expiresAt").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => Some(UnixTime(
            v.as_i64()
                .ok_or_else(|| detection_error(source, format!("claudeAiOauth.expiresAt is not an integer: {v}")))?
                .div_euclid(1000),
        )),
    };
    Ok(Some((Secret::new(access), expires_at)))
}

/// Login label (e-mail) and account id from Claude Code's `.claude.json` `oauthAccount`.
pub fn parse_login(bytes: &[u8]) -> (Option<String>, Option<String>) {
    let doc: Value = serde_json::from_slice(bytes).unwrap_or(Value::Null);
    let acct = &doc["oauthAccount"];
    let text = |k: &str| {
        acct.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    (text("emailAddress"), text("accountUuid"))
}

fn bad(url: &str, reason: String) -> ProviderError {
    ProviderError::UnexpectedResponse {
        provider: P,
        url: url.into(),
        reason,
    }
}

fn epoch(v: &Value, field: &str, url: &str) -> Result<Option<UnixTime>, ProviderError> {
    match v {
        Value::Null => Ok(None),
        Value::Number(n) => Ok(n.as_f64().map(|f| UnixTime(f.floor() as i64))),
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .map(|t| Some(UnixTime(t.timestamp())))
            .map_err(|e| bad(url, format!("{field} is not an RFC 3339 time: {s:?}: {e}"))),
        other => Err(bad(url, format!("{field} is not a time: {other}"))),
    }
}

fn percent(v: &Value, field: &str, url: &str) -> Result<Percent, ProviderError> {
    let n = v
        .as_f64()
        .ok_or_else(|| bad(url, format!("{field} is not a number: {v}")))?;
    Percent::clamped(n).map_err(|e| bad(url, format!("{field}: {e}")))
}

/// JavaScript truthiness of a string field, as herdr's `a || b`.
fn non_empty(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

/// One window of `limits[]`: session → 5-hour, weekly_all → Weekly, weekly_scoped with a model
/// or surface scope → "Weekly · <scope>", any other kind kept under its own name.
pub fn window_of(kind: &str, scope: Option<&str>, percent_used: Percent, resets_at: Option<UnixTime>) -> UsageWindow {
    let (id, label, duration_secs) = match (kind, scope) {
        ("session", _) => ("session".to_string(), "5-hour".to_string(), Some(5 * HOUR)),
        ("weekly_all", _) => ("weekly_all".into(), "Weekly".into(), Some(WEEK)),
        ("weekly_scoped", Some(s)) => (format!("weekly_scoped:{s}"), format!("Weekly · {s}"), Some(WEEK)),
        (k, Some(s)) => (format!("{k}:{s}"), s.to_string(), None),
        (k, None) => (k.to_string(), k.replace('_', " "), None),
    };
    UsageWindow {
        id: format!("claude:{id}"),
        label,
        percent_used,
        resets_at,
        duration_secs,
    }
}

/// Maps an api/oauth/usage body to Usage Windows and the available Reset Credit count.
/// `now` drops grants that already ended. The subscription comes from the profile.
pub fn map_usage(body: &[u8], url: &str, now: UnixTime) -> Result<UsageReport, ProviderError> {
    let doc: Value = serde_json::from_slice(body).map_err(|e| bad(url, format!("body is not JSON: {e}")))?;
    if !doc.is_object() {
        return Err(bad(url, format!("body is not a JSON object: {doc}")));
    }
    let mut windows = Vec::new();
    match doc.get("limits").filter(|v| !v.is_null()) {
        Some(Value::Array(limits)) => {
            for (i, l) in limits.iter().enumerate() {
                let Some(l) = l.as_object() else {
                    return Err(bad(url, format!("limits[{i}] is not an object: {l}")));
                };
                let p = l
                    .get("percent")
                    .ok_or_else(|| bad(url, format!("limits[{i}].percent is missing")))?;
                if p.is_null() {
                    continue;
                }
                let kind = l
                    .get("kind")
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad(url, format!("limits[{i}].kind is missing or not a string")))?;
                let scope = l.get("scope").and_then(|s| {
                    s.get("model")
                        .and_then(|m| m.get("display_name"))
                        .and_then(non_empty)
                        .or_else(|| s.get("surface").and_then(non_empty))
                });
                let resets_at = epoch(
                    l.get("resets_at").unwrap_or(&Value::Null),
                    &format!("limits[{i}].resets_at"),
                    url,
                )?;
                let pct = percent(p, &format!("limits[{i}].percent"), url)?;
                windows.push(window_of(kind, scope.as_deref(), pct, resets_at));
            }
        }
        Some(other) => return Err(bad(url, format!("limits is not a list: {other}"))),
        None => {
            // Older shape: five_hour / seven_day objects with utilization.
            if doc.get("five_hour").is_none() && doc.get("seven_day").is_none() {
                return Err(bad(url, "limits is missing (and no five_hour/seven_day)".into()));
            }
            for (key, kind) in [("five_hour", "session"), ("seven_day", "weekly_all")] {
                let Some(w) = doc.get(key).filter(|v| !v.is_null()) else {
                    continue;
                };
                let Some(u) = w.get("utilization").filter(|v| !v.is_null()) else {
                    continue;
                };
                let pct = percent(u, &format!("{key}.utilization"), url)?;
                let resets_at = epoch(
                    w.get("resets_at").unwrap_or(&Value::Null),
                    &format!("{key}.resets_at"),
                    url,
                )?;
                windows.push(window_of(kind, None, pct, resets_at));
            }
        }
    }
    Ok(UsageReport {
        balances: Vec::new(),
        subscription: None,
        windows,
        reset_credits: reset_credits(doc.get("cedar_ember"), now),
    })
}

/// Available Reset Credits from the cedar_ember block (as herdr counts them): an ineligible
/// account has none; otherwise the resets left on every grant of a known kind that has not ended.
pub fn reset_credits(cedar: Option<&Value>, now: UnixTime) -> Option<u32> {
    let cedar = cedar?.as_object()?;
    if cedar.get("eligible") != Some(&Value::Bool(true)) {
        return Some(0);
    }
    let grants = cedar
        .get("grants")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut total: u32 = 0;
    for g in grants {
        let Some(g) = g.as_object() else { continue };
        let known_kind = g.get("gives_back_weekly") == Some(&Value::Bool(true))
            || matches!(
                g.get("type").and_then(Value::as_str),
                Some("session" | "weekly" | "full")
            )
            || g.get("clears").and_then(Value::as_array).is_some_and(|c| {
                c.iter()
                    .filter_map(Value::as_str)
                    .any(|s| s.starts_with("five_hour") || s.starts_with("seven_day"))
            });
        if !known_kind || !g.get("id").is_some_and(Value::is_string) {
            continue;
        }
        let left = g.get("resets_left").and_then(Value::as_f64).unwrap_or(0.0);
        let ends = g.get("ends_at").and_then(|v| epoch(v, "ends_at", "").ok().flatten());
        if left >= 1.0 && ends.is_some_and(|e| e > now) {
            total = total.saturating_add(left.floor().min(u32::MAX as f64) as u32);
        }
    }
    Some(total)
}

/// Subscription name from an api/oauth/profile body: plan_display_name, else the Max tier, else Pro.
pub fn map_profile(body: &[u8], url: &str) -> Result<Option<String>, ProviderError> {
    let doc: Value = serde_json::from_slice(body).map_err(|e| bad(url, format!("body is not JSON: {e}")))?;
    if !doc.is_object() {
        return Err(bad(url, format!("body is not a JSON object: {doc}")));
    }
    let Some(org) = doc.get("organization").and_then(Value::as_object) else {
        return Ok(None);
    };
    if let Some(name) = org
        .get("plan_display_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(Some(name.into()));
    }
    Ok(match org.get("rate_limit_tier").and_then(Value::as_str) {
        Some("default_claude_max_5x") => Some("Max 5x".into()),
        Some("default_claude_max_20x") => Some("Max 20x".into()),
        _ if org.get("organization_type").and_then(Value::as_str) == Some("claude_pro") => Some("Pro".into()),
        _ => None,
    })
}

impl ClaudeProvider {
    fn login_identity(&self) -> (String, Option<String>) {
        let (email, id) = self
            .login_file
            .as_ref()
            .and_then(|f| std::fs::read(f).ok())
            .map(|b| parse_login(&b))
            .unwrap_or((None, None));
        (email.unwrap_or_else(|| "Claude account".into()), id)
    }

    fn account(&self, source: PathBuf, token: Secret, expires_at: Option<UnixTime>) -> DetectedAccount {
        let (label, provider_account_id) = self.login_identity();
        DetectedAccount {
            provider: P,
            label,
            provider_account_id,
            source,
            access_token: token,
            expires_at,
        }
    }
}

impl Provider for ClaudeProvider {
    fn id(&self) -> ProviderId {
        P
    }

    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[SignInMethod::BrowserOAuth]
    }

    /// One Detected Account: CLAUDE_CODE_OAUTH_TOKEN, else the macOS Keychain item, else the
    /// credentials file (the order Claude Code itself uses).
    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError> {
        if let Some(token) = &self.env_token {
            return Ok(vec![self.account(
                PathBuf::from(format!("${ENV_TOKEN}")),
                token.clone(),
                None,
            )]);
        }
        if let Some(keychain) = &self.keychain {
            let source = PathBuf::from(format!("macOS Keychain item {KEYCHAIN_SERVICE:?}"));
            let found = keychain
                .read(KEYCHAIN_SERVICE)
                .map_err(|e| detection_error(&source, e))?;
            if let Some(bytes) = found
                && let Some((token, exp)) = parse_credentials(&source, &bytes)?
            {
                return Ok(vec![self.account(source, token, exp)]);
            }
        }
        let Some(dir) = &self.config_dir else {
            return Ok(Vec::new());
        };
        let path = dir.join(".credentials.json");
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(detection_error(&path, e.to_string())),
        };
        Ok(parse_credentials(&path, &bytes)?
            .map(|(token, exp)| self.account(path, token, exp))
            .into_iter()
            .collect())
    }

    fn read_usage(
        &self,
        account: &DetectedAccount,
        http: &dyn HttpTransport,
        now: UnixTime,
    ) -> Result<UsageReport, ProviderError> {
        let relogin = format!("sign in again in {}", P.local_tool());
        if let Some(exp) = account.expires_at
            && exp <= now
        {
            return Err(ProviderError::LoginBroken {
                provider: P,
                reason: format!(
                    "the access token in {} expired at {}; {relogin}",
                    account.source.display(),
                    exp.0
                ),
            });
        }
        self.read_with_token(&account.access_token, http, now, &relogin)
    }
}

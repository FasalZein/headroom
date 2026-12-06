//! OpenCode (Go subscription): device-code sign-in on OpenCode Console under the OpenCode CLI's
//! public client, usage from opencode.ai/zen/go/v1/usage and the plan from
//! opencode.ai/console/api/go/status (endpoints and client from OpenUsage 98d8243).
//!
//! Detected Account: the `opencode-go` API key in OpenCode's `auth.json`
//! (`$XDG_DATA_HOME/opencode/auth.json`, default `~/.local/share/opencode/auth.json` on every OS),
//! read only. An API key reads usage but not the plan.
//!
//! A Console sign-in is scoped to one workspace (`org_id`): its Provider account id is
//! `<user id>:<org id>` and every read names that workspace.

use std::path::{Path, PathBuf};

use headroom_core::{
    DetectedAccount, DetectionError, HttpRequest, HttpTransport, Percent, Provider, ProviderError, ProviderId, Secret,
    SignInMethod, UnixTime, UsageReport, UsageWindow,
};
use serde_json::Value;

use crate::api_key::{self, Shape};
use crate::device_account::{self, SignInError, SignedIn};
use crate::device_code::{self, Clock, DeviceClient, DeviceCode};

const P: ProviderId = ProviderId::OpenCode;
pub const CLIENT_ID: &str = "opencode-cli";
const HOUR: u64 = 3600;
const SESSION: u64 = 5 * HOUR;
/// OpenCode rounds `resetInSec` up to whole seconds; an idle rolling window answers
/// `now + 5 h` within this many seconds (OpenUsage's tolerance).
const PLACEHOLDER_TOLERANCE_SECS: i64 = 2;

pub struct OpenCodeProvider {
    base_url: String,
    auth_file: Option<PathBuf>,
}

impl Default for OpenCodeProvider {
    fn default() -> Self {
        Self::new()
    }
}

/// OpenCode's auth.json for this user: `$XDG_DATA_HOME/opencode/auth.json`, else
/// `$HOME/.local/share/opencode/auth.json`.
pub fn default_auth_file() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("share"))
        })?;
    Some(data.join("opencode").join("auth.json"))
}

impl OpenCodeProvider {
    pub fn new() -> Self {
        Self {
            base_url: "https://opencode.ai".into(),
            auth_file: default_auth_file(),
        }
    }

    /// Reads the login from `path` instead of OpenCode's own auth.json.
    pub fn with_auth_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.auth_file = Some(path.into());
        self
    }

    /// Points every request at another origin (a local fake server). Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn usage_url(&self) -> String {
        format!("{}/zen/go/v1/usage", self.base_url)
    }

    pub fn status_url(&self) -> String {
        format!("{}/console/api/go/status", self.base_url)
    }

    pub fn user_url(&self) -> String {
        format!("{}/console/api/user", self.base_url)
    }

    pub fn device_client(&self) -> DeviceClient {
        DeviceClient {
            start_url: format!("{}/console/auth/device/code", self.base_url),
            token_url: format!("{}/console/auth/device/token", self.base_url),
            client_id: CLIENT_ID.into(),
            scope: None,
            start_fields: vec![("supports_org_scope".into(), "true".into())],
            headers: Vec::new(),
        }
    }

    fn get(
        &self,
        url: &str,
        token: &Secret,
        org: Option<(&str, &str)>,
        http: &dyn HttpTransport,
    ) -> Result<Vec<u8>, ProviderError> {
        let mut request = HttpRequest::get(url)
            .header("Accept", "application/json")
            .header("User-Agent", "headroom")
            .bearer(token.clone());
        if let Some((name, id)) = org {
            request = request.header(name, id);
        }
        let response = http.send(&request).map_err(|e| ProviderError::Network {
            provider: P,
            url: url.into(),
            reason: e.reason,
        })?;
        if response.status == 403 && entitlement_error(&response.body) {
            // No Go subscription on this account: no Usage Windows.
            return Ok(br#"{"usage":{}}"#.to_vec());
        }
        if matches!(response.status, 401 | 403)
            && let Some(message) = error_message(&response.body)
        {
            // OpenCode says why (for example "This API key has expired. Create a new API key …").
            return Err(ProviderError::LoginBroken {
                provider: P,
                reason: format!("GET {url} answered HTTP {}: {message}", response.status),
            });
        }
        api_key::body(P, "GET", url, response)
    }

    /// Reads usage with `token`; with a workspace (a Console sign-in) also the plan. A failed plan
    /// read leaves the plan unknown and keeps the Usage Windows.
    pub fn read_with_token(
        &self,
        token: &Secret,
        org_id: Option<&str>,
        http: &dyn HttpTransport,
        now: UnixTime,
    ) -> Result<UsageReport, ProviderError> {
        let url = self.usage_url();
        let body = self.get(&url, token, org_id.map(|o| ("x-opencode-org-id", o)), http)?;
        let mut report = map_usage(&body, &url, now)?;
        if let Some(org) = org_id
            && !report.windows.is_empty()
        {
            let status = self.status_url();
            match self
                .get(&status, token, Some(("x-org-id", org)), http)
                .and_then(|b| map_plan(&b, &status))
            {
                Ok(plan) => report.subscription = Some(plan),
                Err(e) => eprintln!("headroom: plan read failed, shown without a plan: {e}"),
            }
        }
        Ok(report)
    }

    /// Device-code sign-in: the user picks a workspace on the confirm page; the Account is that
    /// member's e-mail in that workspace.
    pub fn sign_in(
        &self,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        show: &mut dyn FnMut(&DeviceCode),
    ) -> Result<SignedIn, SignInError> {
        let token = device_code::sign_in(http, clock, &self.device_client(), show)
            .map_err(|error| SignInError::Device { provider: P, error })?;
        let url = self.user_url();
        let shape = Shape { provider: P, url: &url };
        let org = token
            .org_id
            .clone()
            .ok_or_else(|| SignInError::Identity(shape.bad("the token answer names no org_id workspace")))?;
        let body = self
            .get(&url, &token.access_token, Some(("x-org-id", &org)), http)
            .map_err(SignInError::Identity)?;
        let doc = shape.json(&body).map_err(SignInError::Identity)?;
        let text = |k: &str| {
            doc.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| SignInError::Identity(shape.bad(format!("{k} is missing or not text"))))
        };
        let (id, email) = (text("id")?, text("email")?);
        Ok(SignedIn {
            provider: P,
            label: email,
            record: device_account::record(token, clock.now(), None, format!("{id}:{org}")),
        })
    }
}

fn entitlement_error(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")?
                .get("type")?
                .as_str()
                .map(|t| t.trim() == "EntitlementError")
        })
        .unwrap_or(false)
}

fn error_message(body: &[u8]) -> Option<String> {
    let doc: Value = serde_json::from_slice(body).ok()?;
    let message = doc.get("error")?.get("message")?.as_str()?.trim();
    (!message.is_empty()).then(|| message.chars().take(300).collect())
}

/// The workspace of a Console sign-in's Provider account id `<user id>:<org id>`.
pub fn org_of(provider_account_id: &str) -> Option<&str> {
    provider_account_id
        .rsplit_once(':')
        .map(|(_, org)| org)
        .filter(|o| !o.is_empty())
}

fn window(
    shape: &Shape,
    usage: &Value,
    key: &str,
    label: &str,
    length: Option<u64>,
    now: UnixTime,
) -> Result<Option<UsageWindow>, ProviderError> {
    let Some(w) = usage.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let path = format!("usage.{key}.");
    let percent = shape.required_number(w, &path, "percent")?;
    let percent_used = Percent::clamped(percent).map_err(|e| shape.bad(format!("{path}percent: {e}")))?;
    let reset = match w.get("resetsAt") {
        Some(Value::String(s)) => api_key::parse_rfc3339(s)
            .ok_or_else(|| shape.bad(format!("{path}resetsAt is not an RFC 3339 time: {s}")))?,
        other => return Err(shape.bad(format!("{path}resetsAt is missing or not text: {other:?}"))),
    };
    // An idle rolling window answers resetsAt = now + 5 h, moved on every request: no real reset.
    let placeholder = key == "rolling"
        && percent_used.value() == 0.0
        && (reset - now.0 - SESSION as i64).abs() <= PLACEHOLDER_TOLERANCE_SECS;
    Ok(Some(UsageWindow {
        id: format!("opencode:{key}"),
        label: label.into(),
        percent_used,
        resets_at: (!placeholder).then_some(UnixTime(reset)),
        duration_secs: length,
    }))
}

/// Maps a /zen/go/v1/usage answer read at `now`: `usage.rolling` (5 hours), `weekly`, `monthly`
/// (billing month, length not reported), each `{percent, resetsAt}`.
pub fn map_usage(body: &[u8], url: &str, now: UnixTime) -> Result<UsageReport, ProviderError> {
    let shape = Shape { provider: P, url };
    let doc = shape.json(body)?;
    let usage = shape.object(&doc, "", "usage")?;
    let mut report = UsageReport {
        subscription: None,
        windows: Vec::new(),
        balances: Vec::new(),
        reset_credits: None,
    };
    for (key, label, length) in [
        ("rolling", "Session", Some(SESSION)),
        ("weekly", "Weekly", Some(7 * 24 * HOUR)),
        ("monthly", "Monthly", None),
    ] {
        if let Some(w) = window(&shape, usage, key, label, length, now)? {
            report.windows.push(w);
        }
    }
    Ok(report)
}

/// The plan by the names OpenCode's own pages give the `product`.
pub fn map_plan(body: &[u8], url: &str) -> Result<String, ProviderError> {
    let shape = Shape { provider: P, url };
    let doc = shape.json(body)?;
    match doc.get("product").and_then(Value::as_str) {
        Some("go") => Ok("Go".into()),
        Some("go-plus") => Ok("Go Plus".into()),
        Some("go-teams") => Ok("Go Teams".into()),
        other => Err(shape.bad(format!("product is not go, go-plus or go-teams: {other:?}"))),
    }
}

/// The Detected Account in an auth.json body: its `opencode-go` entry of type `api`.
pub fn detect_in(body: &[u8], source: &Path) -> Result<Vec<DetectedAccount>, DetectionError> {
    let bad = |reason: String| DetectionError {
        provider: P,
        source: source.to_path_buf(),
        reason,
    };
    let doc: Value = serde_json::from_slice(body).map_err(|e| bad(format!("not JSON: {e}")))?;
    let Some(entry) = doc.get("opencode-go").filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    match entry.get("type").and_then(Value::as_str) {
        Some("api") => {}
        // Other login kinds are not a key this module reads.
        _ => return Ok(Vec::new()),
    }
    let key = entry
        .get("key")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| bad("opencode-go.key is missing or not text".into()))?;
    let key = Secret::new(key);
    Ok(vec![DetectedAccount {
        provider: P,
        label: api_key::key_label(P, &key),
        provider_account_id: None,
        source: source.to_path_buf(),
        access_token: key,
        expires_at: None,
    }])
}

impl Provider for OpenCodeProvider {
    fn id(&self) -> ProviderId {
        P
    }

    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[SignInMethod::DeviceCode]
    }

    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError> {
        let Some(path) = &self.auth_file else {
            return Ok(Vec::new());
        };
        match std::fs::read(path) {
            Ok(body) => detect_in(&body, path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(DetectionError {
                provider: P,
                source: path.clone(),
                reason: e.to_string(),
            }),
        }
    }

    fn read_usage(
        &self,
        account: &DetectedAccount,
        http: &dyn HttpTransport,
        now: UnixTime,
    ) -> Result<UsageReport, ProviderError> {
        if account.expires_at.is_some_and(|e| e <= now) {
            return Err(ProviderError::LoginBroken {
                provider: P,
                reason: "the access token has expired; sign in again".into(),
            });
        }
        let org = account.provider_account_id.as_deref().and_then(org_of);
        self.read_with_token(&account.access_token, org, http, now)
    }
}

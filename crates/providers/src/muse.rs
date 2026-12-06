//! Muse Code (Meta): device-code sign-in on auth.meta.com under the Muse CLI's public client; usage
//! from the request the Muse CLI makes at startup, POST api.meta.ai/muse-code/key (endpoints and
//! client from OpenUsage 98d8243). No Detected Account.
//!
//! That answer also carries the account's Model API key: only the fields below are read from it,
//! and the body goes nowhere else (no error message quotes it).

use headroom_core::{
    DetectedAccount, DetectionError, HttpRequest, HttpTransport, Percent, Provider, ProviderError, ProviderId, Secret,
    SignInMethod, UnixTime, UsageReport, UsageWindow,
};
use serde_json::Value;

use crate::api_key::{self, Shape};
use crate::device_account::{self, SignInError, SignedIn};
use crate::device_code::{self, Clock, DeviceClient, DeviceCode};

const P: ProviderId = ProviderId::Muse;
pub const CLIENT_ID: &str = "1031625952748946";
const HOUR: u64 = 3600;

pub struct MuseProvider {
    api_url: String,
    auth_url: String,
}

impl Default for MuseProvider {
    fn default() -> Self {
        Self::new()
    }
}

/// What one key read says: the e-mail and the usage.
#[derive(Clone, Debug, PartialEq)]
pub struct MuseRead {
    pub email: Option<String>,
    pub report: UsageReport,
}

impl MuseProvider {
    pub fn new() -> Self {
        Self {
            api_url: "https://api.meta.ai".into(),
            auth_url: "https://auth.meta.com".into(),
        }
    }

    /// Points every request at another origin (a local fake server). Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        let base = base_url.into();
        self.api_url = base.clone();
        self.auth_url = base;
        self
    }

    pub fn key_url(&self) -> String {
        format!("{}/muse-code/key", self.api_url)
    }

    /// No scope: the usage read needs none and the device endpoint refuses `openid`.
    pub fn device_client(&self) -> DeviceClient {
        DeviceClient {
            start_url: format!("{}/oidc/device/authorization/", self.auth_url),
            token_url: format!("{}/oidc/device/token/", self.auth_url),
            client_id: CLIENT_ID.into(),
            scope: None,
            start_fields: Vec::new(),
            headers: Vec::new(),
        }
    }

    pub fn read(&self, token: &Secret, http: &dyn HttpTransport) -> Result<MuseRead, ProviderError> {
        let url = self.key_url();
        let request = HttpRequest::post(&url, r#"{"onboard":false}"#)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .header("x-api-version", "1.0.0")
            .bearer(token.clone());
        let response = http.send(&request).map_err(|e| ProviderError::Network {
            provider: P,
            url: url.clone(),
            reason: e.reason,
        })?;
        map_key(&api_key::body(P, "POST", &url, response)?, &url)
    }

    /// Device-code sign-in; one read names the Account by the e-mail Muse reports (its account id).
    pub fn sign_in(
        &self,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        show: &mut dyn FnMut(&DeviceCode),
    ) -> Result<SignedIn, SignInError> {
        let token = device_code::sign_in(http, clock, &self.device_client(), show)
            .map_err(|error| SignInError::Device { provider: P, error })?;
        let read = self.read(&token.access_token, http).map_err(SignInError::Identity)?;
        let url = self.key_url();
        let email = read
            .email
            .ok_or_else(|| SignInError::Identity(Shape { provider: P, url: &url }.bad("user_email is missing")))?;
        Ok(SignedIn {
            provider: P,
            label: email.clone(),
            record: device_account::record(token, clock.now(), None, email),
        })
    }
}

fn window(
    shape: &Shape,
    usage: &Value,
    key: &str,
    label: &str,
    length: u64,
) -> Result<Option<UsageWindow>, ProviderError> {
    let Some(w) = usage.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let path = format!("subs_usage.{key}.");
    let used = shape.required_number(w, &path, "used_percent")?;
    let percent_used = Percent::clamped(used).map_err(|e| shape.bad(format!("{path}used_percent: {e}")))?;
    let resets_at = match w.get("resets_at") {
        None | Some(Value::Null) => None,
        Some(v) => {
            Some(UnixTime(v.as_i64().ok_or_else(|| {
                shape.bad(format!("{path}resets_at is not whole seconds"))
            })?))
        }
    };
    Ok(Some(UsageWindow {
        id: format!("muse:{key}"),
        label: label.into(),
        percent_used,
        resets_at,
        duration_secs: Some(length),
    }))
}

/// Maps a /muse-code/key answer. With no active subscription there are no Usage Windows. Muse
/// leaves out `subs_usage` (or a window) until it is first used; a missing window is not shown.
pub fn map_key(body: &[u8], url: &str) -> Result<MuseRead, ProviderError> {
    let shape = Shape { provider: P, url };
    let doc: Value = serde_json::from_slice(body)
        .map_err(|e| shape.bad(format!("body is not JSON (line {}, column {})", e.line(), e.column())))?;
    if !doc.is_object() {
        return Err(shape.bad("body is not a JSON object"));
    }
    let email = doc
        .get("user_email")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let active = doc
        .get("is_subs_active")
        .and_then(Value::as_bool)
        .ok_or_else(|| shape.bad("is_subs_active is missing or not true/false"))?;
    let mut report = UsageReport {
        subscription: None,
        windows: Vec::new(),
        balances: Vec::new(),
        reset_credits: None,
    };
    if active {
        report.subscription = doc.get("subs_tier_name").and_then(Value::as_str).map(str::to_owned);
        if let Some(usage) = doc.get("subs_usage").filter(|v| !v.is_null()) {
            if !usage.is_object() {
                return Err(shape.bad("subs_usage is not an object"));
            }
            for (key, label, length) in [("window", "Session", 5 * HOUR), ("weekly", "Weekly", 7 * 24 * HOUR)] {
                if let Some(w) = window(&shape, usage, key, label, length)? {
                    report.windows.push(w);
                }
            }
        }
    }
    Ok(MuseRead { email, report })
}

impl Provider for MuseProvider {
    fn id(&self) -> ProviderId {
        P
    }

    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[SignInMethod::DeviceCode]
    }

    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError> {
        Ok(Vec::new())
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
                reason: "the access token has expired; sign in again with Add account → Muse Code".into(),
            });
        }
        self.read(&account.access_token, http).map(|r| r.report)
    }
}

//! Z.ai: API-key sign-in; GLM Coding Plan quotas from api.z.ai/api/monitor/usage/quota/limit,
//! the plan name from /api/biz/subscription/list. No Detected Account source is known.

use headroom_core::{
    ApiKeyProvider, DetectedAccount, DetectionError, HttpTransport, KeyIdentity, KeyRead, Percent, Provider,
    ProviderError, ProviderId, Secret, SignInMethod, UnixTime, UsageReport, UsageWindow,
};
use serde_json::Value;

use crate::api_key::{self, Shape};

const BASE_URL: &str = "https://api.z.ai";
const P: ProviderId = ProviderId::Zai;
const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

pub struct ZaiProvider {
    base_url: String,
}

impl Default for ZaiProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ZaiProvider {
    pub fn new() -> Self {
        Self {
            base_url: BASE_URL.into(),
        }
    }

    /// Points reads at another origin (a local fake server). Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn quota_url(&self) -> String {
        format!("{}/api/monitor/usage/quota/limit", self.base_url)
    }

    pub fn subscription_url(&self) -> String {
        format!("{}/api/biz/subscription/list", self.base_url)
    }
}

/// The window length of a limit entry: `number` times `unit` (3 hour, 4 day, 6 week, 5 a
/// 30-day month). None for a unit Z.ai has not been seen to send.
fn length(shape: &Shape, entry: &Value, path: &str) -> Result<Option<u64>, ProviderError> {
    let unit = shape.required_number(entry, path, "unit")?;
    let number = shape.required_number(entry, path, "number")?;
    if number <= 0.0 || number.fract() != 0.0 {
        return Err(shape.bad(format!("{path}number is not a positive whole number: {number}")));
    }
    let unit_secs = match unit as i64 {
        3 => HOUR,
        4 => DAY,
        6 => 7 * DAY,
        5 => 30 * DAY,
        _ => return Ok(None),
    };
    Ok(Some(unit_secs * number as u64))
}

fn length_label(secs: u64) -> String {
    match secs {
        s if s == 7 * DAY => "Weekly".into(),
        s if s == 30 * DAY => "Monthly".into(),
        s if s % DAY == 0 => format!("{}-day", s / DAY),
        s => format!("{}-hour", s / HOUR),
    }
}

fn reset(shape: &Shape, entry: &Value, path: &str) -> Result<Option<UnixTime>, ProviderError> {
    Ok(shape
        .number(entry, path, "nextResetTime")?
        .map(|ms| UnixTime((ms / 1000.0).floor() as i64)))
}

/// Maps a quota/limit body. Token or credit limits (`TOKENS_LIMIT`, renamed `CREDIT_LIMIT`)
/// shorter than a day are the session window, longer ones the weekly window; `TIME_LIMIT` is the
/// monthly web-search allowance. A key with no GLM Coding Plan reads as no Usage Windows.
pub fn map_quota(body: &[u8], url: &str) -> Result<UsageReport, ProviderError> {
    let shape = Shape { provider: P, url };
    let doc = shape.json(body)?;
    let mut report = UsageReport {
        reset_credits: None,
        subscription: None,
        windows: Vec::new(),
        balances: Vec::new(),
    };
    if doc.get("success").and_then(Value::as_bool) == Some(false) {
        let msg = doc.get("msg").and_then(Value::as_str).unwrap_or_default();
        if doc.get("code").and_then(Value::as_i64) == Some(401) {
            return Err(ProviderError::LoginBroken {
                provider: P,
                reason: format!("GET {url} answered code 401 ({msg})"),
            });
        }
        if msg.to_ascii_lowercase().contains("coding plan") {
            return Ok(report);
        }
        return Err(shape.bad(format!("success is false: {msg}")));
    }
    let container = match doc.get("data") {
        None => &doc,
        Some(d) if d.is_object() => d,
        Some(d) => return Err(shape.bad(format!("data is not an object: {d}"))),
    };
    let limits = container
        .get("limits")
        .and_then(Value::as_array)
        .ok_or_else(|| shape.bad("data.limits is missing or not an array"))?;
    for (i, entry) in limits.iter().enumerate() {
        let path = format!("data.limits[{i}].");
        let kind = entry
            .get("type")
            .or_else(|| entry.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "TOKENS_LIMIT" | "CREDIT_LIMIT" => {
                let Some(secs) = length(&shape, entry, &path)? else {
                    continue;
                };
                let pct = shape.required_number(entry, &path, "percentage")?;
                let session = secs < DAY;
                report.windows.push(UsageWindow {
                    id: if session { "zai:session" } else { "zai:weekly" }.into(),
                    label: length_label(secs),
                    percent_used: Percent::clamped(pct).map_err(|e| shape.bad(format!("{path}percentage: {e}")))?,
                    resets_at: reset(&shape, entry, &path)?,
                    duration_secs: Some(secs),
                });
            }
            "TIME_LIMIT" => {
                let used = shape.required_number(entry, &path, "currentValue")?;
                let limit = shape.required_number(entry, &path, "usage")?;
                if limit <= 0.0 {
                    continue;
                }
                let secs = length(&shape, entry, &path)?.unwrap_or(30 * DAY);
                report.windows.push(UsageWindow {
                    id: "zai:web-searches".into(),
                    label: "Web searches".into(),
                    percent_used: Percent::of(used.max(0.0), limit)
                        .map_err(|e| shape.bad(format!("{path}usage: {e}")))?,
                    resets_at: reset(&shape, entry, &path)?,
                    duration_secs: Some(secs),
                });
            }
            _ => {}
        }
    }
    Ok(report)
}

/// The plan name from a subscription/list body: the first entry's `productName`.
pub fn map_plan(body: &[u8], url: &str) -> Result<Option<String>, ProviderError> {
    let shape = Shape { provider: P, url };
    let doc = shape.json(body)?;
    Ok(doc
        .get("data")
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .and_then(|first| first.get("productName"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned))
}

impl ApiKeyProvider for ZaiProvider {
    fn read_with_key(&self, key: &Secret, http: &dyn HttpTransport, _now: UnixTime) -> Result<KeyRead, ProviderError> {
        let url = self.quota_url();
        let mut report = map_quota(&api_key::get(P, http, &url, key)?, &url)?;
        let sub = self.subscription_url();
        report.subscription = map_plan(&api_key::get(P, http, &sub, key)?, &sub)?;
        Ok(KeyRead {
            identity: KeyIdentity {
                label: api_key::key_label(P, key),
                provider_account_id: None,
            },
            report,
        })
    }
}

impl Provider for ZaiProvider {
    fn id(&self) -> ProviderId {
        P
    }

    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[SignInMethod::ApiKey]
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
        self.read_with_key(&account.access_token, http, now).map(|r| r.report)
    }
}

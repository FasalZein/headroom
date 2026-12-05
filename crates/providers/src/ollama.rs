//! Ollama: API-key sign-in; usage from ollama.com/api/balance, identity and plan from /api/me.
//! No Detected Account: the local signing key (~/.ollama/id_ed25519) is not an API key.

use headroom_core::http::Method;
use headroom_core::{
    Allowance, ApiKeyProvider, Balance, DetectedAccount, DetectionError, HttpTransport, KeyIdentity, KeyRead, Percent,
    Provider, ProviderError, ProviderId, Secret, SignInMethod, Span, UnixTime, UsageReport, UsageWindow,
};
use serde_json::Value;

use crate::api_key::{self, Shape};

const BASE_URL: &str = "https://ollama.com";
const P: ProviderId = ProviderId::Ollama;
const HOUR: u64 = 3600;

pub struct OllamaProvider {
    base_url: String,
}

impl Default for OllamaProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl OllamaProvider {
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

    pub fn balance_url(&self) -> String {
        format!("{}/api/balance", self.base_url)
    }

    pub fn me_url(&self) -> String {
        format!("{}/api/me", self.base_url)
    }
}

/// A legacy percent window (`included.session` / `included.weekly`): `remaining_percent` and
/// an optional `resets_at`. The length is OpenUsage's (5 hours, 7 days), only with a reset.
fn percent_window(
    shape: &Shape,
    included: &Value,
    key: &str,
    label: &str,
    length: u64,
) -> Result<Option<UsageWindow>, ProviderError> {
    let Some(entry) = included.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    if !entry.is_object() {
        return Err(shape.bad(format!("included.{key} is not an object: {entry}")));
    }
    let path = format!("included.{key}.");
    let Some(remaining) = shape.number(entry, &path, "remaining_percent")? else {
        return Ok(None);
    };
    let resets_at = time(shape, entry, &path, "resets_at")?;
    let percent_used =
        Percent::clamped(100.0 - remaining).map_err(|e| shape.bad(format!("{path}remaining_percent: {e}")))?;
    Ok(Some(UsageWindow {
        id: format!("ollama:{key}"),
        label: label.into(),
        percent_used,
        resets_at,
        duration_secs: resets_at.map(|_| length),
    }))
}

fn time(shape: &Shape, v: &Value, path: &str, key: &str) -> Result<Option<UnixTime>, ProviderError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => api_key::parse_rfc3339(s)
            .map(|t| Some(UnixTime(t)))
            .ok_or_else(|| shape.bad(format!("{path}{key} is not an RFC 3339 time: {s}"))),
        Some(other) => Err(shape.bad(format!("{path}{key} is not a time: {other}"))),
    }
}

/// Maps an /api/balance body. `included` holds the plan's allowances: legacy session and weekly
/// percents, and a monthly dollar allowance over `period`; `purchased.balance_usd` is bought
/// credit with no span, so an Account detail.
pub fn map_balance(body: &[u8], url: &str) -> Result<UsageReport, ProviderError> {
    let shape = Shape { provider: P, url };
    let doc = shape.json(body)?;
    let included = shape.object(&doc, "", "included")?;
    let mut report = UsageReport {
        reset_credits: None,
        subscription: None,
        windows: Vec::new(),
        balances: Vec::new(),
    };
    for (key, label, length) in [("session", "Session", 5 * HOUR), ("weekly", "Weekly", 7 * 24 * HOUR)] {
        if let Some(w) = percent_window(&shape, included, key, label, length)? {
            report.windows.push(w);
        }
    }
    let allowance = shape.number(included, "included.", "allowance_usd")?;
    if let Some(limit) = allowance.filter(|a| *a > 0.0) {
        let left = shape.required_number(included, "included.", "balance_usd")?;
        let period = match included.get("period").filter(|v| !v.is_null()) {
            Some(p) if p.is_object() => Some(p),
            Some(p) => return Err(shape.bad(format!("included.period is not an object: {p}"))),
            None => None,
        };
        let (from, until) = match period {
            Some(p) => (
                time(&shape, p, "included.period.", "from")?,
                time(&shape, p, "included.period.", "until")?,
            ),
            None => (None, None),
        };
        let length = match (from, until) {
            (Some(f), Some(u)) if u > f => u64::try_from(u.0 - f.0).ok(),
            _ => None,
        };
        let reading = Allowance {
            id: "ollama:monthly".into(),
            label: "Monthly".into(),
            used: (limit - left).clamp(0.0, limit),
            limit,
            span: Span::new(until, length),
        }
        .classify()
        .map_err(|e| shape.bad(format!("included.allowance_usd: {e}")))?;
        report.push(reading);
    }
    if let Some(purchased) = doc.get("purchased").filter(|v| !v.is_null())
        && let Some(left) = shape.number(purchased, "purchased.", "balance_usd")?
    {
        report.balances.push(Balance {
            id: "ollama:purchased".into(),
            label: "Purchased credits".into(),
            remaining_usd: left.max(0.0),
            limit_usd: None,
        });
    }
    if report.windows.is_empty() && report.balances.is_empty() {
        return Err(shape.bad("no session, weekly, monthly or purchased balance in the body"));
    }
    Ok(report)
}

/// Maps an /api/me body to the key's identity and plan. ollama.com capitalises its keys
/// (`Email`, `Plan`); a local Ollama server proxying it lowercases them, so both are read.
pub fn map_me(body: &[u8], url: &str, key: &Secret) -> Result<(KeyIdentity, Option<String>), ProviderError> {
    let shape = Shape { provider: P, url };
    let doc = shape.json(body)?;
    let text = |upper: &str, lower: &str| -> Option<String> {
        doc.get(upper)
            .or_else(|| doc.get(lower))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let plan = text("Plan", "plan").map(|p| {
        let mut c = p.chars();
        c.next()
            .map(|f| f.to_uppercase().chain(c).collect())
            .unwrap_or_default()
    });
    let identity = KeyIdentity {
        label: text("Email", "email").unwrap_or_else(|| api_key::key_label(P, key)),
        provider_account_id: text("ID", "id"),
    };
    Ok((identity, plan))
}

impl ApiKeyProvider for OllamaProvider {
    fn read_with_key(&self, key: &Secret, http: &dyn HttpTransport, _now: UnixTime) -> Result<KeyRead, ProviderError> {
        let url = self.balance_url();
        let mut report = map_balance(&api_key::get(P, http, &url, key)?, &url)?;
        let me = self.me_url();
        let body = api_key::body(P, "POST", &me, api_key::fetch(P, http, Method::Post, &me, key)?)?;
        let (identity, plan) = map_me(&body, &me, key)?;
        report.subscription = plan;
        Ok(KeyRead { identity, report })
    }
}

impl Provider for OllamaProvider {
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

//! OpenRouter: API-key sign-in; key limits from openrouter.ai/api/v1/key, the account's credit
//! balance from /api/v1/credits. Detected Account: the OPENROUTER_API_KEY environment variable.

use std::path::PathBuf;

use headroom_core::http::Method;
use headroom_core::{
    Allowance, ApiKeyProvider, Balance, DetectedAccount, DetectionError, HttpTransport, KeyIdentity, KeyRead, Percent,
    Provider, ProviderError, ProviderId, Secret, SignInMethod, Span, UnixTime, UsageReport, UsageWindow,
};
use serde_json::Value;

use crate::api_key::{self, Shape};

const BASE_URL: &str = "https://openrouter.ai";
const P: ProviderId = ProviderId::OpenRouter;
/// The environment variable a Detected Account comes from.
pub const ENV_VAR: &str = "OPENROUTER_API_KEY";

pub struct OpenRouterProvider {
    /// The key in OPENROUTER_API_KEY when the provider was made; None when unset or empty.
    env_key: Option<Secret>,
    base_url: String,
}

impl OpenRouterProvider {
    /// Detects the key in `$OPENROUTER_API_KEY`.
    pub fn from_env() -> Self {
        Self::with_env_key(std::env::var(ENV_VAR).ok().map(Secret::new))
    }

    /// Detects `key` as if it were in OPENROUTER_API_KEY; an empty key is no key.
    pub fn with_env_key(key: Option<Secret>) -> Self {
        Self {
            env_key: key.filter(|k| !k.expose().trim().is_empty()),
            base_url: BASE_URL.into(),
        }
    }

    /// Points reads at another origin (a local fake server). Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    pub fn key_url(&self) -> String {
        format!("{}/api/v1/key", self.base_url)
    }

    pub fn credits_url(&self) -> String {
        format!("{}/api/v1/credits", self.base_url)
    }
}

/// The span of a limit that resets each UTC `daily`, `weekly` or `monthly` period; None for
/// a limit that never resets (`null`).
fn period_span(shape: &Shape, v: &Value, path: &str, key: &str, now: UnixTime) -> Result<Option<Span>, ProviderError> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(name)) => {
            let (end, length) = api_key::utc_period(name, now.0)
                .ok_or_else(|| shape.bad(format!("{path}{key} is not daily, weekly or monthly: {name}")))?;
            Ok(Span::new(Some(UnixTime(end)), Some(length)))
        }
        Some(other) => Err(shape.bad(format!("{path}{key} is not a string: {other}"))),
    }
}

/// Maps an /api/v1/key body: the key's label and tier, its spending limit, the budget it is
/// checked against, and its free-model requests for the UTC day. A limit that resets is a Usage
/// Window; one that never resets is a balance.
pub fn map_key(body: &[u8], url: &str, key: &Secret, now: UnixTime) -> Result<KeyRead, ProviderError> {
    let shape = Shape { provider: P, url };
    let doc = shape.json(body)?;
    let data = shape.object(&doc, "", "data")?;
    if !data.get("is_management_key").is_some_and(Value::is_boolean) {
        return Err(shape.bad("data.is_management_key is missing or not a boolean"));
    }
    let mut report = UsageReport {
        reset_credits: None,
        subscription: data
            .get("is_free_tier")
            .and_then(Value::as_bool)
            .map(|free| if free { "Free" } else { "Pay-as-you-go" }.to_owned()),
        windows: Vec::new(),
        balances: Vec::new(),
    };
    if let Some(limit) = shape.number(data, "data.", "limit")?.filter(|l| *l > 0.0) {
        let remaining = shape.required_number(data, "data.", "limit_remaining")?;
        let reading = Allowance {
            id: "openrouter:key-limit".into(),
            label: "Key limit".into(),
            used: (limit - remaining.max(0.0)).max(0.0),
            limit,
            span: period_span(&shape, data, "data.", "limit_reset", now)?,
        }
        .classify()
        .map_err(|e| shape.bad(format!("data.limit: {e}")))?;
        report.push(reading);
    }
    if let Some(budget) = data.get("effective_budget").filter(|v| !v.is_null()) {
        let path = "data.effective_budget.";
        if let Some(limit) = shape.number(budget, path, "limit_usd")?.filter(|l| *l > 0.0) {
            let spend = shape.required_number(budget, path, "spend_usd")?;
            let reading = Allowance {
                id: "openrouter:budget".into(),
                label: "Budget".into(),
                used: spend.max(0.0),
                limit,
                span: period_span(&shape, budget, path, "reset_interval", now)?,
            }
            .classify()
            .map_err(|e| shape.bad(format!("{path}limit_usd: {e}")))?;
            report.push(reading);
        }
    }
    if let Some(free) = data.get("free_model_daily_requests").filter(|v| !v.is_null()) {
        let path = "data.free_model_daily_requests.";
        if let Some(limit) = shape.number(free, path, "limit")?.filter(|l| *l > 0.0) {
            let used = shape.required_number(free, path, "used")?;
            let (end, length) = api_key::utc_period("daily", now.0).ok_or_else(|| shape.bad("no UTC day for now"))?;
            report.windows.push(UsageWindow {
                id: "openrouter:free-requests".into(),
                label: "Free requests".into(),
                percent_used: Percent::of(used.max(0.0), limit).map_err(|e| shape.bad(format!("{path}limit: {e}")))?,
                resets_at: Some(UnixTime(end)),
                duration_secs: Some(length),
            });
        }
    }
    let label = data
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| api_key::key_label(P, key));
    Ok(KeyRead {
        identity: KeyIdentity {
            label,
            provider_account_id: None,
        },
        report,
    })
}

/// Maps an /api/v1/credits body: every credit bought minus every credit used, a balance with no
/// span of time (an Account detail, never a Usage Window).
pub fn map_credits(body: &[u8], url: &str) -> Result<Balance, ProviderError> {
    let shape = Shape { provider: P, url };
    let doc = shape.json(body)?;
    let data = shape.object(&doc, "", "data")?;
    let bought = shape.required_number(data, "data.", "total_credits")?;
    let used = shape.required_number(data, "data.", "total_usage")?;
    Ok(Balance {
        id: "openrouter:credits".into(),
        label: "Credits".into(),
        remaining_usd: (bought.max(0.0) - used.max(0.0)).max(0.0),
        limit_usd: None,
    })
}

impl ApiKeyProvider for OpenRouterProvider {
    fn read_with_key(&self, key: &Secret, http: &dyn HttpTransport, now: UnixTime) -> Result<KeyRead, ProviderError> {
        let url = self.key_url();
        let mut read = map_key(&api_key::get(P, http, &url, key)?, &url, key, now)?;
        let credits = self.credits_url();
        let response = api_key::fetch(P, http, Method::Get, &credits, key)?;
        // A management key scoped to one workspace is refused the account's credits (403), while
        // /key accepted it: that Account has no credit balance to show.
        if response.status != 403 {
            let body = api_key::body(P, "GET", &credits, response)?;
            read.report.balances.push(map_credits(&body, &credits)?);
        }
        Ok(read)
    }
}

impl Provider for OpenRouterProvider {
    fn id(&self) -> ProviderId {
        P
    }

    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[SignInMethod::ApiKey]
    }

    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError> {
        Ok(self
            .env_key
            .iter()
            .map(|key| DetectedAccount {
                provider: P,
                label: ENV_VAR.into(),
                provider_account_id: None,
                source: PathBuf::from(format!("${ENV_VAR}")),
                access_token: Secret::new(key.expose().trim()),
                expires_at: None,
            })
            .collect())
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

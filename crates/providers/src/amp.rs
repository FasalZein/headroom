//! Amp: device-code sign-in under the Amp CLI's public WorkOS client; usage from the text
//! `amp usage` prints, read through ampcode.com/api/internal?userDisplayBalanceInfo (endpoints and
//! client from OpenUsage 98d8243). No Detected Account.
//!
//! The text has one line per allowance, for example:
//!
//! ```text
//! Signed in as amp@example.com (example)
//! Amp Megawatt Tier: agent usage $19.98 of $20.00 remaining (100%), orb usage 737.6h of 750h a1.small orb hours remaining (98%) - period 2026-11-09 to 2026-12-09, ends in 29 days
//! Amp Free: 61% remaining today (resets daily)
//! Individual credits: $57.45 remaining (set up auto-reload to avoid running out) - https://ampcode.com/settings
//! ```
//!
//! The tier's dollar allowance is a Usage Window when its line names a billing period, else a
//! balance (spec open question 4). Individual credits are a balance. Workspace balances are left out.

use headroom_core::{
    Allowance, Balance, DetectedAccount, DetectionError, HttpRequest, HttpTransport, Percent, Provider, ProviderError,
    ProviderId, Secret, SignInMethod, Span, TokenRecord, UnixTime, UsageReport, UsageWindow,
};
use serde_json::Value;

use crate::api_key::{self, Shape};
use crate::device_account::{self, SignInError, SignedIn};
use crate::device_code::{self, Clock, DeviceClient, DeviceCode};
use crate::jwt;

const P: ProviderId = ProviderId::Amp;
const DAY: u64 = 86_400;
pub const CLIENT_ID: &str = "client_01JNSEYM3V0J5AXK4YXNXRXTGP";
const BALANCE_BODY: &str = r#"{"method":"userDisplayBalanceInfo","params":{}}"#;

pub struct AmpProvider {
    web_url: String,
    auth_url: String,
}

impl Default for AmpProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl AmpProvider {
    pub fn new() -> Self {
        Self {
            web_url: "https://ampcode.com".into(),
            auth_url: "https://authapi.ampcode.com".into(),
        }
    }

    /// Points every request at another origin (a local fake server). Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        let base = base_url.into();
        self.web_url = base.clone();
        self.auth_url = base;
        self
    }

    pub fn balance_url(&self) -> String {
        format!("{}/api/internal?userDisplayBalanceInfo", self.web_url)
    }

    pub fn device_client(&self) -> DeviceClient {
        DeviceClient {
            start_url: format!("{}/user_management/authorize/device", self.auth_url),
            token_url: format!("{}/user_management/authenticate", self.auth_url),
            client_id: CLIENT_ID.into(),
            scope: None,
            start_fields: Vec::new(),
            headers: Vec::new(),
        }
    }

    /// The page `amp login` opens: it carries the browser's Amp session to the confirm step.
    pub fn verification_link(&self, user_code: &str) -> String {
        format!("{}/auth/cli/device?user_code={user_code}", self.web_url)
    }

    /// The raw balance answer for `token`.
    pub fn fetch_balance(&self, token: &Secret, http: &dyn HttpTransport) -> Result<Vec<u8>, ProviderError> {
        let url = self.balance_url();
        let request = HttpRequest::post(&url, BALANCE_BODY)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .header("User-Agent", "headroom")
            .bearer(token.clone());
        let response = http.send(&request).map_err(|e| ProviderError::Network {
            provider: P,
            url: url.clone(),
            reason: e.reason,
        })?;
        api_key::body(P, "POST", &url, response)
    }

    /// Device-code sign-in: `show` gets the code and Amp's confirm page; then one usage read names
    /// the Account (its e-mail) and proves the token reads usage. Account id: the JWT `sub`.
    pub fn sign_in(
        &self,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        show: &mut dyn FnMut(&DeviceCode),
    ) -> Result<SignedIn, SignInError> {
        let mut show_amp = |code: &DeviceCode| {
            show(&DeviceCode {
                verification_uri_complete: Some(self.verification_link(&code.user_code)),
                ..code.clone()
            })
        };
        let token = device_code::sign_in(http, clock, &self.device_client(), &mut show_amp)
            .map_err(|error| SignInError::Device { provider: P, error })?;
        let url = self.balance_url();
        let body = self
            .fetch_balance(&token.access_token, http)
            .map_err(SignInError::Identity)?;
        let doc = Shape { provider: P, url: &url }
            .json(&body)
            .map_err(SignInError::Identity)?;
        let email = display_text(&doc).as_deref().and_then(email);
        let claims = jwt::claims(token.access_token.expose()).ok();
        let sub = claims
            .as_ref()
            .and_then(|c| c.get("sub"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let exp = claims
            .as_ref()
            .and_then(|c| c.get("exp"))
            .and_then(Value::as_i64)
            .map(UnixTime);
        let label = email.clone().unwrap_or_else(|| P.name().into());
        let account_id = sub.or(email).ok_or_else(|| {
            SignInError::Identity(
                Shape { provider: P, url: &url }.bad("neither a JWT sub nor \"Signed in as\" names the account"),
            )
        })?;
        Ok(SignedIn {
            provider: P,
            label,
            record: device_account::record(token, clock.now(), exp, account_id),
        })
    }
}

impl AmpProvider {
    /// Refreshes the token record of an Amp Account signed in inside Headroom at WorkOS
    /// (`user_management/authenticate`, grant_type refresh_token, the CLI's client id). Amp's
    /// access tokens last about 5 minutes and every refresh rotates the refresh token; the
    /// caller stores the answer before the next use (headroom_core::token_refresh).
    pub fn refresh(
        &self,
        record: &TokenRecord,
        http: &dyn HttpTransport,
        now: UnixTime,
    ) -> Result<TokenRecord, String> {
        let refresh = record
            .refresh_token
            .as_ref()
            .ok_or("the stored Amp token record has no refresh token")?;
        let url = self.device_client().token_url;
        let request = HttpRequest::post_form(
            &url,
            &[
                ("grant_type", "refresh_token"),
                ("client_id", CLIENT_ID),
                ("refresh_token", refresh.expose()),
            ],
        )
        .header("Accept", "application/json");
        let response = http.send(&request).map_err(|e| e.to_string())?;
        if !(200..=299).contains(&response.status) {
            return Err(format!("POST {url} answered HTTP {}", response.status));
        }
        refreshed(&response.body, record, now).map_err(|e| format!("POST {url}: {e}"))
    }
}

/// The record after a WorkOS refresh answer: the new access token (its JWT `exp`, else
/// `expires_in`), the rotated refresh token (the old one when the answer has none).
pub fn refreshed(body: &[u8], previous: &TokenRecord, now: UnixTime) -> Result<TokenRecord, String> {
    let doc: Value = serde_json::from_slice(body).map_err(|e| format!("body is not JSON: {e}"))?;
    let text = |k: &str| doc.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    let access = text("access_token").ok_or("access_token is missing or empty")?;
    let exp = jwt::claims(access)
        .ok()
        .and_then(|c| c.get("exp").and_then(Value::as_i64))
        .map(UnixTime)
        .or_else(|| {
            doc.get("expires_in")
                .and_then(Value::as_i64)
                .map(|s| UnixTime(now.0.saturating_add(s)))
        });
    Ok(TokenRecord {
        access_token: Secret::new(access),
        refresh_token: text("refresh_token")
            .map(Secret::new)
            .or_else(|| previous.refresh_token.clone()),
        expires_at: exp,
        provider_account_id: previous.provider_account_id.clone(),
    })
}

fn display_text(doc: &Value) -> Option<String> {
    doc.get("result")?
        .get("displayText")?
        .as_str()
        .map(|t| t.replace("**", ""))
}

/// The address after "Signed in as".
pub fn email(text: &str) -> Option<String> {
    let rest = after(text, "Signed in as ")?;
    let end = rest.find(|c: char| c.is_whitespace() || c == '(').unwrap_or(rest.len());
    (end > 0).then(|| rest[..end].to_owned())
}

fn after<'a>(hay: &'a str, pat: &str) -> Option<&'a str> {
    hay.find(pat).map(|i| &hay[i + pat.len()..])
}

/// A leading number such as `1,234.5` and the text after it.
fn number(s: &str) -> Option<(f64, &str)> {
    let end = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(s.len());
    let n: f64 = s[..end].replace(',', "").parse().ok()?;
    n.is_finite().then_some((n, &s[end..]))
}

/// "period 2026-11-09 to 2026-12-09": UTC midnights of the two dates, end after start.
fn period(rest: &str) -> Option<(i64, i64)> {
    let tail = after(rest, "period ")?;
    let date = |s: &str| {
        chrono::NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d")
            .ok()?
            .and_hms_opt(0, 0, 0)
            .map(|t| t.and_utc().timestamp())
    };
    let start = date(tail)?;
    let end = date(tail.get(10..)?.strip_prefix(" to ")?)?;
    (end > start).then_some((start, end))
}

/// Maps a userDisplayBalanceInfo answer.
pub fn map_balance(body: &[u8], url: &str) -> Result<UsageReport, ProviderError> {
    let shape = Shape { provider: P, url };
    let doc = shape.json(body)?;
    let text = display_text(&doc).ok_or_else(|| shape.bad("result.displayText is missing or not text"))?;
    let mut report = UsageReport {
        subscription: None,
        windows: Vec::new(),
        balances: Vec::new(),
        reset_credits: None,
    };
    for line in text.lines() {
        if let Some(i) = line.find(" Tier: agent usage $") {
            let plan = line[..i].trim_start();
            let plan = plan.strip_prefix("Amp ").unwrap_or(plan);
            let Some((left, rest)) = number(&line[i + " Tier: agent usage $".len()..]) else {
                return Err(shape.bad(format!("tier line has no dollar amount left: {line}")));
            };
            let Some((limit, rest)) = rest.strip_prefix(" of $").and_then(number) else {
                return Err(shape.bad(format!("tier line has no dollar limit: {line}")));
            };
            if limit <= 0.0 {
                continue;
            }
            report.subscription = Some(plan.to_owned());
            let span = period(rest);
            let reading = Allowance {
                id: "amp:agent".into(),
                label: "Agent usage".into(),
                used: ((limit - left) * 100.0).round() / 100.0,
                limit,
                span: span.and_then(|(s, e)| Span::new(Some(UnixTime(e)), u64::try_from(e - s).ok())),
            }
            .classify()
            .map_err(|e| shape.bad(format!("tier agent usage: {e}")))?;
            report.push(reading);
            // Orb hours are no money: a Usage Window only when the period dates them.
            if let (Some((orb_left, orb_rest)), Some((s, e))) = (after(rest, "orb usage ").and_then(number), span)
                && let Some((orb_limit, _)) = orb_rest.strip_prefix("h of ").and_then(number)
                && let Ok(percent_used) = Percent::of(orb_limit - orb_left, orb_limit)
            {
                report.windows.push(UsageWindow {
                    id: "amp:orb".into(),
                    label: "Orb hours".into(),
                    percent_used,
                    resets_at: Some(UnixTime(e)),
                    duration_secs: u64::try_from(e - s).ok(),
                });
            }
        } else if let Some(rest) = after(line, "Amp Free: ") {
            let percent = if let Some(dollars) = rest.strip_prefix('$') {
                let (left, r) = number(dollars).ok_or_else(|| shape.bad(format!("Amp Free amount: {line}")))?;
                let r = r
                    .trim_start()
                    .strip_prefix('/')
                    .map(str::trim_start)
                    .and_then(|r| r.strip_prefix('$'));
                let (limit, _) = r
                    .and_then(number)
                    .ok_or_else(|| shape.bad(format!("Amp Free limit: {line}")))?;
                Percent::of(limit - left, limit)
            } else {
                let (left, r) = number(rest).ok_or_else(|| shape.bad(format!("Amp Free percent: {line}")))?;
                if !r.starts_with('%') {
                    return Err(shape.bad(format!("Amp Free is neither dollars nor a percent: {line}")));
                }
                Percent::clamped(100.0 - left)
            }
            .map_err(|e| shape.bad(format!("Amp Free: {e}")))?;
            // Resets daily; the text gives no time, so the window has a length and no reset.
            report.windows.push(UsageWindow {
                id: "amp:free".into(),
                label: "Amp Free (daily)".into(),
                percent_used: percent,
                resets_at: None,
                duration_secs: Some(DAY),
            });
            if report.subscription.is_none() {
                report.subscription = Some("Free".into());
            }
        } else if let Some(rest) = after(line, "Individual credits: $") {
            let (left, _) = number(rest).ok_or_else(|| shape.bad(format!("individual credits: {line}")))?;
            report.balances.push(Balance {
                id: "amp:credits".into(),
                label: "Individual credits".into(),
                remaining_usd: left.max(0.0),
                limit_usd: None,
            });
        }
    }
    if report.windows.is_empty() && report.balances.is_empty() {
        return Err(shape.bad("no tier, Amp Free or individual credits line in displayText"));
    }
    Ok(report)
}

impl Provider for AmpProvider {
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
                reason: "the access token has expired; sign in again with Add account → Amp".into(),
            });
        }
        map_balance(&self.fetch_balance(&account.access_token, http)?, &self.balance_url())
    }
}

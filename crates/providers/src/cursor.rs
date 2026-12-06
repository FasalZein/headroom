//! Cursor, renamed Grok Build in November 2026: Detected Accounts from Cursor's local state
//! database and the Cursor CLI's Keychain entry, the cursor.com browser poll sign-in, and usage
//! from api2.cursor.sh DashboardService/GetCurrentPeriodUsage with cursor.com/api/usage-summary as
//! the fallback for accounts whose plan usage has no limit (Enterprise and team seats).

use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use headroom_core::{
    DetectedAccount, DetectionError, HttpRequest, HttpTransport, Percent, Provider, ProviderError, ProviderId, Secret,
    SignInMethod, TokenRecord, TransportError, UnixTime, UsageReport, UsageWindow,
};
use serde_json::Value;

use crate::jwt;

const API_BASE: &str = "https://api2.cursor.sh";
const WEB_BASE: &str = "https://cursor.com";
const USAGE_PATH: &str = "/aiserver.v1.DashboardService/GetCurrentPeriodUsage";
const SUMMARY_PATH: &str = "/api/usage-summary";
const POLL_PATH: &str = "/auth/poll";
const LOGIN_PATH: &str = "/loginDeepControl";
/// Key of the access token in the Cursor app's state database (ItemTable).
const DB_ACCESS_KEY: &str = "cursorAuth/accessToken";
const DB_EMAIL_KEY: &str = "cursorAuth/cachedEmail";
const DB_MEMBERSHIP_KEY: &str = "cursorAuth/stripeMembershipType";
/// The Cursor CLI's macOS Keychain service for its access token.
pub const KEYCHAIN_SERVICE: &str = "cursor-access-token";
/// A billing period when the response gives no start: about one month.
const MONTH_SECS: u64 = 30 * 24 * 3600;
const P: ProviderId = ProviderId::Cursor;

pub struct CursorProvider {
    /// Cursor's state.vscdb; None when no home is known.
    state_db: Option<PathBuf>,
    /// The Cursor CLI's cli-config.json (login label for the Keychain token).
    cli_config: Option<PathBuf>,
    /// Whether to read the Cursor CLI's macOS Keychain entry.
    keychain: bool,
    api_base: String,
    web_base: String,
}

/// Cursor's state database under the OS config directory, as VS Code-based apps place it.
fn default_state_db() -> Option<PathBuf> {
    let home = std::env::home_dir()?;
    let config = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
    };
    Some(config.join("Cursor/User/globalStorage/state.vscdb"))
}

impl CursorProvider {
    /// Reads the Cursor app's state database, the Cursor CLI's Keychain entry (macOS) and
    /// ~/.cursor/cli-config.json.
    pub fn from_env() -> Self {
        Self {
            state_db: default_state_db(),
            cli_config: std::env::home_dir().map(|h| h.join(".cursor/cli-config.json")),
            keychain: cfg!(target_os = "macos"),
            api_base: API_BASE.into(),
            web_base: WEB_BASE.into(),
        }
    }

    /// Reads only the given state database; no Keychain. For tests and fixtures.
    pub fn with_state_db(path: impl Into<PathBuf>) -> Self {
        Self {
            state_db: Some(path.into()),
            cli_config: None,
            keychain: false,
            api_base: API_BASE.into(),
            web_base: WEB_BASE.into(),
        }
    }

    /// Points requests at a local fake server. Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_base_urls(mut self, api_base: impl Into<String>, web_base: impl Into<String>) -> Self {
        self.api_base = api_base.into();
        self.web_base = web_base.into();
        self
    }

    pub fn usage_url(&self) -> String {
        format!("{}{USAGE_PATH}", self.api_base)
    }

    pub fn summary_url(&self) -> String {
        format!("{}{SUMMARY_PATH}", self.web_base)
    }

    fn detect_state_db(&self, path: &Path) -> Result<Option<DetectedAccount>, DetectionError> {
        if !path.exists() {
            return Ok(None);
        }
        let values = read_state_db(path)?;
        let Some(access) = values.access else { return Ok(None) };
        account_from_token(path, &access, values.email).map(Some)
    }

    fn detect_keychain(&self) -> Result<Option<DetectedAccount>, DetectionError> {
        let source = PathBuf::from(format!("macOS Keychain item {KEYCHAIN_SERVICE}"));
        let Some(token) = read_keychain(&source)? else {
            return Ok(None);
        };
        let email = self.cli_config.as_deref().and_then(cli_config_email);
        account_from_token(&source, &token, email).map(Some)
    }
}

fn detection_error(source: &Path, reason: impl Into<String>) -> DetectionError {
    DetectionError {
        provider: P,
        source: source.to_owned(),
        reason: reason.into(),
    }
}

struct StateValues {
    access: Option<String>,
    email: Option<String>,
}

/// Reads the login rows of Cursor's state database, read-only. Never writes it.
fn read_state_db(path: &Path) -> Result<StateValues, DetectionError> {
    use rusqlite::{OpenFlags, OptionalExtension};
    let conn = rusqlite::Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| detection_error(path, format!("cannot open the database: {e}")))?;
    let get = |key: &str| -> Result<Option<String>, DetectionError> {
        conn.query_row("SELECT value FROM ItemTable WHERE key = ?1", [key], |row| {
            row.get::<_, rusqlite::types::Value>(0)
        })
        .optional()
        .map_err(|e| detection_error(path, format!("cannot read {key}: {e}")))
        .map(|v| match v {
            Some(rusqlite::types::Value::Text(s)) => Some(s),
            Some(rusqlite::types::Value::Blob(b)) => String::from_utf8(b).ok(),
            _ => None,
        })
        .map(|v| {
            v.map(|s| s.trim().trim_matches('"').to_owned())
                .filter(|s| !s.is_empty())
        })
    };
    let access = get(DB_ACCESS_KEY)?;
    let email = get(DB_EMAIL_KEY)?;
    // Read so a schema change shows here, not as a silent missing plan; unused for now.
    let _ = get(DB_MEMBERSHIP_KEY)?;
    Ok(StateValues { access, email })
}

/// The Cursor CLI's access token from the macOS Keychain, through /usr/bin/security. None when
/// there is no such item. The first read may show the system access prompt.
fn read_keychain(source: &Path) -> Result<Option<String>, DetectionError> {
    let out = std::process::Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", KEYCHAIN_SERVICE, "-w"])
        .output()
        .map_err(|e| detection_error(source, format!("cannot run /usr/bin/security: {e}")))?;
    // Exit 44: the item does not exist.
    if out.status.code() == Some(44) {
        return Ok(None);
    }
    if !out.status.success() {
        return Err(detection_error(
            source,
            format!("security find-generic-password exited with {}", out.status),
        ));
    }
    let token = String::from_utf8(out.stdout).map_err(|_| detection_error(source, "the item is not UTF-8"))?;
    let token = token.trim();
    Ok((!token.is_empty()).then(|| token.to_owned()))
}

/// The login e-mail the Cursor CLI records in cli-config.json (authInfo.email), if any.
fn cli_config_email(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let doc: Value = serde_json::from_slice(&bytes).ok()?;
    doc.get("authInfo")?.get("email")?.as_str().map(str::to_owned)
}

/// The Cursor user id from a token's `sub` claim (`auth0|user_…` → `user_…`).
pub fn user_id(claims: &Value) -> Option<String> {
    let sub = claims.get("sub")?.as_str()?.trim();
    let id = sub.split('|').nth(1).unwrap_or(sub);
    (!id.is_empty()).then(|| id.to_owned())
}

/// A Detected Account from a Cursor access token found at `source`.
pub fn account_from_token(
    source: &Path,
    token: &str,
    email: Option<String>,
) -> Result<DetectedAccount, DetectionError> {
    let claims = jwt::claims(token).map_err(|e| detection_error(source, format!("access token: {e}")))?;
    let id = user_id(&claims).ok_or_else(|| detection_error(source, "access token has no sub claim"))?;
    let expires_at = claims.get("exp").and_then(Value::as_i64).map(UnixTime);
    Ok(DetectedAccount {
        provider: P,
        label: email.unwrap_or_else(|| id.clone()),
        provider_account_id: Some(id),
        source: source.to_owned(),
        access_token: Secret::new(token),
        expires_at,
    })
}

/// A number that Connect JSON may send as a string (int64) or as a number.
fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Percent used of a limit; None when the limit is not positive (no meter).
pub fn percent_of(used: f64, limit: f64) -> Option<f64> {
    (limit > 0.0 && used.is_finite() && limit.is_finite()).then(|| used / limit * 100.0)
}

/// The Window Reset (period end) and period length from a billing cycle in milliseconds. A
/// missing or non-increasing start leaves the length at one month.
pub fn billing_period(start_ms: Option<f64>, end_ms: Option<f64>) -> (Option<UnixTime>, u64) {
    let Some(end) = end_ms.filter(|e| e.is_finite()) else {
        return (None, MONTH_SECS);
    };
    let reset = UnixTime((end / 1000.0).floor() as i64);
    match start_ms.filter(|s| s.is_finite() && *s < end) {
        Some(start) => (Some(reset), ((end - start) / 1000.0).round() as u64),
        None => (Some(reset), MONTH_SECS),
    }
}

fn unexpected(url: &str, reason: String) -> ProviderError {
    ProviderError::UnexpectedResponse {
        provider: P,
        url: url.into(),
        reason,
    }
}

fn window(
    id: &str,
    label: &str,
    percent: f64,
    reset: Option<UnixTime>,
    secs: u64,
    url: &str,
) -> Result<UsageWindow, ProviderError> {
    Ok(UsageWindow {
        id: format!("cursor:{id}"),
        label: label.into(),
        percent_used: Percent::clamped(percent).map_err(|e| unexpected(url, format!("{id}: {e}")))?,
        resets_at: reset,
        duration_secs: Some(secs),
    })
}

/// What a GetCurrentPeriodUsage answer says.
#[derive(Debug, PartialEq)]
pub enum CurrentPeriod {
    Report(UsageReport),
    /// The plan usage carries no limit or total percent: read usage-summary instead.
    NeedsSummary,
}

/// Maps a DashboardService/GetCurrentPeriodUsage body. `url` names the request in errors.
pub fn map_current_period(body: &[u8], url: &str) -> Result<CurrentPeriod, ProviderError> {
    let doc: Value = serde_json::from_slice(body).map_err(|e| unexpected(url, format!("body is not JSON: {e}")))?;
    if !doc.is_object() {
        return Err(unexpected(url, format!("body is not a JSON object: {doc}")));
    }
    let plan = match doc.get("planUsage") {
        Some(p) if p.is_object() => p,
        Some(p) => return Err(unexpected(url, format!("planUsage is not an object: {p}"))),
        None if doc.get("enabled").and_then(Value::as_bool) == Some(false) => return Ok(CurrentPeriod::NeedsSummary),
        None => return Err(unexpected(url, "planUsage is missing".into())),
    };
    let (reset, secs) = billing_period(number(doc.get("billingCycleStart")), number(doc.get("billingCycleEnd")));
    if reset.is_none() {
        return Err(unexpected(url, "billingCycleEnd is missing or not a number".into()));
    }
    let limit = number(plan.get("limit"));
    let spent = number(plan.get("totalSpend")).or_else(|| Some(limit? - number(plan.get("remaining"))?));
    let total = number(plan.get("totalPercentUsed")).or_else(|| percent_of(spent?, limit?));
    let Some(total) = total else {
        return Ok(CurrentPeriod::NeedsSummary);
    };
    let mut windows = vec![window("total", "Total usage", total, reset, secs, url)?];
    if let Some(auto) = number(plan.get("autoPercentUsed")) {
        windows.push(window("auto", "Cursor models", auto, reset, secs, url)?);
    }
    if let Some(api) = number(plan.get("apiPercentUsed")) {
        windows.push(window("api", "Other models", api, reset, secs, url)?);
    }
    if let Some(spend) = doc.get("spendLimitUsage").filter(|v| v.is_object()) {
        let used = number(spend.get("individualUsed")).unwrap_or(0.0);
        if let Some(pct) = number(spend.get("individualLimit")).and_then(|l| percent_of(used, l)) {
            windows.push(window("on_demand", "On-demand", pct, reset, secs, url)?);
        }
    }
    Ok(CurrentPeriod::Report(UsageReport {
        reset_credits: None,
        subscription: None,
        balances: Vec::new(),
        windows,
    }))
}

fn iso_ms(v: Option<&Value>) -> Option<f64> {
    let s = v?.as_str()?;
    chrono_free_iso_to_unix(s).map(|secs| secs as f64 * 1000.0)
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fff]Z` (what usage-summary sends) to Unix seconds.
fn chrono_free_iso_to_unix(s: &str) -> Option<i64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let time = time.split('.').next()?;
    let mut t = time.split(':').map(|p| p.parse::<i64>().ok());
    let (h, min, sec) = (t.next()??, t.next()??, t.next()??);
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + min * 60 + sec)
}

/// Maps a cursor.com/api/usage-summary body (Enterprise and team seats).
pub fn map_summary(body: &[u8], url: &str) -> Result<UsageReport, ProviderError> {
    let doc: Value = serde_json::from_slice(body).map_err(|e| unexpected(url, format!("body is not JSON: {e}")))?;
    if !doc.is_object() {
        return Err(unexpected(url, format!("body is not a JSON object: {doc}")));
    }
    let (reset, secs) = billing_period(iso_ms(doc.get("billingCycleStart")), iso_ms(doc.get("billingCycleEnd")));
    if reset.is_none() {
        return Err(unexpected(url, "billingCycleEnd is missing or not an ISO time".into()));
    }
    let individual = doc
        .get("individualUsage")
        .filter(|v| v.is_object())
        .ok_or_else(|| unexpected(url, "individualUsage is missing".into()))?;
    let mut windows = Vec::new();
    if let Some(plan) = individual.get("plan").filter(|v| v.is_object()) {
        let total = number(plan.get("totalPercentUsed"))
            .or_else(|| percent_of(number(plan.get("used"))?, number(plan.get("limit"))?));
        if let Some(total) = total {
            windows.push(window("total", "Total usage", total, reset, secs, url)?);
        }
        if let Some(auto) = number(plan.get("autoPercentUsed")) {
            windows.push(window("auto", "Cursor models", auto, reset, secs, url)?);
        }
        if let Some(api) = number(plan.get("apiPercentUsed")) {
            windows.push(window("api", "Other models", api, reset, secs, url)?);
        }
    }
    if let Some(od) = individual.get("onDemand").filter(|v| v.is_object())
        && let Some(pct) = percent_of(
            number(od.get("used")).unwrap_or(0.0),
            number(od.get("limit")).unwrap_or(0.0),
        )
    {
        windows.push(window("on_demand", "On-demand", pct, reset, secs, url)?);
    }
    if windows.is_empty() {
        return Err(unexpected(
            url,
            "individualUsage has no plan percent, plan limit or on-demand limit".into(),
        ));
    }
    let subscription = doc
        .get("membershipType")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok(UsageReport {
        subscription,
        windows,
        balances: Vec::new(),
        reset_credits: None,
    })
}

impl Provider for CursorProvider {
    fn id(&self) -> ProviderId {
        P
    }

    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[SignInMethod::BrowserOAuth]
    }

    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError> {
        let mut found: Vec<DetectedAccount> = Vec::new();
        if let Some(db) = &self.state_db
            && let Some(a) = self.detect_state_db(db)?
        {
            found.push(a);
        }
        if self.keychain
            && let Some(a) = self.detect_keychain()?
            && !found.iter().any(|f| f.provider_account_id == a.provider_account_id)
        {
            found.push(a);
        }
        Ok(found)
    }

    fn read_usage(
        &self,
        account: &DetectedAccount,
        http: &dyn HttpTransport,
        now: UnixTime,
    ) -> Result<UsageReport, ProviderError> {
        if let Some(exp) = account.expires_at
            && exp <= now
        {
            return Err(ProviderError::LoginBroken {
                provider: P,
                reason: format!(
                    "the access token in {} expired at {}; sign in again in {}",
                    account.source.display(),
                    exp.0,
                    P.local_tool()
                ),
            });
        }
        let url = self.usage_url();
        let request = HttpRequest::post(&url, b"{}".to_vec())
            .header("Content-Type", "application/json")
            .header("Connect-Protocol-Version", "1")
            .header("User-Agent", "headroom")
            .bearer(account.access_token.clone());
        let body = send(http, &request)?;
        match map_current_period(&body, &url)? {
            CurrentPeriod::Report(r) => Ok(r),
            CurrentPeriod::NeedsSummary => {
                let url = self.summary_url();
                let user = account.provider_account_id.as_deref().ok_or_else(|| {
                    unexpected(&url, "the account has no Cursor user id for the session cookie".into())
                })?;
                let cookie = Secret::new(format!(
                    "WorkosCursorSessionToken={user}%3A%3A{}",
                    account.access_token.expose()
                ));
                let request = HttpRequest::get(&url)
                    .header("Accept", "application/json")
                    .header("User-Agent", "headroom")
                    .cookie(cookie);
                map_summary(&send(http, &request)?, &url)
            }
        }
    }
}

/// Cursor's public OAuth client id (the Cursor CLI's, as OpenUsage uses it for api2.cursor.sh/oauth/token).
pub const CLIENT_ID: &str = "KbZUR41cY7W6zRSdpSUJ7I7mLYBKOCmB";
const TOKEN_PATH: &str = "/oauth/token";

impl CursorProvider {
    pub fn token_url(&self) -> String {
        format!("{}{TOKEN_PATH}", self.api_base)
    }

    /// Refreshes the token record of an Account signed in inside Headroom. Never call it for a
    /// Detected Account (headroom_core::token_refresh only takes signed-in Accounts).
    pub fn refresh(&self, record: &TokenRecord, http: &dyn HttpTransport) -> Result<TokenRecord, String> {
        let refresh = record
            .refresh_token
            .as_ref()
            .ok_or("the stored Cursor token record has no refresh token")?;
        let url = self.token_url();
        let body = serde_json::json!({
            "grant_type": "refresh_token",
            "client_id": CLIENT_ID,
            "refresh_token": refresh.expose(),
        });
        let request = HttpRequest::post(&url, body.to_string())
            .header("Content-Type", "application/json")
            .header("User-Agent", "headroom");
        let response = http.send(&request).map_err(|e| e.to_string())?;
        if !(200..=299).contains(&response.status) {
            return Err(format!("POST {url} answered HTTP {}", response.status));
        }
        refreshed_record(&response.body, record).map_err(|e| format!("POST {url}: {e}"))
    }
}

/// The record after a refresh answer `{"access_token": …, "shouldLogout": …}`: a new access token
/// (expiry and user id from its claims); a refresh token the answer leaves out stays the previous one.
pub fn refreshed_record(body: &[u8], previous: &TokenRecord) -> Result<TokenRecord, String> {
    let doc: Value = serde_json::from_slice(body).map_err(|e| format!("body is not JSON: {e}"))?;
    if doc.get("shouldLogout").and_then(Value::as_bool) == Some(true) {
        return Err("Cursor ended the session (shouldLogout)".into());
    }
    let access = doc
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("access_token is missing or empty")?;
    let claims = jwt::claims(access).map_err(|e| format!("access_token: {e}"))?;
    Ok(TokenRecord {
        access_token: Secret::new(access),
        refresh_token: doc
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(Secret::new)
            .or_else(|| previous.refresh_token.clone()),
        expires_at: claims.get("exp").and_then(Value::as_i64).map(UnixTime),
        provider_account_id: user_id(&claims).or_else(|| previous.provider_account_id.clone()),
    })
}

/// Sends a request and returns a 2xx body; other answers become typed errors.
fn send(http: &dyn HttpTransport, request: &HttpRequest) -> Result<Vec<u8>, ProviderError> {
    let url = request.url.clone();
    let response = http.send(request).map_err(|e: TransportError| ProviderError::Network {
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

/// The cursor.com browser sign-in: open [`BrowserSignIn::login_url`], then call
/// [`BrowserSignIn::poll`] every 2 seconds for up to 5 minutes.
pub struct BrowserSignIn {
    uuid: String,
    verifier: Secret,
    challenge: String,
    api_base: String,
    web_base: String,
}

/// One poll of the sign-in.
#[derive(Debug)]
pub enum PollOutcome {
    /// The user has not finished in the browser yet.
    Pending,
    /// Signed in: the record to store under `cursor:<provider account id>`.
    Complete(TokenRecord),
    Failed(String),
}

impl BrowserSignIn {
    /// A new sign-in with a fresh PKCE verifier and request uuid from the OS random source.
    pub fn start() -> Result<Self, String> {
        use ring::rand::{SecureRandom, SystemRandom};
        let rng = SystemRandom::new();
        let mut verifier = [0u8; 32];
        let mut id = [0u8; 16];
        rng.fill(&mut verifier)
            .map_err(|_| "Cursor sign-in: the OS random source failed")?;
        rng.fill(&mut id)
            .map_err(|_| "Cursor sign-in: the OS random source failed")?;
        Ok(Self::from_parts(URL_SAFE_NO_PAD.encode(verifier), uuid_v4(id)))
    }

    /// A sign-in with a given verifier and uuid (tests).
    pub fn from_parts(verifier: String, uuid: String) -> Self {
        let challenge = URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()));
        Self {
            uuid,
            verifier: Secret::new(verifier),
            challenge,
            api_base: API_BASE.into(),
            web_base: WEB_BASE.into(),
        }
    }

    /// Points the sign-in at a local fake server. Test builds only.
    #[cfg(feature = "test-endpoints")]
    pub fn with_base_urls(mut self, api_base: impl Into<String>, web_base: impl Into<String>) -> Self {
        self.api_base = api_base.into();
        self.web_base = web_base.into();
        self
    }

    pub fn challenge(&self) -> &str {
        &self.challenge
    }

    /// The page the user opens in the browser.
    pub fn login_url(&self) -> String {
        format!(
            "{}{LOGIN_PATH}?challenge={}&uuid={}&mode=login&redirectTarget=cli",
            self.web_base, self.challenge, self.uuid
        )
    }

    /// Asks api2.cursor.sh/auth/poll whether the browser sign-in finished. The poll URL carries
    /// the PKCE verifier; it is never logged by Headroom.
    pub fn poll(&self, http: &dyn HttpTransport) -> PollOutcome {
        let url = format!(
            "{}{POLL_PATH}?uuid={}&verifier={}",
            self.api_base,
            self.uuid,
            self.verifier.expose()
        );
        let response = match http.send(&HttpRequest::get(url).header("Accept", "application/json")) {
            Ok(r) => r,
            Err(e) => return PollOutcome::Failed(format!("Cursor sign-in poll failed: {}", e.reason)),
        };
        match response.status {
            202 | 404 => PollOutcome::Pending,
            200..=299 => match token_record(&response.body) {
                Ok(r) => PollOutcome::Complete(r),
                Err(e) => PollOutcome::Failed(format!("Cursor sign-in poll answer: {e}")),
            },
            s => PollOutcome::Failed(format!("Cursor sign-in poll answered HTTP {s}")),
        }
    }
}

/// The record of a finished poll: `{"accessToken": …, "refreshToken": …}`.
pub fn token_record(body: &[u8]) -> Result<TokenRecord, String> {
    let doc: Value = serde_json::from_slice(body).map_err(|e| format!("body is not JSON: {e}"))?;
    let field = |k: &str| {
        doc.get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("{k} is missing or empty"))
    };
    let access = field("accessToken")?;
    let refresh = field("refreshToken")?;
    let claims = jwt::claims(access).map_err(|e| format!("accessToken: {e}"))?;
    Ok(TokenRecord {
        access_token: Secret::new(access),
        refresh_token: Some(Secret::new(refresh)),
        expires_at: claims.get("exp").and_then(Value::as_i64).map(UnixTime),
        provider_account_id: Some(user_id(&claims).ok_or("accessToken has no sub claim")?),
    })
}

fn uuid_v4(mut b: [u8; 16]) -> String {
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

//! The shared device-code sign-in flow (RFC 8628): start a device code, show the user code and the
//! verification link, then poll the token endpoint until the user approves, denies or the code
//! expires. Later Providers reuse it with their own endpoints and client id.

use std::fmt;

use headroom_core::{HttpRequest, HttpTransport, Secret, UnixTime};
use serde_json::Value;

/// RFC 8628 section 3.2: the poll interval when the server sends none.
pub const DEFAULT_INTERVAL_SECS: u64 = 5;
/// RFC 8628 section 3.5: a `slow_down` answer adds 5 seconds to the interval.
pub const SLOW_DOWN_STEP_SECS: u64 = 5;

/// One Provider's device-code endpoints and public client.
#[derive(Clone, Debug)]
pub struct DeviceClient {
    pub start_url: String,
    pub token_url: String,
    pub client_id: String,
    pub scope: Option<String>,
    /// Extra form fields on the start request (OpenCode: `supports_org_scope=true`).
    pub start_fields: Vec<(String, String)>,
    /// Extra headers on both requests (some servers answer JSON only with `Accept: application/json`).
    pub headers: Vec<(String, String)>,
}

/// What the user needs to approve the sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCode {
    pub user_code: String,
    /// The page where the user enters `user_code`.
    pub verification_uri: String,
    /// The page with the code filled in, where the server sends one.
    pub verification_uri_complete: Option<String>,
}

impl DeviceCode {
    /// The link to open: the one with the code filled in when present.
    pub fn link(&self) -> &str {
        self.verification_uri_complete
            .as_deref()
            .unwrap_or(&self.verification_uri)
    }
}

/// The token endpoint's answer once the user approved.
#[derive(Clone, Debug)]
pub struct DeviceToken {
    pub access_token: Secret,
    pub refresh_token: Option<Secret>,
    /// Seconds until the access token expires, where the server says.
    pub expires_in: Option<u64>,
    /// The workspace the token is scoped to, where the server picks one (OpenCode Console's `org_id`).
    pub org_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceFlowError {
    /// The device code expired before the user approved it. Nothing was signed in.
    Expired,
    /// The user denied the sign-in.
    Denied,
    /// A request got no HTTP answer.
    Network { url: String, reason: String },
    /// An answer did not match RFC 8628.
    Unexpected { url: String, reason: String },
}

impl fmt::Display for DeviceFlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeviceFlowError::Expired => f.write_str("the sign-in code expired before it was approved; start again"),
            DeviceFlowError::Denied => f.write_str("the sign-in was denied"),
            DeviceFlowError::Network { url, reason } => write!(f, "POST {url} failed: {reason}"),
            DeviceFlowError::Unexpected { url, reason } => write!(f, "unexpected answer from {url}: {reason}"),
        }
    }
}

impl std::error::Error for DeviceFlowError {}

/// Wall clock and sleep, injected so tests run the flow in simulated time.
pub trait Clock {
    fn now(&self) -> UnixTime;
    /// Returns at or after `t`.
    fn sleep_until(&self, t: UnixTime);
}

/// The real clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> UnixTime {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        UnixTime(secs)
    }

    fn sleep_until(&self, t: UnixTime) {
        let wait = t.0 - self.now().0;
        if wait > 0 {
            std::thread::sleep(std::time::Duration::from_secs(wait as u64));
        }
    }
}

/// The polling schedule: when the next poll may go out and when the code expires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PollSchedule {
    interval_secs: u64,
    next_poll_at: i64,
    expires_at: i64,
}

impl PollSchedule {
    /// A schedule for a code issued at `now`. A missing or zero interval is RFC 8628's 5 seconds.
    pub fn new(now: UnixTime, interval_secs: Option<u64>, expires_in_secs: u64) -> Self {
        let interval_secs = interval_secs.filter(|i| *i > 0).unwrap_or(DEFAULT_INTERVAL_SECS);
        Self {
            interval_secs,
            next_poll_at: now.0.saturating_add(interval_secs as i64),
            expires_at: now.0.saturating_add(expires_in_secs.min(i64::MAX as u64) as i64),
        }
    }

    pub fn interval_secs(&self) -> u64 {
        self.interval_secs
    }

    pub fn expires_at(&self) -> UnixTime {
        UnixTime(self.expires_at)
    }

    /// When the next poll may go out, or None once that time is at or past expiry.
    pub fn next_poll(&self) -> Option<UnixTime> {
        (self.next_poll_at < self.expires_at).then_some(UnixTime(self.next_poll_at))
    }

    /// `authorization_pending` at `now`: wait one interval.
    pub fn pending(&mut self, now: UnixTime) {
        self.next_poll_at = now.0.saturating_add(self.interval_secs as i64);
    }

    /// `slow_down` at `now`: the interval grows by 5 seconds, or to the server's new interval when
    /// that is larger; then wait one interval.
    pub fn slow_down(&mut self, now: UnixTime, server_interval: Option<u64>) {
        let stepped = self.interval_secs.saturating_add(SLOW_DOWN_STEP_SECS);
        self.interval_secs = stepped.max(server_interval.unwrap_or(0));
        self.pending(now);
    }
}

/// One answer of the token endpoint.
#[derive(Clone, Debug)]
pub enum PollAnswer {
    Token(DeviceToken),
    Pending,
    SlowDown { interval: Option<u64> },
    Expired,
    Denied,
}

fn unexpected(url: &str, reason: impl Into<String>) -> DeviceFlowError {
    DeviceFlowError::Unexpected {
        url: url.into(),
        reason: reason.into(),
    }
}

fn post(
    http: &dyn HttpTransport,
    client: &DeviceClient,
    url: &str,
    fields: &[(&str, &str)],
) -> Result<Value, DeviceFlowError> {
    let mut request = HttpRequest::post_form(url, fields).header("Accept", "application/json");
    for (k, v) in &client.headers {
        request = request.header(k, v);
    }
    let response = http.send(&request).map_err(|e| DeviceFlowError::Network {
        url: url.into(),
        reason: e.reason,
    })?;
    let body: Value = serde_json::from_slice(&response.body)
        .map_err(|e| unexpected(url, format!("HTTP {}, body is not JSON: {e}", response.status)))?;
    if !body.is_object() {
        return Err(unexpected(
            url,
            format!("HTTP {}, body is not a JSON object", response.status),
        ));
    }
    Ok(body)
}

fn text(body: &Value, key: &str) -> Option<String> {
    body.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Parses a token endpoint answer (RFC 8628 section 3.5; GitHub answers errors with HTTP 200).
pub fn parse_poll_answer(body: &Value, url: &str) -> Result<PollAnswer, DeviceFlowError> {
    if let Some(token) = body.get("access_token").and_then(Value::as_str) {
        return Ok(PollAnswer::Token(DeviceToken {
            access_token: Secret::new(token),
            refresh_token: body.get("refresh_token").and_then(Value::as_str).map(Secret::new),
            expires_in: body.get("expires_in").and_then(Value::as_u64),
            org_id: text(body, "org_id"),
        }));
    }
    match body.get("error").and_then(Value::as_str) {
        Some("authorization_pending") => Ok(PollAnswer::Pending),
        Some("slow_down") => Ok(PollAnswer::SlowDown {
            interval: body.get("interval").and_then(Value::as_u64),
        }),
        Some("expired_token") => Ok(PollAnswer::Expired),
        Some("access_denied") => Ok(PollAnswer::Denied),
        Some(other) => Err(unexpected(url, format!("error \"{other}\""))),
        None => Err(unexpected(url, "neither access_token nor error")),
    }
}

/// Runs the whole flow: starts a code, hands it to `show` (which shows it and opens the link),
/// then polls on the server's schedule until approval, denial or expiry.
pub fn sign_in(
    http: &dyn HttpTransport,
    clock: &dyn Clock,
    client: &DeviceClient,
    show: &mut dyn FnMut(&DeviceCode),
) -> Result<DeviceToken, DeviceFlowError> {
    let mut start_fields = vec![("client_id", client.client_id.as_str())];
    if let Some(scope) = &client.scope {
        start_fields.push(("scope", scope.as_str()));
    }
    for (k, v) in &client.start_fields {
        start_fields.push((k.as_str(), v.as_str()));
    }
    let url = client.start_url.as_str();
    let started = post(http, client, url, &start_fields)?;
    let field = |key: &str| text(&started, key).ok_or_else(|| unexpected(url, format!("{key} is missing or not text")));
    let device_code = Secret::new(field("device_code")?);
    let code = DeviceCode {
        user_code: field("user_code")?,
        verification_uri: text(&started, "verification_uri")
            .or_else(|| text(&started, "verification_url"))
            .ok_or_else(|| unexpected(url, "verification_uri is missing or not text"))?,
        verification_uri_complete: text(&started, "verification_uri_complete"),
    };
    let expires_in = started
        .get("expires_in")
        .and_then(Value::as_u64)
        .ok_or_else(|| unexpected(url, "expires_in is missing or not a whole number"))?;
    let interval = started.get("interval").and_then(Value::as_u64);
    let mut schedule = PollSchedule::new(clock.now(), interval, expires_in);
    show(&code);
    let token_url = client.token_url.as_str();
    while let Some(at) = schedule.next_poll() {
        clock.sleep_until(at);
        let answer = post(
            http,
            client,
            token_url,
            &[
                ("client_id", client.client_id.as_str()),
                ("device_code", device_code.expose()),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ],
        )?;
        match parse_poll_answer(&answer, token_url)? {
            PollAnswer::Token(token) => return Ok(token),
            PollAnswer::Pending => schedule.pending(clock.now()),
            PollAnswer::SlowDown { interval } => schedule.slow_down(clock.now(), interval),
            PollAnswer::Expired => return Err(DeviceFlowError::Expired),
            PollAnswer::Denied => return Err(DeviceFlowError::Denied),
        }
    }
    Err(DeviceFlowError::Expired)
}

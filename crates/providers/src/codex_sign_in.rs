//! Codex / ChatGPT sign-in inside Headroom (ticket #12): browser OAuth at auth.openai.com through
//! the shared flow in [`crate::oauth`], with OpenAI's device-code flow as the fallback when the
//! loopback port 1455 cannot be bound. Endpoints, client id and fields follow the Codex CLI as
//! OpenUsage 98d8243 uses them (Sources/OpenUsage/Services/BrowserProviderLogins.swift,
//! Providers/Codex/CodexUsageClient.swift).
//!
//! OpenAI's device flow is not RFC 8628: the start and poll requests are JSON, a pending poll is
//! HTTP 403/404, and an approved poll returns an authorization code plus the PKCE verifier, which
//! is then exchanged at the OAuth token endpoint. It reuses the shared [`PollSchedule`],
//! [`Clock`] and [`DeviceCode`] of [`crate::device_code`].

use headroom_core::{HttpRequest, HttpTransport, Secret, TokenRecord, UnixTime};
use serde_json::{Value, json};

use crate::device_code::{Clock, DeviceCode, PollSchedule};
use crate::jwt;
use crate::oauth::{self, OAuthClient, TokenBody};

/// The Codex CLI's public client id.
pub const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
/// The only loopback port OpenAI accepts in this client's redirect URI.
pub const LOOPBACK_PORT: u16 = 1455;
/// The redirect URI of a device-flow code exchange.
pub const DEVICE_REDIRECT_URI: &str = "https://auth.openai.com/deviceauth/callback";
/// OpenUsage and the Codex CLI give a device code 15 minutes.
pub const DEVICE_EXPIRES_SECS: u64 = 900;

const AUTH_CLAIM: &str = "https://api.openai.com/auth";
const PROFILE_CLAIM: &str = "https://api.openai.com/profile";

/// The Codex CLI's OAuth client at auth.openai.com.
pub fn codex_client() -> OAuthClient {
    OAuthClient {
        authorize_url: "https://auth.openai.com/oauth/authorize".into(),
        token_url: "https://auth.openai.com/oauth/token".into(),
        client_id: CLIENT_ID,
        scopes: &["openid", "profile", "email", "offline_access"],
        redirect_path: "/auth/callback",
        port: LOOPBACK_PORT,
        extra_params: &[
            ("id_token_add_organizations", "true"),
            ("codex_cli_simplified_flow", "true"),
            ("originator", "codex_cli_rs"),
        ],
        body: TokenBody::Form,
        exchange_sends_state: false,
    }
}

/// OpenAI's device-code endpoints.
#[derive(Clone, Debug)]
pub struct DeviceEndpoints {
    pub usercode_url: String,
    pub token_url: String,
    /// The page where the user enters the code.
    pub verification_uri: String,
}

impl Default for DeviceEndpoints {
    fn default() -> Self {
        Self {
            usercode_url: "https://auth.openai.com/api/accounts/deviceauth/usercode".into(),
            token_url: "https://auth.openai.com/api/accounts/deviceauth/token".into(),
            verification_uri: "https://auth.openai.com/codex/device".into(),
        }
    }
}

/// A finished Codex sign-in: the token record to store and the Account's identity.
#[derive(Clone, Debug)]
pub struct CodexLogin {
    pub record: TokenRecord,
    /// The ChatGPT account id (`chatgpt_account_id`), the Provider account id. The Codex CLI's
    /// auth.json stores the same value as `tokens.account_id`, so a Detected Account of the same
    /// login gets the same Account id.
    pub account_id: String,
    /// The e-mail, else "ChatGPT account".
    pub label: String,
}

/// Reads the identity and expiry from the access token's claims: `chatgpt_account_id` under
/// `https://api.openai.com/auth`, the e-mail under `https://api.openai.com/profile`, `exp`.
pub fn identify(mut record: TokenRecord) -> Result<CodexLogin, String> {
    let claims =
        jwt::claims(record.access_token.expose()).map_err(|e| format!("Codex sign-in: the access token: {e}"))?;
    let account_id = claims
        .pointer(&format!("/{}/chatgpt_account_id", AUTH_CLAIM.replace('/', "~1")))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("Codex sign-in: the access token carries no chatgpt_account_id")?
        .to_owned();
    let label = claims
        .pointer(&format!("/{}/email", PROFILE_CLAIM.replace('/', "~1")))
        .or_else(|| claims.get("email"))
        .and_then(Value::as_str)
        .unwrap_or("ChatGPT account")
        .to_owned();
    if let Some(exp) = claims.get("exp").and_then(Value::as_i64) {
        record.expires_at = Some(UnixTime(exp));
    }
    record.provider_account_id = Some(account_id.clone());
    Ok(CodexLogin {
        record,
        account_id,
        label,
    })
}

/// Refreshes a signed-in Codex Account's token record (form body, as the Codex CLI does). OpenAI
/// rotates refresh tokens: the caller must store the result before any other refresh starts.
pub fn refresh(
    client: &OAuthClient,
    record: &TokenRecord,
    http: &dyn HttpTransport,
    now: UnixTime,
) -> Result<TokenRecord, String> {
    // The refreshed record keeps the previous account id; the access token's claims, when it
    // has them, give the expiry (as OpenUsage reads it).
    let fresh = oauth::refresh(client, record, http, now)?;
    Ok(identify(fresh.clone()).map(|l| l.record).unwrap_or(fresh))
}

fn post_json(http: &dyn HttpTransport, url: &str, body: Value) -> Result<(u16, Value), String> {
    let request = HttpRequest::post(url, body.to_string())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json");
    let response = http
        .send(&request)
        .map_err(|e| format!("POST {url} failed: {}", e.reason))?;
    let doc = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
    Ok((response.status, doc))
}

/// A whole number of seconds that OpenAI sends as a number or a string.
fn seconds(v: Option<&Value>) -> Option<u64> {
    let v = v?;
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// The device-code fallback: shows the code through `show`, polls until the user approves,
/// then exchanges the returned authorization code at `client`'s token endpoint.
pub fn device_sign_in(
    http: &dyn HttpTransport,
    clock: &dyn Clock,
    client: &OAuthClient,
    endpoints: &DeviceEndpoints,
    show: &mut dyn FnMut(&DeviceCode),
) -> Result<TokenRecord, String> {
    let url = endpoints.usercode_url.as_str();
    let (status, started) = post_json(http, url, json!({ "client_id": client.client_id }))?;
    if !(200..=299).contains(&status) {
        return Err(format!("POST {url} answered HTTP {status}"));
    }
    let text = |key: &str| {
        started
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("POST {url}: {key} is missing or not text"))
    };
    let device_auth_id = text("device_auth_id")?;
    let user_code = text("user_code").or_else(|_| text("usercode"))?;
    let mut schedule = PollSchedule::new(
        clock.now(),
        seconds(started.get("interval")),
        seconds(started.get("expires_in")).unwrap_or(DEVICE_EXPIRES_SECS),
    );
    show(&DeviceCode {
        user_code: user_code.clone(),
        verification_uri: endpoints.verification_uri.clone(),
        verification_uri_complete: None,
    });
    let token_url = endpoints.token_url.as_str();
    while let Some(at) = schedule.next_poll() {
        clock.sleep_until(at);
        let (status, answer) = post_json(
            http,
            token_url,
            json!({ "device_auth_id": device_auth_id, "user_code": user_code }),
        )?;
        if (200..=299).contains(&status) {
            let field = |key: &str| {
                answer
                    .get(key)
                    .and_then(Value::as_str)
                    .map(Secret::new)
                    .ok_or_else(|| format!("POST {token_url}: {key} is missing or not text"))
            };
            let code = field("authorization_code")?;
            let verifier = field("code_verifier")?;
            return oauth::exchange_code(client, &code, &verifier, DEVICE_REDIRECT_URI, None, http, clock.now());
        }
        let error = answer
            .get("error")
            .and_then(|e| e.as_str().or_else(|| e.get("code").and_then(Value::as_str)))
            .unwrap_or("");
        match (status, error) {
            (403 | 404, _) | (_, "deviceauth_authorization_pending" | "authorization_pending") => {
                schedule.pending(clock.now())
            }
            (_, "slow_down") => schedule.slow_down(clock.now(), seconds(answer.get("interval"))),
            (_, "expired_token") => break,
            (_, "access_denied") => return Err("the sign-in was denied".into()),
            _ => return Err(format!("POST {token_url} answered HTTP {status} {error}")),
        }
    }
    Err("the sign-in code expired before it was approved; start again".into())
}

//! The shared browser OAuth flow (spec, "Account Sources"): authorization code with PKCE (S256)
//! and a loopback redirect on 127.0.0.1, then code exchange and refresh at the Provider's token
//! endpoint. Only Accounts signed in inside Headroom use it; Detected Accounts never do.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use headroom_core::{HttpRequest, HttpTransport, Secret, TokenRecord, UnixTime};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};

/// One Provider's public OAuth client (the vendor CLI's client id, as OpenUsage uses).
#[derive(Clone, Debug)]
pub struct OAuthClient {
    pub authorize_url: String,
    pub token_url: String,
    pub client_id: &'static str,
    pub scopes: &'static [&'static str],
    /// Path of the loopback redirect, such as `/callback`.
    pub redirect_path: &'static str,
    /// Loopback port; 0 takes any free port. A client registered with one fixed redirect URI
    /// (Codex: 1455) must use that port, and `PendingSignIn::start` fails when it is taken.
    pub port: u16,
    /// Extra query parameters on the authorize URL.
    pub extra_params: &'static [(&'static str, &'static str)],
    /// How the token endpoint takes its fields.
    pub body: TokenBody,
    /// Whether the code exchange also sends the `state` (Claude's token endpoint asks for it).
    pub exchange_sends_state: bool,
}

/// The encoding of token endpoint requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenBody {
    /// A JSON object of strings.
    Json,
    /// `application/x-www-form-urlencoded`.
    Form,
}

/// Claude Code's public client (claude.ai subscription login).
pub fn claude_client() -> OAuthClient {
    OAuthClient {
        authorize_url: "https://claude.ai/oauth/authorize".into(),
        token_url: "https://platform.claude.com/v1/oauth/token".into(),
        client_id: "9d1c250a-e61b-44d9-88ed-5944d1962f5e",
        scopes: &["user:profile", "user:inference"],
        redirect_path: "/callback",
        port: 0,
        extra_params: &[("code", "true")],
        body: TokenBody::Json,
        exchange_sends_state: true,
    }
}

/// The S256 challenge of a PKCE verifier (RFC 7636 §4.2): BASE64URL(SHA256(verifier)), no padding.
pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()))
}

/// A random URL-safe string from `bytes` random bytes (43 characters for 32 bytes).
pub fn random_token(bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "the system random source failed".to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

/// Percent-encodes everything outside RFC 3986 unreserved characters.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match std::str::from_utf8(&bytes[i + 1..i + 3])
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The loopback redirect listener on 127.0.0.1 with the state it expects back.
pub struct Loopback {
    listener: TcpListener,
    redirect_uri: String,
    path: &'static str,
    state: String,
}

impl Loopback {
    /// Binds `port` (0: any free port) on 127.0.0.1 and makes a fresh state. `uri_host` is the
    /// host written into the redirect URI (`localhost` or `127.0.0.1`, whichever the Provider
    /// accepts); `path` its path.
    pub fn bind(uri_host: &str, port: u16, path: &'static str) -> Result<Self, String> {
        let listener =
            TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("cannot bind 127.0.0.1:{port}: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        Ok(Self {
            listener,
            redirect_uri: format!("http://{uri_host}:{port}{path}"),
            path,
            state: random_token(32)?,
        })
    }

    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// The state the redirect must carry back.
    pub fn state(&self) -> &str {
        &self.state
    }

    /// Waits for the browser's redirect and returns the authorization code. A redirect with a
    /// wrong state or an `error` parameter fails the sign-in.
    pub fn wait_for_code(&self, timeout: Duration) -> Result<Secret, String> {
        let deadline = Instant::now() + timeout;
        self.listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(result) = self.handle(stream) {
                        return result;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(format!("no sign-in redirect within {}s", timeout.as_secs()));
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(format!("loopback accept failed: {e}")),
            }
        }
    }

    /// None for a request that is not the redirect (a favicon), so the wait goes on.
    fn handle(&self, mut stream: TcpStream) -> Option<Result<Secret, String>> {
        stream.set_nonblocking(false).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).ok()?;
        let target = line.split_whitespace().nth(1)?.to_string();
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        if path != self.path {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return None;
        }
        let param = |name: &str| {
            query
                .split('&')
                .filter_map(|kv| kv.split_once('='))
                .find(|(k, _)| *k == name)
                .map(|(_, v)| url_decode(v))
        };
        let result = match (param("error"), param("state"), param("code")) {
            (Some(err), _, _) => Err(format!("the Provider refused the sign-in: {err}")),
            (None, Some(state), Some(code)) if state == self.state => Ok(Secret::new(code)),
            (None, Some(_), Some(_)) => Err("the sign-in redirect carried a wrong state".to_string()),
            _ => Err("the sign-in redirect carried no code".to_string()),
        };
        let text = match &result {
            Ok(_) => "Signed in. You can close this tab and return to Headroom.",
            Err(_) => "Sign-in failed. Return to Headroom and try again.",
        };
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
        Some(result)
    }
}

/// One sign-in attempt: the PKCE verifier and the loopback listener with its state.
pub struct PendingSignIn {
    client: OAuthClient,
    verifier: Secret,
    loopback: Loopback,
}

impl PendingSignIn {
    /// Binds a loopback port on 127.0.0.1 and makes a fresh verifier and state.
    pub fn start(client: OAuthClient) -> Result<Self, String> {
        let loopback = Loopback::bind("localhost", client.port, client.redirect_path)?;
        Ok(Self {
            client,
            verifier: Secret::new(random_token(32)?),
            loopback,
        })
    }

    pub fn redirect_uri(&self) -> &str {
        self.loopback.redirect_uri()
    }

    /// The URL to open in the browser.
    pub fn authorize_url(&self) -> String {
        let mut url = format!(
            "{}?client_id={}&response_type=code&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}",
            self.client.authorize_url,
            url_encode(self.client.client_id),
            url_encode(self.loopback.redirect_uri()),
            url_encode(&self.client.scopes.join(" ")),
            pkce_challenge(self.verifier.expose()),
            url_encode(self.loopback.state()),
        );
        for (k, v) in self.client.extra_params {
            url.push_str(&format!("&{}={}", url_encode(k), url_encode(v)));
        }
        url
    }

    /// Waits for the browser's redirect and returns the authorization code.
    pub fn wait_for_code(&self, timeout: Duration) -> Result<Secret, String> {
        self.loopback.wait_for_code(timeout)
    }

    /// Exchanges the code for a token record at the client's token endpoint.
    pub fn exchange(&self, code: &Secret, http: &dyn HttpTransport, now: UnixTime) -> Result<TokenRecord, String> {
        let state = self.client.exchange_sends_state.then_some(self.loopback.state());
        let uri = self.loopback.redirect_uri();
        exchange_code(&self.client, code, &self.verifier, uri, state, http, now)
    }
}

/// Exchanges an authorization code (from the loopback redirect or a device flow) for a token
/// record at the client's token endpoint.
pub fn exchange_code(
    client: &OAuthClient,
    code: &Secret,
    verifier: &Secret,
    redirect_uri: &str,
    state: Option<&str>,
    http: &dyn HttpTransport,
    now: UnixTime,
) -> Result<TokenRecord, String> {
    let mut fields = vec![
        ("grant_type", "authorization_code"),
        ("code", code.expose()),
        ("redirect_uri", redirect_uri),
        ("client_id", client.client_id),
        ("code_verifier", verifier.expose()),
    ];
    if let Some(state) = state {
        fields.push(("state", state));
    }
    token_request(client, &fields, http, now, None)
}

/// Refreshes a signed-in Account's token record. Never call it for a Detected Account.
pub fn refresh(
    client: &OAuthClient,
    record: &TokenRecord,
    http: &dyn HttpTransport,
    now: UnixTime,
) -> Result<TokenRecord, String> {
    let refresh = record
        .refresh_token
        .as_ref()
        .ok_or("the stored token record has no refresh token")?;
    let fields = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh.expose()),
        ("client_id", client.client_id),
    ];
    token_request(client, &fields, http, now, Some(record))
}

fn token_request(
    client: &OAuthClient,
    fields: &[(&str, &str)],
    http: &dyn HttpTransport,
    now: UnixTime,
    previous: Option<&TokenRecord>,
) -> Result<TokenRecord, String> {
    let url = &client.token_url;
    let request = match client.body {
        TokenBody::Json => {
            let body: serde_json::Map<String, Value> =
                fields.iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect();
            HttpRequest::post(url, Value::Object(body).to_string()).header("Content-Type", "application/json")
        }
        TokenBody::Form => HttpRequest::post_form(url, fields),
    }
    .header("Accept", "application/json");
    let response = http.send(&request).map_err(|e| e.to_string())?;
    if !(200..=299).contains(&response.status) {
        return Err(format!("POST {url} answered HTTP {}", response.status));
    }
    map_token_response(&response.body, now, previous).map_err(|e| format!("POST {url}: {e}"))
}

/// Maps a token endpoint answer to the record to store. A refresh answer without a new refresh
/// token keeps the previous one; the account id comes from `account.uuid` when sent.
pub fn map_token_response(body: &[u8], now: UnixTime, previous: Option<&TokenRecord>) -> Result<TokenRecord, String> {
    let doc: Value = serde_json::from_slice(body).map_err(|_| "token response is not JSON".to_string())?;
    let access = doc
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or("token response has no access_token")?;
    let expires_at = doc
        .get("expires_in")
        .and_then(Value::as_i64)
        .map(|s| UnixTime(now.0.saturating_add(s)));
    let refresh_token = doc
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(Secret::new)
        .or_else(|| previous.and_then(|p| p.refresh_token.clone()));
    let provider_account_id = doc
        .pointer("/account/uuid")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| previous.and_then(|p| p.provider_account_id.clone()));
    Ok(TokenRecord {
        access_token: Secret::new(access),
        refresh_token,
        expires_at,
        provider_account_id,
    })
}

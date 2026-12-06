//! The injected HTTP transport (spec, "Provider trait").
//!
//! Provider modules build requests and hand them to a transport. The app uses a direct HTTPS
//! transport; tests use [`RecordedTransport`], which serves recorded responses and logs every
//! request so a test can prove which endpoints were (and were not) called.

use std::fmt;
use std::sync::Mutex;

use crate::secret::Secret;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// A request a Provider module wants sent. The bearer token stays a [`Secret`]; Debug shows the
/// body's length only (a token request body carries a refresh token or a code).
#[derive(Clone)]
pub struct HttpRequest {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub bearer: Option<Secret>,
    /// A `Cookie` header value that carries a credential; kept a [`Secret`] like the bearer.
    pub cookie: Option<Secret>,
    pub body: Option<Vec<u8>>,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: Method::Get,
            url: url.into(),
            headers: Vec::new(),
            bearer: None,
            cookie: None,
            body: None,
        }
    }

    pub fn post(url: impl Into<String>, body: impl Into<Vec<u8>>) -> Self {
        Self {
            method: Method::Post,
            body: Some(body.into()),
            ..Self::get(url)
        }
    }

    /// A POST with `fields` as an `application/x-www-form-urlencoded` body.
    pub fn post_form(url: impl Into<String>, fields: &[(&str, &str)]) -> Self {
        let body = fields
            .iter()
            .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        Self::post(url, body).header("Content-Type", "application/x-www-form-urlencoded")
    }

    pub fn cookie(mut self, cookie: Secret) -> Self {
        self.cookie = Some(cookie);
        self
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn bearer(mut self, token: Secret) -> Self {
        self.bearer = Some(token);
        self
    }
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &self.headers)
            .field("bearer", &self.bearer)
            .field("cookie", &self.cookie)
            .field("body", &self.body.as_ref().map(|b| Redacted(b.len())))
            .finish()
    }
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .field("body", &Redacted(self.body.len()))
            .finish()
    }
}

/// A body in Debug output: its length, never its bytes.
struct Redacted(usize);

impl fmt::Debug for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes, redacted>", self.0)
    }
}

/// Percent-encodes a form field: unreserved bytes stay, every other byte becomes `%XX`.
fn form_encode(s: &str) -> String {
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

/// An HTTP answer. Debug shows the body's length only (a token response carries tokens).
#[derive(Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn json(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.into(),
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers.iter().find(|(k, _)| *k == name).map(|(_, v)| v.as_str())
    }
}

/// The request never got an HTTP answer (DNS, TLS, connection, timeout).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportError {
    pub url: String,
    pub reason: String,
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "request to {} failed: {}", self.url, self.reason)
    }
}

impl std::error::Error for TransportError {}

pub trait HttpTransport: Send + Sync {
    /// Sends the request and returns any HTTP answer, whatever its status.
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError>;
}

/// Test transport: answers each request from a list of (URL, response) pairs and logs every
/// request URL. A URL with no recorded response gets a [`TransportError`].
#[derive(Default)]
pub struct RecordedTransport {
    responses: Vec<(String, HttpResponse)>,
    log: Mutex<Vec<String>>,
}

impl RecordedTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn respond(mut self, url: impl Into<String>, response: HttpResponse) -> Self {
        self.responses.push((url.into(), response));
        self
    }

    /// Every URL sent so far, in order.
    pub fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl HttpTransport for RecordedTransport {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(request.url.clone());
        self.responses
            .iter()
            .find(|(url, _)| *url == request.url)
            .map(|(_, r)| r.clone())
            .ok_or_else(|| TransportError {
                url: request.url.clone(),
                reason: "no recorded response".into(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Requirement (ticket: secrets never print): a token request body or a token response body
    // does not show in Debug output, as a log line or a failed assertion would print it.
    #[test]
    fn debug_never_prints_bodies() {
        let req = HttpRequest::post_form("https://example.test/token", &[("refresh_token", "rt-SECRET-1")]);
        let res = HttpResponse::json(200, r#"{"access_token":"at-SECRET-2"}"#);
        let out = format!("{req:?} {res:?}");
        // Neither as text nor as the byte list a derived Debug of Vec<u8> prints.
        let bytes = |s: &str| format!("{:?}", s.as_bytes()).trim_matches(['[', ']']).to_owned();
        assert!(!out.contains("SECRET"), "{out}");
        assert!(
            !out.contains(&bytes("SECRET-1")) && !out.contains(&bytes("SECRET-2")),
            "{out}"
        );
        assert!(out.contains("https://example.test/token"));
    }
}

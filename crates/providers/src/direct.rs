//! Direct HTTPS transport: ureq with rustls, no OpenSSL.

use std::time::Duration;

use headroom_core::http::Method;
use headroom_core::{HttpRequest, HttpResponse, HttpTransport, TransportError};

pub struct DirectTransport {
    agent: ureq::Agent,
    /// The largest body read; ureq's default is 10 MB.
    max_body: u64,
}

impl DirectTransport {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        Self {
            agent,
            max_body: 10 * 1024 * 1024,
        }
    }

    /// For the update check (ADR 0005): redirects are not followed, the updater follows them itself after it has
    /// checked each target's host.
    pub fn for_update_checks() -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        Self {
            agent,
            max_body: 10 * 1024 * 1024,
        }
    }

    /// For update downloads (ADR 0005): a 10-minute timeout, bodies up to 512 MB, redirects not followed (the
    /// updater checks each target's host first).
    pub fn for_downloads() -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(600)))
            .build()
            .into();
        Self {
            agent,
            max_body: 512 * 1024 * 1024,
        }
    }
}

impl Default for DirectTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpTransport for DirectTransport {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let fail = |reason: String| TransportError {
            url: request.url.clone(),
            reason,
        };
        let mut builder = match request.method {
            Method::Get => ureq::http::Request::get(&request.url),
            Method::Post => ureq::http::Request::post(&request.url),
        };
        for (name, value) in &request.headers {
            builder = builder.header(name, value);
        }
        if let Some(token) = &request.bearer {
            builder = builder.header("Authorization", format!("Bearer {}", token.expose()));
        }
        if let Some(cookie) = &request.cookie {
            builder = builder.header("Cookie", cookie.expose());
        }
        let mut response = match &request.body {
            Some(body) => {
                let req = builder.body(body.clone()).map_err(|e| fail(e.to_string()))?;
                self.agent.run(req)
            }
            None => {
                let req = builder.body(()).map_err(|e| fail(e.to_string()))?;
                self.agent.run(req)
            }
        }
        .map_err(|e| fail(e.to_string()))?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str().to_ascii_lowercase(),
                    v.to_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let body = response
            .body_mut()
            .with_config()
            .limit(self.max_body)
            .read_to_vec()
            .map_err(|e| fail(e.to_string()))?;
        Ok(HttpResponse { status, headers, body })
    }
}

//! What the API-key Providers share: one authenticated GET or POST, its status mapping, and
//! small JSON readers whose errors name the field.

use headroom_core::http::Method;
use headroom_core::{HttpRequest, HttpResponse, HttpTransport, ProviderError, ProviderId, Secret};
use serde_json::Value;

/// Sends one request with `key` as the bearer token; any HTTP answer is Ok.
pub fn fetch(
    provider: ProviderId,
    http: &dyn HttpTransport,
    method: Method,
    url: &str,
    key: &Secret,
) -> Result<HttpResponse, ProviderError> {
    let mut request = HttpRequest::get(url)
        .header("Accept", "application/json")
        .header("User-Agent", "headroom")
        .bearer(key.clone());
    request.method = method;
    http.send(&request).map_err(|e| ProviderError::Network {
        provider,
        url: url.into(),
        reason: e.reason,
    })
}

/// The body of a 2xx answer. 401/403 is a refused key, 429 a back-off, anything else an
/// unexpected response.
pub fn body(provider: ProviderId, verb: &str, url: &str, response: HttpResponse) -> Result<Vec<u8>, ProviderError> {
    match response.status {
        200..=299 => Ok(response.body),
        401 | 403 => Err(ProviderError::LoginBroken {
            provider,
            reason: format!("{verb} {url} answered HTTP {}", response.status),
        }),
        429 => Err(ProviderError::BackingOff {
            provider,
            retry_after_secs: response.header("retry-after").and_then(|v| v.trim().parse().ok()),
        }),
        status => Err(ProviderError::UnexpectedResponse {
            provider,
            url: url.into(),
            reason: format!("HTTP {status}"),
        }),
    }
}

/// GET `url` with `key` and return the body of a 2xx answer (see [`body`]).
pub fn get(provider: ProviderId, http: &dyn HttpTransport, url: &str, key: &Secret) -> Result<Vec<u8>, ProviderError> {
    body(provider, "GET", url, fetch(provider, http, Method::Get, url, key)?)
}

/// Builds "unexpected response" errors for one request.
pub struct Shape<'a> {
    pub provider: ProviderId,
    pub url: &'a str,
}

impl Shape<'_> {
    pub fn bad(&self, reason: impl Into<String>) -> ProviderError {
        ProviderError::UnexpectedResponse {
            provider: self.provider,
            url: self.url.into(),
            reason: reason.into(),
        }
    }

    pub fn json(&self, body: &[u8]) -> Result<Value, ProviderError> {
        let doc: Value = serde_json::from_slice(body).map_err(|e| self.bad(format!("body is not JSON: {e}")))?;
        if !doc.is_object() {
            return Err(self.bad(format!("body is not a JSON object: {doc}")));
        }
        Ok(doc)
    }

    /// `v[key]` as an object; `path` names `v` in the error.
    pub fn object<'v>(&self, v: &'v Value, path: &str, key: &str) -> Result<&'v Value, ProviderError> {
        match v.get(key) {
            Some(o) if o.is_object() => Ok(o),
            Some(o) => Err(self.bad(format!("{path}{key} is not an object: {o}"))),
            None => Err(self.bad(format!("{path}{key} is missing"))),
        }
    }

    /// `v[key]` as a finite number; None when missing or null.
    pub fn number(&self, v: &Value, path: &str, key: &str) -> Result<Option<f64>, ProviderError> {
        match v.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(n) => match n.as_f64() {
                Some(x) if x.is_finite() => Ok(Some(x)),
                _ => Err(self.bad(format!("{path}{key} is not a number: {n}"))),
            },
        }
    }

    /// `v[key]` as a finite number that must be there.
    pub fn required_number(&self, v: &Value, path: &str, key: &str) -> Result<f64, ProviderError> {
        self.number(v, path, key)?
            .ok_or_else(|| self.bad(format!("{path}{key} is missing")))
    }
}

/// A short label for a key that the Provider gives no name: its last four characters, which
/// the Providers' own dashboards also show.
pub fn key_label(provider: ProviderId, key: &Secret) -> String {
    let chars: Vec<char> = key.expose().chars().collect();
    let tail: String = chars[chars.len().saturating_sub(4)..].iter().collect();
    format!("{} key …{tail}", provider.name())
}

/// Seconds since the epoch for an RFC 3339 time such as `2026-11-14T00:00:00Z`; None when it is
/// not one.
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp())
}

/// The UTC calendar period (`daily`, `weekly` from Monday, `monthly`) that `now` falls in, as
/// (end, length in seconds). None for any other name.
pub fn utc_period(name: &str, now: i64) -> Option<(i64, u64)> {
    use chrono::{Datelike, NaiveDate};
    let day = now.div_euclid(86_400);
    let date = chrono::DateTime::from_timestamp(day * 86_400, 0)?.date_naive();
    let midnight = |d: NaiveDate| d.and_hms_opt(0, 0, 0).map(|t| t.and_utc().timestamp());
    let (start, end) = match name {
        "daily" => (day * 86_400, (day + 1) * 86_400),
        "weekly" => {
            let from_monday = i64::from(date.weekday().num_days_from_monday());
            ((day - from_monday) * 86_400, (day - from_monday + 7) * 86_400)
        }
        "monthly" => {
            let first = NaiveDate::from_ymd_opt(date.year(), date.month(), 1)?;
            let next = if date.month() == 12 {
                NaiveDate::from_ymd_opt(date.year() + 1, 1, 1)?
            } else {
                NaiveDate::from_ymd_opt(date.year(), date.month() + 1, 1)?
            };
            (midnight(first)?, midnight(next)?)
        }
        _ => return None,
    };
    Some((end, u64::try_from(end - start).ok()?))
}

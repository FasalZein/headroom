//! Spending a Reset Credit (ticket #27): the requests herdr's usage-limits mod sends
//! (providers/claude.js and codex.js `spend`, lib/resets.js outcome tables), as pure request
//! builders and answer mappers plus the reads that pick the Reset Credit. The lifecycle (confirm,
//! retry with the same key) is headroom_core::spend; nothing here runs without it.

use headroom_core::spend::{Answer, SpendKey, SpendTarget};
use headroom_core::{HttpRequest, HttpResponse, HttpTransport, Secret, UnixTime};
use serde_json::{Value, json};

pub const CLAUDE_BASE_URL: &str = "https://api.anthropic.com";
pub const CODEX_BASE_URL: &str = "https://chatgpt.com";

fn send(http: &dyn HttpTransport, request: &HttpRequest) -> Result<HttpResponse, Answer> {
    http.send(request).map_err(|e| {
        eprintln!("headroom: {} {}: {}", method(request), request.url, e.reason);
        Answer::NoAnswer(if e.reason.contains("timeout") {
            "no answer in time".into()
        } else {
            "no answer (network error)".into()
        })
    })
}

fn method(r: &HttpRequest) -> &'static str {
    match r.method {
        headroom_core::http::Method::Get => "GET",
        _ => "POST",
    }
}

/// herdr lib/resets.js statusOutcome: no answer, 429 and 5xx may have spent (retry with the same
/// key); 401/403 is a broken login; any other status goes to the body mapper, and an unreadable
/// body on a non-2xx status is a refusal.
fn outcome(status: u16, body: &[u8], map: fn(&Value) -> Option<Answer>) -> Answer {
    if status == 429 || status >= 500 {
        return Answer::NoAnswer(format!("HTTP {status}"));
    }
    if status == 401 || status == 403 {
        return Answer::Refused("the login was refused; sign in again".into());
    }
    let doc: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let ok = (200..300).contains(&status);
    match map(&doc) {
        Some(Answer::NoAnswer(_)) | None if !ok => Answer::Refused(format!("HTTP {status}")),
        Some(a) => a,
        None => Answer::NoAnswer(format!("HTTP {status} with an unknown answer")),
    }
}

fn get_json(http: &dyn HttpTransport, request: &HttpRequest) -> Result<Value, Answer> {
    let r = send(http, request)?;
    match r.status {
        200..=299 => serde_json::from_slice(&r.body)
            .map_err(|e| Answer::NoAnswer(format!("GET {}: body is not JSON: {e}", request.url))),
        401 | 403 => Err(Answer::Refused("the login was refused; sign in again".into())),
        s => Err(Answer::NoAnswer(format!("GET {} answered HTTP {s}", request.url))),
    }
}

fn epoch(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_f64().map(|f| f.floor() as i64),
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp()),
        _ => None,
    }
}

fn valid(id: &str, max: usize, upper: bool) -> bool {
    (1..=max).contains(&id.len())
        && id.bytes().all(|b| {
            b.is_ascii_digit() || b.is_ascii_lowercase() || (upper && b.is_ascii_uppercase()) || b == b'_' || b == b'-'
        })
}

pub mod claude {
    use super::*;

    fn headers(r: HttpRequest, token: &Secret) -> HttpRequest {
        r.header("anthropic-beta", "oauth-2025-04-20")
            .header("User-Agent", crate::claude::USER_AGENT)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .bearer(token.clone())
    }

    /// The organization uuid from an api/oauth/profile body (herdr orgOfProfile).
    pub fn org_of_profile(doc: &Value) -> Option<String> {
        let org = doc.get("organization")?.get("uuid")?.as_str()?;
        (!org.is_empty() && org.len() <= 64 && org.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
            .then(|| org.to_owned())
    }

    /// The grant to spend from a usage body's cedar_ember block (herdr chooseGrant over every
    /// kind): usable now, not paused, resets left, not ended; next_grant_id first, else the one
    /// that ends first.
    pub fn choose_grant(usage: &Value, now: UnixTime) -> Option<String> {
        let cedar = usage.get("cedar_ember")?;
        if cedar.get("eligible") != Some(&Value::Bool(true)) {
            return None;
        }
        let mut fits: Vec<(i64, String)> = cedar
            .get("grants")?
            .as_array()?
            .iter()
            .filter(|g| g.get("usable_now") == Some(&Value::Bool(true)) && g.get("paused") != Some(&Value::Bool(true)))
            .filter(|g| g.get("resets_left").and_then(Value::as_f64).unwrap_or(0.0) >= 1.0)
            .filter_map(|g| {
                let id = g.get("id")?.as_str()?;
                let ends = epoch(g.get("ends_at"))?;
                (ends > now.0 && valid(id, 40, false)).then(|| (ends, id.to_owned()))
            })
            .collect();
        let next = cedar.get("next_grant_id").and_then(Value::as_str);
        if let Some(n) = next.filter(|n| fits.iter().any(|(_, id)| id == n)) {
            return Some(n.to_owned());
        }
        fits.sort();
        fits.into_iter().next().map(|(_, id)| id)
    }

    /// Reads the profile (organization) and usage (grants) to find the Reset Credit to spend.
    pub fn prepare(base: &str, token: &Secret, http: &dyn HttpTransport, now: UnixTime) -> Result<SpendTarget, Answer> {
        let profile = get_json(
            http,
            &headers(HttpRequest::get(format!("{base}/api/oauth/profile")), token),
        )?;
        let org =
            org_of_profile(&profile).ok_or_else(|| Answer::Refused("the profile names no organization".into()))?;
        let usage = get_json(
            http,
            &headers(
                HttpRequest::get(format!("{base}/api/oauth/usage?cedar_ember=1&skip_spend=1")),
                token,
            ),
        )?;
        let credit =
            choose_grant(&usage, now).ok_or_else(|| Answer::Refused("no Reset Credit is usable now".into()))?;
        Ok(SpendTarget { org: Some(org), credit })
    }

    /// POST organizations/{org}/reset_rate_limits {program: cedar_ember, grant_id, request_id}.
    pub fn spend_request(
        base: &str,
        token: &Secret,
        target: &SpendTarget,
        key: &SpendKey,
    ) -> Result<HttpRequest, String> {
        let org = target.org.as_deref().ok_or("a Claude spend needs the organization")?;
        let body = json!({"program": "cedar_ember", "grant_id": target.credit, "request_id": key.as_str()});
        Ok(headers(
            HttpRequest::post(
                format!("{base}/api/organizations/{org}/reset_rate_limits"),
                body.to_string(),
            ),
            token,
        ))
    }

    /// herdr CLAUDE_RESULTS: reset / already_used are done; not_limited, ineligible, no grant,
    /// cooldown and other results are refusals; reset_unconfirmed may have spent.
    pub fn map_answer(doc: &Value) -> Option<Answer> {
        let result = doc.get("result")?.as_str()?;
        let key = if result == "unavailable" {
            doc.get("reason").and_then(Value::as_str).unwrap_or(result)
        } else {
            result
        };
        Some(match key {
            "reset" | "already_used" => Answer::Done,
            "reset_unconfirmed" | "stamp_indeterminate" => Answer::NoAnswer(format!("Claude answered {key}")),
            "not_limited" => Answer::Refused("nothing to reset: no limit is reached".into()),
            "cooldown" | "paused" | "low_priority_active" => Answer::Refused("Reset Credits are cooling down".into()),
            "ineligible" | "no_grant" | "unknown_grant" => Answer::Refused("the Reset Credit is gone".into()),
            other => Answer::Refused(format!("Claude answered {other}")),
        })
    }

    pub fn spend(base: &str, token: &Secret, target: &SpendTarget, key: &SpendKey, http: &dyn HttpTransport) -> Answer {
        match spend_request(base, token, target, key) {
            Err(e) => Answer::Refused(e),
            Ok(r) => match send(http, &r) {
                Ok(resp) => outcome(resp.status, &resp.body, map_answer),
                Err(a) => a,
            },
        }
    }
}

pub mod codex {
    use super::*;

    fn headers(r: HttpRequest, token: &Secret, account: Option<&str>) -> HttpRequest {
        let r = r
            .header("User-Agent", "headroom")
            .header("OpenAI-Beta", "codex-1")
            .header("originator", "Codex Desktop")
            .header("Accept", "application/json")
            .bearer(token.clone());
        match account {
            Some(id) => r.header("ChatGPT-Account-Id", id),
            None => r,
        }
    }

    /// The credit to spend from a wham/rate-limit-reset-credits body (herdr codexCreditsOf +
    /// chooseCredit): available, not expired, the one that expires first.
    pub fn choose_credit(doc: &Value, now: UnixTime) -> Option<String> {
        let mut fits: Vec<(i64, String)> = doc
            .get("credits")?
            .as_array()?
            .iter()
            .filter(|c| c.get("status").is_none_or(|s| s.is_null() || s == "available"))
            .filter_map(|c| {
                let id = c.get("id")?.as_str()?;
                let ends = epoch(c.get("expires_at")).unwrap_or(i64::MAX);
                (ends > now.0 && valid(id, 80, true)).then(|| (ends, id.to_owned()))
            })
            .collect();
        fits.sort();
        fits.into_iter().next().map(|(_, id)| id)
    }

    pub fn prepare(
        base: &str,
        token: &Secret,
        account: Option<&str>,
        http: &dyn HttpTransport,
        now: UnixTime,
    ) -> Result<SpendTarget, Answer> {
        let doc = get_json(
            http,
            &headers(
                HttpRequest::get(format!("{base}/backend-api/wham/rate-limit-reset-credits")),
                token,
                account,
            ),
        )?;
        let credit = choose_credit(&doc, now).ok_or_else(|| Answer::Refused("no Reset Credit is available".into()))?;
        Ok(SpendTarget { org: None, credit })
    }

    /// POST wham/rate-limit-reset-credits/consume {credit_id, redeem_request_id}.
    pub fn spend_request(
        base: &str,
        token: &Secret,
        account: Option<&str>,
        target: &SpendTarget,
        key: &SpendKey,
    ) -> HttpRequest {
        let body = json!({"credit_id": target.credit, "redeem_request_id": key.as_str()});
        headers(
            HttpRequest::post(
                format!("{base}/backend-api/wham/rate-limit-reset-credits/consume"),
                body.to_string(),
            ),
            token,
            account,
        )
        .header("Content-Type", "application/json")
    }

    /// herdr CODEX_CODES: reset / already_redeemed are done; anything else is a refusal.
    pub fn map_answer(doc: &Value) -> Option<Answer> {
        Some(match doc.get("code")?.as_str()? {
            "reset" | "already_redeemed" => Answer::Done,
            "nothing_to_reset" => Answer::Refused("nothing to reset: no limit is reached".into()),
            "no_credit" => Answer::Refused("the Reset Credit is gone".into()),
            other => Answer::Refused(format!("Codex answered {other}")),
        })
    }

    pub fn spend(
        base: &str,
        token: &Secret,
        account: Option<&str>,
        target: &SpendTarget,
        key: &SpendKey,
        http: &dyn HttpTransport,
    ) -> Answer {
        match send(http, &spend_request(base, token, account, target, key)) {
            Ok(resp) => outcome(resp.status, &resp.body, map_answer),
            Err(a) => a,
        }
    }
}

//! Spending a Reset Credit (ticket #27): the requests herdr's usage-limits mod sends
//! (providers/claude.js and codex.js `spend`, lib/resets.js outcome tables), as pure request
//! builders and answer mappers plus the reads that list the Reset Credits per kind (one Offer per
//! kind, chosen as herdr's chooseGrant / chooseCredit). The lifecycle (confirm, the stored key reused
//! on retry) is headroom_core::spend; nothing here runs without it.

use headroom_core::spend::{Answer, CreditKind, Offer, Pending};
use headroom_core::{HttpRequest, HttpResponse, HttpTransport, Secret, UnixTime};
use serde_json::{Value, json};

pub const CLAUDE_BASE_URL: &str = "https://api.anthropic.com";
pub const CODEX_BASE_URL: &str = "https://chatgpt.com";

fn send(http: &dyn HttpTransport, request: &HttpRequest) -> Result<HttpResponse, Answer> {
    http.send(request).map_err(|e| {
        eprintln!("headroom: {} {}: {}", method(request), request.url, e.reason);
        Answer::Unsettled(if e.reason.contains("timeout") {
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

/// herdr lib/resets.js answerOutcome: only a 2xx whose body maps to a final result is settled
/// (Done or Refused). Everything else is Unsettled and keeps the stored key: no answer, 429, 5xx,
/// 401/403 (sign in again, then Try again with the same key), any other non-2xx whatever its body
/// says, and a 2xx with an unknown or unconfirmed result.
fn outcome(status: u16, body: &[u8], map: fn(&Value) -> Option<Answer>) -> Answer {
    if status == 429 || status >= 500 {
        return Answer::Unsettled(format!("HTTP {status}"));
    }
    if status == 401 || status == 403 {
        return Answer::Unsettled(format!(
            "HTTP {status}, the login was refused: sign in again, then Try again"
        ));
    }
    let doc: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    match (map(&doc), (200..300).contains(&status)) {
        (Some(a @ (Answer::Done | Answer::Refused(_))), true) => a,
        (Some(Answer::Unsettled(r)), true) => Answer::Unsettled(r),
        (None, true) => Answer::Unsettled(format!("HTTP {status} with an unknown answer")),
        (Some(Answer::Refused(r) | Answer::Unsettled(r)), false) => Answer::Unsettled(format!("HTTP {status}: {r}")),
        (Some(Answer::Done), false) => Answer::Unsettled(format!("HTTP {status} with a reset answer")),
        (None, false) => Answer::Unsettled(format!("HTTP {status}")),
    }
}

fn get_json(http: &dyn HttpTransport, request: &HttpRequest) -> Result<Value, Answer> {
    let r = send(http, request)?;
    match r.status {
        200..=299 => serde_json::from_slice(&r.body)
            .map_err(|e| Answer::Unsettled(format!("GET {}: body is not JSON: {e}", request.url))),
        401 | 403 => Err(Answer::Refused("the login was refused; sign in again".into())),
        s => Err(Answer::Unsettled(format!("GET {} answered HTTP {s}", request.url))),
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

    /// A grant's kind (herdr claudeKind): gives_back_weekly → Fable, else its type, else the windows
    /// it clears (five_hour and seven_day → Full).
    pub fn grant_kind(g: &Value) -> Option<CreditKind> {
        if g.get("gives_back_weekly") == Some(&Value::Bool(true)) {
            return Some(CreditKind::Fable);
        }
        match g.get("type").and_then(Value::as_str) {
            Some("session") => return Some(CreditKind::Session),
            Some("weekly") => return Some(CreditKind::Weekly),
            Some("full") => return Some(CreditKind::Full),
            _ => {}
        }
        let clears: Vec<&str> = g.get("clears")?.as_array()?.iter().filter_map(Value::as_str).collect();
        let five = clears.iter().any(|c| c.starts_with("five_hour"));
        let seven = clears.iter().any(|c| c.starts_with("seven_day"));
        match (five, seven) {
            (true, true) => Some(CreditKind::Full),
            (true, false) => Some(CreditKind::Session),
            (false, true) => Some(CreditKind::Weekly),
            _ => None,
        }
    }

    struct Grant {
        id: String,
        kind: CreditKind,
        left: f64,
        ends: i64,
        usable: bool,
    }

    fn live_grants(usage: &Value, now: UnixTime) -> Option<(Vec<Grant>, Option<String>)> {
        let cedar = usage.get("cedar_ember")?;
        if cedar.get("eligible") != Some(&Value::Bool(true)) {
            return None;
        }
        let grants = cedar
            .get("grants")?
            .as_array()?
            .iter()
            .filter_map(|g| {
                Some(Grant {
                    id: g.get("id")?.as_str()?.to_owned(),
                    kind: grant_kind(g)?,
                    left: g.get("resets_left").and_then(Value::as_f64).unwrap_or(0.0),
                    ends: epoch(g.get("ends_at"))?,
                    usable: g.get("usable_now") == Some(&Value::Bool(true))
                        && g.get("paused") != Some(&Value::Bool(true)),
                })
            })
            .filter(|g| g.left >= 1.0 && g.ends > now.0)
            .collect();
        Some((
            grants,
            cedar.get("next_grant_id").and_then(Value::as_str).map(str::to_owned),
        ))
    }

    /// The grant of `kind` to spend (herdr chooseGrant): usable now, not paused, resets left, not
    /// ended; next_grant_id first, else the one that ends first.
    pub fn choose_grant(usage: &Value, kind: CreditKind, now: UnixTime) -> Option<String> {
        let (grants, next) = live_grants(usage, now)?;
        let mut fits: Vec<&Grant> = grants
            .iter()
            .filter(|g| g.kind == kind && g.usable && valid(&g.id, 40, false))
            .collect();
        if let Some(n) = next.filter(|n| fits.iter().any(|g| &g.id == n)) {
            return Some(n);
        }
        fits.sort_by_key(|g| g.ends);
        fits.first().map(|g| g.id.clone())
    }

    /// At most this many credit rows are listed (docs/spec.md, Reset Credits): a malformed or
    /// hostile `resets_left` cannot make the app materialize an unbounded list.
    pub const MAX_CREDIT_ROWS: usize = 100;

    /// One Offer per Reset Credit the Account can spend now, at most [`MAX_CREDIT_ROWS`]: each reset left on a grant that is
    /// usable now, not paused and not ended (a grant with 2 resets left gives 2 rows with its id;
    /// the spend request names the grant). Ordered by end, then herdr's kind order. `count` is the
    /// kind's count (resets left on all its live grants, herdr resetKinds).
    pub fn credits(usage: &Value, org: &str, now: UnixTime) -> Vec<Offer> {
        let Some((mut grants, _)) = live_grants(usage, now) else {
            return Vec::new();
        };
        let count = |kind: CreditKind| -> u32 {
            grants
                .iter()
                .filter(|g| g.kind == kind)
                .map(|g| g.left.floor().min(u32::MAX as f64) as u32)
                .fold(0, u32::saturating_add)
        };
        let order = |k: CreditKind| CreditKind::ALL.iter().position(|x| *x == k);
        let counts: Vec<(CreditKind, u32)> = CreditKind::ALL.into_iter().map(|k| (k, count(k))).collect();
        grants.retain(|g| g.usable && valid(&g.id, 40, false));
        grants.sort_by_key(|g| (g.ends, order(g.kind)));
        grants
            .iter()
            .flat_map(|g| {
                let count = counts.iter().find(|(k, _)| *k == g.kind).map_or(0, |(_, n)| *n);
                let rows = g.left.floor().min(u32::MAX as f64) as usize;
                std::iter::repeat_n(
                    Offer {
                        kind: g.kind,
                        org: Some(org.to_owned()),
                        credit: g.id.clone(),
                        count,
                        ends_at: Some(g.ends),
                    },
                    rows.min(MAX_CREDIT_ROWS),
                )
            })
            .take(MAX_CREDIT_ROWS)
            .collect()
    }

    /// Reads the profile (organization) and usage (grants): the Account's Offers. Reads only.
    pub fn list(base: &str, token: &Secret, http: &dyn HttpTransport, now: UnixTime) -> Result<Vec<Offer>, Answer> {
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
        Ok(credits(&usage, &org, now))
    }

    /// POST organizations/{org}/reset_rate_limits {program: cedar_ember, grant_id, request_id}.
    pub fn spend_request(base: &str, token: &Secret, p: &Pending) -> Result<HttpRequest, String> {
        let org = p.offer.org.as_deref().ok_or("a Claude spend needs the organization")?;
        let body = json!({"program": "cedar_ember", "grant_id": p.offer.credit, "request_id": p.key.as_str()});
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
            "reset_unconfirmed" | "stamp_indeterminate" => Answer::Unsettled(format!("Claude answered {key}")),
            "not_limited" => Answer::Refused("nothing to reset: no limit is reached".into()),
            "cooldown" | "paused" | "low_priority_active" => Answer::Refused("Reset Credits are cooling down".into()),
            "ineligible" | "no_grant" | "unknown_grant" => Answer::Refused("the Reset Credit is gone".into()),
            other => Answer::Refused(format!("Claude answered {other}")),
        })
    }

    pub fn spend(base: &str, token: &Secret, p: &Pending, http: &dyn HttpTransport) -> Answer {
        match spend_request(base, token, p) {
            // Nothing was sent (no organization): the stored key stays for Try again.
            Err(e) => Answer::Unsettled(e),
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

    fn live(doc: &Value, now: UnixTime) -> Option<Vec<(i64, String)>> {
        Some(
            doc.get("credits")?
                .as_array()?
                .iter()
                .filter(|c| c.get("status").is_none_or(|s| s.is_null() || s == "available"))
                .filter_map(|c| {
                    let id = c.get("id")?.as_str()?;
                    let ends = epoch(c.get("expires_at")).unwrap_or(i64::MAX);
                    (ends > now.0 && valid(id, 80, true)).then(|| (ends, id.to_owned()))
                })
                .collect(),
        )
    }

    /// The credit to spend from a wham/rate-limit-reset-credits body (herdr codexCreditsOf +
    /// chooseCredit): available, not expired, the one that expires first.
    pub fn choose_credit(doc: &Value, now: UnixTime) -> Option<String> {
        let mut fits = live(doc, now)?;
        fits.sort();
        fits.into_iter().next().map(|(_, id)| id)
    }

    /// One Offer per available, unexpired credit, the one that expires first first (herdr
    /// chooseCredit's order); the spend request names its credit_id. Codex credits are one kind
    /// (Full: the 5-hour and weekly limits). Reads only.
    pub fn list(
        base: &str,
        token: &Secret,
        account: Option<&str>,
        http: &dyn HttpTransport,
        now: UnixTime,
    ) -> Result<Vec<Offer>, Answer> {
        let doc = get_json(
            http,
            &headers(
                HttpRequest::get(format!("{base}/backend-api/wham/rate-limit-reset-credits")),
                token,
                account,
            ),
        )?;
        Ok(credits(&doc, now))
    }

    /// The credit rows of a wham/rate-limit-reset-credits body (see `list`).
    pub fn credits(doc: &Value, now: UnixTime) -> Vec<Offer> {
        let mut live = live(doc, now).unwrap_or_default();
        live.sort();
        let count = u32::try_from(live.len()).unwrap_or(u32::MAX);
        live.into_iter()
            .map(|(ends, credit)| Offer {
                kind: CreditKind::Full,
                org: None,
                credit,
                count,
                ends_at: (ends != i64::MAX).then_some(ends),
            })
            .collect()
    }

    /// POST wham/rate-limit-reset-credits/consume {credit_id, redeem_request_id}.
    pub fn spend_request(base: &str, token: &Secret, account: Option<&str>, p: &Pending) -> HttpRequest {
        let body = json!({"credit_id": p.offer.credit, "redeem_request_id": p.key.as_str()});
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

    pub fn spend(base: &str, token: &Secret, account: Option<&str>, p: &Pending, http: &dyn HttpTransport) -> Answer {
        match send(http, &spend_request(base, token, account, p)) {
            Ok(resp) => outcome(resp.status, &resp.body, map_answer),
            Err(a) => a,
        }
    }
}

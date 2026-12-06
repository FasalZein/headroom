//! Differential test (ticket #27): Headroom's Reset Credit spend requests, answer mapping and
//! Codex credit choice against herdr's usage-limits mod on the same inputs
//! (fixtures/spend/herdr.json from scripts/herdr-spend-reference.mjs).

use headroom_core::spend::{Answer, CreditKind, Effect, Offer, Pending, Spend, SpendEvent, SpendKey, step};
use headroom_core::{HttpRequest, HttpResponse, HttpTransport, Secret, TransportError, UnixTime};
use headroom_providers::spend::{self, CLAUDE_BASE_URL, CODEX_BASE_URL};
use serde_json::Value;
use std::sync::Mutex;

fn reference() -> Value {
    serde_json::from_str(include_str!("fixtures/spend/herdr.json")).unwrap()
}

fn header<'a>(r: &'a HttpRequest, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

// Requirement (ticket #27 differential): the same grant/credit and key give herdr's method, URL,
// JSON body and Provider headers (User-Agent and the bearer are Headroom's own).
#[test]
fn spend_requests_match_herdr() {
    let token = Secret::new("t");
    for case in reference()["requests"].as_array().unwrap() {
        let key = SpendKey::new(case["key"].as_str().unwrap()).unwrap();
        let credit = case["credit"].as_str().unwrap().to_owned();
        let pending = |org: Option<String>| Pending {
            key: key.clone(),
            offer: Offer {
                kind: CreditKind::Full,
                org,
                credit: credit.clone(),
                count: 1,
                ends_at: None,
            },
        };
        let req = match case["provider"].as_str().unwrap() {
            "claude" => {
                let p = pending(Some(case["org"].as_str().unwrap().into()));
                spend::claude::spend_request(CLAUDE_BASE_URL, &token, &p).unwrap()
            }
            _ => spend::codex::spend_request(CODEX_BASE_URL, &token, case["account"].as_str(), &pending(None)),
        };
        assert!(matches!(req.method, headroom_core::http::Method::Post), "{case}");
        assert_eq!(req.url, case["url"].as_str().unwrap());
        let body: Value = serde_json::from_slice(req.body.as_ref().unwrap()).unwrap();
        assert_eq!(body, case["body"], "body for {}", case["url"]);
        for (name, want) in case["header"].as_object().unwrap() {
            if name == "Authorization" || name == "User-Agent" {
                continue;
            }
            let want = want.as_str().unwrap();
            // herdr sends an empty ChatGPT-Account-Id when it knows none; Headroom leaves it out.
            if name == "ChatGPT-Account-Id" && want.is_empty() {
                assert_eq!(header(&req, name), None);
                continue;
            }
            assert_eq!(header(&req, name), Some(want), "header {name} for {}", case["url"]);
        }
        assert!(req.bearer.is_some());
    }
}

struct One(HttpResponse, Mutex<usize>);
impl HttpTransport for One {
    fn send(&self, _: &HttpRequest) -> Result<HttpResponse, TransportError> {
        *self.1.lock().unwrap() += 1;
        Ok(self.0.clone())
    }
}

// Requirement (spec #64, #65, line 238; review-spend-closure P1 1): for every status and answer
// body, Headroom clears the stored key exactly when herdr's answerOutcome calls the answer settled
// (a 2xx with a final result; herdr lib/spend.js finishSpend keeps the key otherwise), a settled
// answer is done exactly when herdr's result is "used", and an unsettled 401/403 tells the user to
// sign in again.
#[test]
fn spend_answers_and_settled_match_herdr() {
    let token = Secret::new("t");
    let key = SpendKey::new("k").unwrap();
    for case in reference()["outcomes"].as_array().unwrap() {
        let body = serde_json::to_vec(&case["body"]).unwrap();
        let http = One(
            HttpResponse::json(case["status"].as_u64().unwrap() as u16, body),
            Mutex::new(0),
        );
        let pending = |org: Option<&str>| Pending {
            key: key.clone(),
            offer: Offer {
                kind: CreditKind::Full,
                org: org.map(Into::into),
                credit: "g".into(),
                count: 1,
                ends_at: None,
            },
        };
        let p = match case["provider"].as_str().unwrap() {
            "claude" => pending(Some("o")),
            _ => pending(None),
        };
        let answer = match case["provider"].as_str().unwrap() {
            "claude" => spend::claude::spend("http://x", &token, &p, &http),
            _ => spend::codex::spend("http://x", &token, None, &p, &http),
        };
        assert_eq!(*http.1.lock().unwrap(), 1, "one spend sends one request");
        let settled = case["settled"].as_bool().unwrap();
        let (_, effect) = step(
            Some(Spend::Spending { pending: p.clone() }),
            SpendEvent::Answer(answer.clone()),
        );
        assert_eq!(
            effect == Effect::Clear(p.key.clone()),
            settled,
            "clear decision for {case} -> {answer:?}"
        );
        if settled {
            let used = case["result"] == "used";
            assert_eq!(answer == Answer::Done, used, "{case} -> {answer:?}");
        }
        if case["result"] == "signin" {
            assert!(format!("{answer:?}").contains("sign in again"), "{case} -> {answer:?}");
        }
    }
}

// Requirement (ticket #27 differential): the Codex credit spent is the one herdr picks, and it is
// the first credit row (credits are listed one by one, the one herdr would spend first).
#[test]
fn codex_credit_choice_matches_herdr() {
    for case in reference()["credits"].as_array().unwrap() {
        let now = UnixTime(case["now"].as_i64().unwrap());
        assert_eq!(
            spend::codex::choose_credit(&case["body"], now).as_deref(),
            case["chosen"].as_str(),
            "{case}"
        );
        let rows = spend::codex::credits(&case["body"], now);
        assert_eq!(
            rows.first().map(|o| o.credit.as_str()),
            case["chosen"].as_str(),
            "{case}"
        );
        assert!(rows.iter().all(|o| o.count as usize == rows.len()), "{case}");
    }
}

// Requirement (spec line 237, review P1 #3): the Claude grant herdr's chooseGrant picks for a
// kind is one of that kind's credit rows, a kind with no usable grant has no row, and each row's
// count is herdr's per-kind count.
#[test]
fn claude_grant_choice_per_kind_matches_herdr() {
    for case in reference()["grants"].as_array().unwrap() {
        let now = UnixTime(case["now"].as_i64().unwrap());
        let usage = serde_json::json!({ "cedar_ember": case["cedar"] });
        let rows = spend::claude::credits(&usage, "org", now);
        for kind in CreditKind::ALL {
            let want = case["chosen"][kind.key()].as_str();
            assert_eq!(
                spend::claude::choose_grant(&usage, kind, now).as_deref(),
                want,
                "{kind:?} in {case}"
            );
            let of_kind: Vec<_> = rows.iter().filter(|o| o.kind == kind).collect();
            assert_eq!(of_kind.is_empty(), want.is_none(), "{kind:?} rows in {case}");
            if let Some(w) = want {
                assert!(
                    of_kind.iter().any(|o| o.credit == w),
                    "{kind:?} chosen grant has no row in {case}"
                );
            }
            for o in of_kind {
                assert_eq!(
                    Some(o.count as u64),
                    case["counts"][kind.key()].as_u64(),
                    "{kind:?} count in {case}"
                );
            }
        }
    }
}

// Requirement (Reset Credits listed one by one): each reset left on a usable grant is its own row
// with the grant's kind and end, soonest end first; a paused, not-usable-now or ended grant has
// no row; the spend names the row's grant.
#[test]
fn claude_lists_one_row_per_reset() {
    let usage = serde_json::json!({ "cedar_ember": {
        "eligible": true,
        "grants": [
            {"id": "gweek", "type": "weekly", "resets_left": 2, "ends_at": 300, "usable_now": true},
            {"id": "gsess", "type": "session", "resets_left": 1, "ends_at": 200, "usable_now": true},
            {"id": "gpause", "type": "session", "resets_left": 1, "ends_at": 250, "usable_now": true, "paused": true},
            {"id": "gold", "type": "full", "resets_left": 1, "ends_at": 50, "usable_now": true},
            {"id": "gnot", "type": "full", "resets_left": 1, "ends_at": 400, "usable_now": false}
        ]
    }});
    let rows: Vec<_> = spend::claude::credits(&usage, "org", UnixTime(100))
        .into_iter()
        .map(|o| (o.credit, o.kind, o.ends_at, o.count))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("gsess".to_owned(), CreditKind::Session, Some(200), 2),
            ("gweek".to_owned(), CreditKind::Weekly, Some(300), 2),
            ("gweek".to_owned(), CreditKind::Weekly, Some(300), 2),
        ]
    );
}

// Requirement (Reset Credits listed one by one): each available, unexpired Codex credit is its own
// row (kind full, its expiry), soonest expiry first, no expiry last.
#[test]
fn codex_lists_one_row_per_credit() {
    let body = serde_json::json!({ "credits": [
        {"id": "c_late", "expires_at": 500},
        {"id": "c_none"},
        {"id": "c_used", "expires_at": 150, "status": "redeemed"},
        {"id": "c_soon", "expires_at": 200, "status": "available"},
        {"id": "c_gone", "expires_at": 50}
    ]});
    let rows: Vec<_> = spend::codex::credits(&body, UnixTime(100))
        .into_iter()
        .map(|o| (o.credit, o.kind, o.ends_at, o.count))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("c_soon".to_owned(), CreditKind::Full, Some(200), 3),
            ("c_late".to_owned(), CreditKind::Full, Some(500), 3),
            ("c_none".to_owned(), CreditKind::Full, None, 3),
        ]
    );
}

// Requirement (review chunk B P1, providers/src/spend.rs:195): one grant's resets_left never turns
// into an unbounded list. At most 100 credit rows are listed (docs/spec.md, Reset Credits), the
// soonest-ending first; the count still reports what the Provider said.
#[test]
fn claude_credit_rows_are_bounded() {
    let usage = |left: f64| {
        serde_json::json!({ "cedar_ember": {
            "eligible": true,
            "grants": [
                {"id": "gsess", "type": "session", "resets_left": left, "ends_at": 200, "usable_now": true},
                {"id": "gweek", "type": "weekly", "resets_left": 1, "ends_at": 300, "usable_now": true}
            ]
        }})
    };
    let rows = spend::claude::credits(&usage(150.0), "org", UnixTime(100));
    assert_eq!(rows.len(), 100);
    assert!(rows.iter().all(|o| o.credit == "gsess" && o.count == 150));
    // A malformed huge count lists the same 100 rows without materializing the rest.
    let rows = spend::claude::credits(&usage(1e300), "org", UnixTime(100));
    assert_eq!(rows.len(), 100);
    assert!(rows.iter().all(|o| o.credit == "gsess" && o.count == u32::MAX));
}

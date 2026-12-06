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
            effect == Effect::Clear,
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

// Requirement (ticket #27 differential): the Codex credit spent is the one herdr picks.
#[test]
fn codex_credit_choice_matches_herdr() {
    for case in reference()["credits"].as_array().unwrap() {
        let now = UnixTime(case["now"].as_i64().unwrap());
        assert_eq!(
            spend::codex::choose_credit(&case["body"], now).as_deref(),
            case["chosen"].as_str(),
            "{case}"
        );
    }
}

// Requirement (spec line 237, review P1 #3): the Claude grant spent for a kind is the one herdr's
// chooseGrant picks for that kind, and each Offer's count is herdr's per-kind count; a kind with no
// usable grant gets no Offer.
#[test]
fn claude_grant_choice_per_kind_matches_herdr() {
    for case in reference()["grants"].as_array().unwrap() {
        let now = UnixTime(case["now"].as_i64().unwrap());
        let usage = serde_json::json!({ "cedar_ember": case["cedar"] });
        let offers = spend::claude::offers(&usage, "org", now);
        for kind in CreditKind::ALL {
            let want = case["chosen"][kind.key()].as_str();
            assert_eq!(
                spend::claude::choose_grant(&usage, kind, now).as_deref(),
                want,
                "{kind:?} in {case}"
            );
            let offer = offers.iter().find(|o| o.kind == kind);
            assert_eq!(offer.map(|o| o.credit.as_str()), want, "{kind:?} offer in {case}");
            if let Some(o) = offer {
                assert_eq!(
                    Some(o.count as u64),
                    case["counts"][kind.key()].as_u64(),
                    "{kind:?} count in {case}"
                );
            }
        }
    }
}

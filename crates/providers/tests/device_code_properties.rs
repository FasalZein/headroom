//! Property tests (Hegel) for the shared device-code flow (ticket #8, RFC 8628 sections 3.2, 3.5):
//! polling honours the server's interval and `slow_down` answers, never polls at or after the
//! code's expiry, and gives up with "expired" once the code expires without approval.

mod common;

use common::{FakeClock, ScriptedTransport};
use headroom_core::HttpResponse;
use headroom_providers::device_code::{self, DeviceClient, DeviceFlowError};
use hegel::TestCase;
use hegel::generators as gs;
use serde_json::json;

const START: &str = "https://auth.example/device/code";
const TOKEN: &str = "https://auth.example/token";
const T0: i64 = 1_796_400_000;

#[derive(Clone, Debug)]
enum Answer {
    Pending,
    SlowDown(Option<u64>),
    Token,
}

impl Answer {
    fn body(&self) -> String {
        match self {
            Answer::Pending => json!({"error": "authorization_pending"}).to_string(),
            Answer::SlowDown(None) => json!({"error": "slow_down"}).to_string(),
            Answer::SlowDown(Some(i)) => json!({"error": "slow_down", "interval": i}).to_string(),
            Answer::Token => json!({"access_token": "tok", "token_type": "bearer"}).to_string(),
        }
    }
}

struct Run {
    interval: Option<u64>,
    expires_in: u64,
    answers: Vec<Answer>,
    poll_times: Vec<i64>,
    result: Result<String, DeviceFlowError>,
}

fn run(tc: &TestCase) -> Run {
    let interval = tc.draw(gs::optional(gs::integers::<u64>().max_value(30)));
    let expires_in = tc.draw(gs::integers::<u64>().max_value(1200));
    let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(40));
    let mut answers = Vec::new();
    for _ in 0..n {
        answers.push(match tc.draw(gs::integers::<u8>().max_value(9)) {
            0..=5 => Answer::Pending,
            6..=8 => Answer::SlowDown(tc.draw(gs::optional(gs::integers::<u64>().max_value(60)))),
            _ => Answer::Token,
        });
    }
    let clock = FakeClock::at(T0);
    let mut start = json!({"device_code": "dc", "user_code": "ABCD-1234",
        "verification_uri": "https://auth.example/activate", "expires_in": expires_in});
    if let Some(i) = interval {
        start["interval"] = json!(i);
    }
    let mut http = ScriptedTransport::new(clock.clone()).answer(START, HttpResponse::json(200, start.to_string()));
    for a in &answers {
        http = http.answer(TOKEN, HttpResponse::json(200, a.body()));
    }
    // After the scripted answers the user still has not approved.
    http = http.answer(TOKEN, HttpResponse::json(200, Answer::Pending.body()));
    let client = DeviceClient {
        start_url: START.into(),
        token_url: TOKEN.into(),
        client_id: "client".into(),
        scope: None,
        start_fields: Vec::new(),
        headers: Vec::new(),
    };
    let result = device_code::sign_in(&http, &clock, &client, &mut |_| {}).map(|t| t.access_token.expose().to_owned());
    let poll_times = http.sent().iter().filter(|s| s.url == TOKEN).map(|s| s.at).collect();
    Run {
        interval,
        expires_in,
        answers,
        poll_times,
        result,
    }
}

/// The interval in force before each poll, by RFC 8628: the server's (5 s when absent or 0), plus
/// 5 s per `slow_down`, or the server's new interval when that is larger. One entry more than
/// there were polls: the last is the interval after the last answer.
fn intervals(r: &Run) -> Vec<u64> {
    let mut i = r.interval.filter(|i| *i > 0).unwrap_or(5);
    let mut out = vec![i];
    for k in 1..=r.poll_times.len() {
        if let Some(Answer::SlowDown(given)) = r.answers.get(k - 1) {
            i = (i + 5).max(given.unwrap_or(0));
        }
        out.push(i);
    }
    out
}

// Requirement (RFC 8628 section 3.5): each poll goes out exactly the interval in force after the
// previous one (after the start for the first): never sooner, and no later than the client must
// wait. The fake clock makes the spacing exact.
#[hegel::test]
fn each_poll_waits_exactly_the_interval_in_force(tc: TestCase) {
    let r = run(&tc);
    let mut prev = T0;
    for (at, i) in r.poll_times.iter().zip(intervals(&r)) {
        assert_eq!(
            at - prev,
            i as i64,
            "poll at +{} after +{}, interval {i}",
            at - T0,
            prev - T0
        );
        prev = *at;
    }
}

#[hegel::test]
fn no_poll_goes_out_at_or_after_expiry(tc: TestCase) {
    let r = run(&tc);
    let expires_at = T0 + r.expires_in as i64;
    assert!(
        r.poll_times.iter().all(|t| *t < expires_at),
        "{:?} vs {expires_at}",
        r.poll_times
    );
}

#[hegel::test]
fn result_is_the_first_token_or_expiry(tc: TestCase) {
    let r = run(&tc);
    let first_token = r.answers.iter().position(|a| matches!(a, Answer::Token));
    match (&r.result, first_token) {
        (Ok(t), Some(k)) => {
            assert_eq!(t, "tok");
            assert_eq!(r.poll_times.len(), k + 1, "stopped at the first token");
        }
        (Err(DeviceFlowError::Expired), first) => {
            // Expired only when the token answer was never reached before expiry, and the next poll
            // would have been at or past expiry.
            assert!(first.is_none_or(|k| r.poll_times.len() <= k));
            let next = r.poll_times.last().copied().unwrap_or(T0) + *intervals(&r).last().unwrap_or(&5) as i64;
            let expires_at = T0 + r.expires_in as i64;
            assert!(next >= expires_at, "gave up early: next {next} < {expires_at}");
        }
        (other, _) => panic!("unexpected result {other:?}"),
    }
}

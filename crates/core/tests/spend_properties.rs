//! Property tests (Hegel) for the Reset Credit spend lifecycle (ticket #27; spec "Reset Credits"):
//! for arbitrary sequences of confirm, cancel, prepared, answer, timeout and retry events, no
//! request is sent before the user confirms, every request of one spend carries the same
//! idempotency key, and nothing is sent after the spend is done, refused or cancelled.

use headroom_core::spend::{Answer, Effect, Spend, SpendEvent, SpendKey, SpendTarget, step};
use hegel::TestCase;
use hegel::generators as gs;

fn draw_event(tc: &TestCase, n: usize) -> SpendEvent {
    match tc.draw(gs::integers::<u8>().max_value(7)) {
        0 => SpendEvent::Confirm(SpendKey::new(format!("k{n}")).unwrap()),
        1 => SpendEvent::Cancel,
        2 => SpendEvent::Prepared(SpendTarget {
            org: tc.draw(gs::optional(gs::sampled_from(vec![
                "org-a".to_string(),
                "org-b".to_string(),
            ]))),
            credit: tc.draw(gs::sampled_from(vec!["g1".to_string(), "g2".to_string()])),
        }),
        3 => SpendEvent::Answer(Answer::Done),
        4 => SpendEvent::Answer(Answer::Refused("no_grant".into())),
        5 => SpendEvent::Answer(Answer::NoAnswer("HTTP 503".into())),
        6 => SpendEvent::Timeout,
        _ => SpendEvent::Retry,
    }
}

// Requirement (spec #63, #64): nothing is sent before Reset now; one spend sends one idempotency key
// (every retry reuses it) and the same target; nothing is sent once the spend is done or refused.
#[hegel::test(test_cases = 2000)]
fn one_key_per_spend_and_no_request_before_confirm(tc: TestCase) {
    let mut state = Some(Spend::Armed);
    let mut confirmed: Option<SpendKey> = None;
    let mut sent: Vec<(SpendKey, SpendTarget)> = Vec::new();
    let mut retries = 0usize;
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(40));
    for n in 0..steps {
        let event = draw_event(&tc, n);
        let before = state.clone();
        let is_confirm = matches!(event, SpendEvent::Confirm(_));
        let is_retry = matches!(event, SpendEvent::Retry);
        let (next, effect) = step(state, event.clone());
        if is_confirm && before == Some(Spend::Armed) {
            let SpendEvent::Confirm(k) = &event else { unreachable!() };
            confirmed = Some(k.clone());
        }
        if is_retry && matches!(before, Some(Spend::Failed { .. })) {
            retries += 1;
        }
        if let Effect::Send { key, target } = effect {
            let k = confirmed
                .as_ref()
                .expect("a request was sent before the user confirmed");
            assert_eq!(&key, k, "a request carried a key other than the confirmed one");
            assert!(
                !matches!(before, None | Some(Spend::Done) | Some(Spend::Refused { .. })),
                "a request was sent after the spend ended: {before:?}"
            );
            if let Some((_, first)) = sent.first() {
                assert_eq!(&target, first, "a retry spent another Reset Credit");
            }
            sent.push((key, target));
        }
        if is_confirm && before.is_none() {
            assert!(next.is_none(), "a confirm after cancel started a spend");
        }
        state = next;
    }
    assert!(
        sent.len() <= 1 + retries,
        "{} requests for {retries} retries",
        sent.len()
    );
}

// Requirement (ticket #27 AC 1): cancelling the dialog sends nothing, whatever comes after.
#[hegel::test(test_cases = 500)]
fn cancel_before_confirm_sends_nothing(tc: TestCase) {
    let (mut state, effect) = step(Some(Spend::Armed), SpendEvent::Cancel);
    assert_eq!(effect, Effect::None);
    let steps = tc.draw(gs::integers::<usize>().max_value(20));
    for n in 0..steps {
        let (next, effect) = step(state, draw_event(&tc, n));
        assert_eq!(effect, Effect::None, "a cancelled spend produced {effect:?}");
        state = next;
    }
    assert!(state.is_none());
}

// Requirement (spec #64): a timed-out spend retried sends the very same key it sent first.
#[hegel::test(test_cases = 500)]
fn timeout_then_retry_reuses_the_key(tc: TestCase) {
    let key = SpendKey::new("first").unwrap();
    let target = SpendTarget {
        org: None,
        credit: "c1".into(),
    };
    let (s, _) = step(Some(Spend::Armed), SpendEvent::Confirm(key.clone()));
    let (mut s, e) = step(s, SpendEvent::Prepared(target.clone()));
    assert_eq!(
        e,
        Effect::Send {
            key: key.clone(),
            target: target.clone()
        }
    );
    let rounds = tc.draw(gs::integers::<usize>().min_value(1).max_value(10));
    for _ in 0..rounds {
        let fail = if tc.draw(gs::booleans()) {
            SpendEvent::Timeout
        } else {
            SpendEvent::Answer(Answer::NoAnswer("x".into()))
        };
        let (f, _) = step(s, fail);
        let (n, e) = step(f, SpendEvent::Retry);
        assert_eq!(
            e,
            Effect::Send {
                key: key.clone(),
                target: target.clone()
            }
        );
        s = n;
    }
}

// Requirement: SpendKey::fresh always makes a key the Providers accept, and a new one each time.
#[test]
fn fresh_keys_are_valid_and_distinct() {
    let a = SpendKey::fresh();
    let b = SpendKey::fresh();
    assert!(SpendKey::new(a.as_str()).is_ok());
    assert_ne!(a, b);
}

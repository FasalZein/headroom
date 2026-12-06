//! Property tests (Hegel) for the Reset Credit spend lifecycle (ticket #27; spec "Reset Credits",
//! stories 63-65). A fake Provider applies, loses or refuses each spend request; the app may
//! restart at any point (memory lost, the store kept). Across random event sequences: nothing is
//! sent before the user confirms, a pending spend is stored before its request, every request
//! while one is stored carries its key and credit, and a second Reset Credit is never spent while
//! an earlier spend's outcome is unknown.

use std::collections::HashMap;

use headroom_core::spend::{Answer, CreditKind, Effect, Offer, Pending, Spend, SpendEvent, SpendKey, step};
use hegel::TestCase;
use hegel::generators as gs;

fn offer(tc: &TestCase) -> Offer {
    Offer {
        kind: tc.draw(gs::sampled_from(CreditKind::ALL.to_vec())),
        org: None,
        credit: format!("c{}", tc.draw(gs::integers::<u8>().max_value(3))),
        count: 1,
        ends_at: None,
    }
}

struct World {
    state: Option<Spend>,
    /// The state store's pending spend for the Account.
    stored: Option<Pending>,
    /// Provider side: which key spent each credit.
    spent_by: HashMap<String, SpendKey>,
    /// The key of the last applied spend whose outcome the app has not yet seen as final.
    unresolved: Option<SpendKey>,
    keys: usize,
}

impl World {
    fn apply(&mut self, tc: &TestCase, event: SpendEvent) {
        let user_send = matches!(event, SpendEvent::Confirm { .. } | SpendEvent::Retry);
        let (next, effect) = step(self.state.take(), event);
        self.state = next;
        match effect {
            Effect::Send(p) => {
                assert!(user_send, "a request was sent without Reset now or Try again");
                if let Some(s) = &self.stored {
                    assert_eq!(
                        s, &p,
                        "a request while a spend was stored carried another key or credit"
                    );
                }
                // Stored before the request.
                self.stored = Some(p.clone());
                let answer = self.provider(tc, &p);
                match answer {
                    // The answer is lost and the app restarts before it arrives.
                    Some(_) if tc.draw(gs::integers::<u8>().max_value(5)) == 0 => self.restart(),
                    Some(a) => self.apply(tc, SpendEvent::Answer(a)),
                    None => self.apply(tc, SpendEvent::Answer(Answer::NoAnswer("timeout".into()))),
                }
            }
            Effect::Clear => {
                self.stored = None;
                self.unresolved = None;
            }
            Effect::None | Effect::List | Effect::ReadAgain => {}
        }
    }

    /// The fake Provider: a key that spent this credit before answers done again (already
    /// redeemed); a credit spent by another key is refused; else it spends or not at random and
    /// may lose the answer (None).
    fn provider(&mut self, tc: &TestCase, p: &Pending) -> Option<Answer> {
        match self.spent_by.get(&p.offer.credit) {
            Some(k) if *k == p.key => return Some(Answer::Done),
            Some(_) => return Some(Answer::Refused("no_credit".into())),
            None => {}
        }
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => Some(Answer::Refused("cooldown".into())),
            1 => None,
            _ => {
                if let Some(u) = &self.unresolved {
                    assert_eq!(
                        u, &p.key,
                        "a second Reset Credit was spent while an earlier spend was unresolved"
                    );
                }
                self.spent_by.insert(p.offer.credit.clone(), p.key.clone());
                self.unresolved = Some(p.key.clone());
                (tc.draw(gs::booleans())).then_some(Answer::Done)
            }
        }
    }

    fn restart(&mut self) {
        self.state = None;
        if let Some(p) = self.stored.clone() {
            let (next, effect) = step(None, SpendEvent::Restored(p));
            assert_eq!(effect, Effect::None);
            self.state = next;
        }
    }
}

// Requirement (spec #63, #64, line 238): no request before Reset now; the key is stored before the
// request and reused until a final answer, across Cancel, a new Confirm and restarts; so a credit
// is never spent under a second key while the first spend's outcome is unknown.
#[hegel::test(test_cases = 3000)]
fn never_a_second_spend_while_one_is_unresolved(tc: TestCase) {
    let mut w = World {
        state: None,
        stored: None,
        spent_by: HashMap::new(),
        unresolved: None,
        keys: 0,
    };
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(60));
    for _ in 0..steps {
        let event = match tc.draw(gs::integers::<u8>().max_value(7)) {
            0 => SpendEvent::UseCredit,
            1 => {
                if tc.draw(gs::booleans()) {
                    let n = tc.draw(gs::integers::<usize>().max_value(3));
                    SpendEvent::Listed(Ok((0..n).map(|_| offer(&tc)).collect()))
                } else {
                    SpendEvent::Listed(Err(Answer::NoAnswer("HTTP 503".into())))
                }
            }
            2 => SpendEvent::Select(tc.draw(gs::integers::<usize>().max_value(3))),
            3 => {
                w.keys += 1;
                SpendEvent::Confirm {
                    fresh: SpendKey::new(format!("k{}", w.keys)).unwrap(),
                }
            }
            4 => SpendEvent::Cancel,
            5 => SpendEvent::Retry,
            6 => {
                w.restart();
                continue;
            }
            _ => SpendEvent::Answer(Answer::NoAnswer("late".into())),
        };
        w.apply(&tc, event);
        if w.stored.is_some() {
            assert!(
                matches!(
                    w.state,
                    Some(Spend::Spending { .. } | Spend::Failed { .. } | Spend::Held { .. })
                ),
                "a stored spend is not shown: {:?}",
                w.state
            );
        }
    }
}

// Requirement (ticket #27 AC 1): cancelling the confirm panel sends nothing, whatever comes after
// until the next Use credit.
#[hegel::test(test_cases = 500)]
fn cancel_before_confirm_sends_nothing(tc: TestCase) {
    let (s, _) = step(None, SpendEvent::UseCredit);
    let (s, _) = step(s, SpendEvent::Listed(Ok(vec![offer(&tc)])));
    let (mut s, e) = step(s, SpendEvent::Cancel);
    assert_eq!(e, Effect::None);
    for n in 0..tc.draw(gs::integers::<usize>().max_value(20)) {
        let ev = match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => SpendEvent::Confirm {
                fresh: SpendKey::new(format!("k{n}")).unwrap(),
            },
            1 => SpendEvent::Retry,
            2 => SpendEvent::Answer(Answer::Done),
            _ => SpendEvent::Select(0),
        };
        let (next, e) = step(s, ev);
        assert_eq!(e, Effect::None, "a cancelled panel produced {e:?}");
        s = next;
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

// Requirement (spec line 238, ticket #27 review P1): the pending spend survives a restart (the store
// is closed and reopened), a second spend under another key is not stored over it, and a final
// answer clears it.
#[test]
fn pending_spend_survives_reopen_until_cleared() {
    use headroom_core::{AccountId, Store};
    let dir = std::env::temp_dir().join(format!("hr-pending-{}", std::process::id()));
    let path = dir.join("state.sqlite3");
    let _ = std::fs::remove_dir_all(&dir);
    let id = AccountId::new("claude:org-1");
    let p = Pending {
        key: SpendKey::new("k1").unwrap(),
        offer: Offer {
            kind: CreditKind::Weekly,
            org: Some("o".into()),
            credit: "g1".into(),
            count: 2,
            ends_at: Some(9),
        },
    };
    Store::open(&path).unwrap().put_pending_spend(&id, &p).unwrap();
    let store = Store::open(&path).unwrap();
    assert_eq!(store.pending_spends().unwrap(), vec![(id.clone(), p.clone())]);
    let other = Pending {
        key: SpendKey::new("k2").unwrap(),
        ..p.clone()
    };
    assert!(
        store.put_pending_spend(&id, &other).is_err(),
        "a second key replaced the pending spend"
    );
    assert!(
        store.put_pending_spend(&id, &p).is_ok(),
        "storing the same spend again failed"
    );
    store.clear_pending_spend(&id).unwrap();
    assert!(Store::open(&path).unwrap().pending_spends().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

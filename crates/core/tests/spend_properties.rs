//! Property tests (Hegel) for the Reset Credit spend lifecycle (ticket #27; spec "Reset Credits",
//! stories 63-65, line 238). A fake Provider applies, refuses or loses each spend request; the app
//! may restart at any point (memory lost, its state store kept). The oracle is the test's own record
//! of what the fake Provider did and which settled (2xx final) answers it delivered; nothing the code
//! under test does (its Clear effect included) changes it. Across random event sequences: nothing is
//! sent before the user confirms, and no request goes out under a second key while the first key's
//! spend has not been settled, so a credit is never spent under two keys.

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

/// What the fake Provider does with one request.
enum Reply {
    /// Delivered to the app.
    Answer(Answer),
    /// Lost: the app sees a timeout, or restarts before any answer.
    Lost,
}

struct World {
    /// The app: its in-memory lifecycle and its state store (written and deleted by the effects
    /// `step` asks for, as reset_spend does).
    state: Option<Spend>,
    stored: Option<Pending>,
    /// The oracle (only the fake Provider and the settled answers it delivered change these).
    /// Which credit each key spent.
    applied: HashMap<SpendKey, String>,
    /// The key of the first request whose spend has not been settled by a delivered 2xx final answer.
    open: Option<SpendKey>,
    keys: usize,
}

impl World {
    fn apply(&mut self, tc: &TestCase, event: SpendEvent) {
        let user_send = matches!(event, SpendEvent::Confirm { .. } | SpendEvent::Retry);
        // Liveness (spec #63/#64): Reset now on the confirm panel sends the selected credit under
        // the fresh key; Reset now or Try again on a stored pending spend sends it again under
        // its stored key.
        let must_send = match (&self.state, &event) {
            (
                Some(Spend::Armed {
                    offers,
                    selected: Some(i),
                }),
                SpendEvent::Confirm { fresh },
            ) => Some(Pending {
                key: fresh.clone(),
                offer: offers[*i].clone(),
            }),
            (Some(Spend::Held { pending }), SpendEvent::Confirm { .. } | SpendEvent::Retry)
            | (Some(Spend::Failed { pending, .. }), SpendEvent::Retry) => {
                assert_eq!(self.stored.as_ref(), Some(pending), "a held spend that is not stored");
                Some(pending.clone())
            }
            _ => None,
        };
        let (next, effect) = step(self.state.take(), event);
        self.state = next;
        if let Some(want) = must_send {
            assert_eq!(
                effect,
                Effect::Send(want),
                "Reset now or Try again sent nothing or the wrong spend"
            );
        }
        match effect {
            Effect::Send(p) => {
                assert!(user_send, "a request was sent without Reset now or Try again");
                match &self.open {
                    Some(k) => assert_eq!(
                        k, &p.key,
                        "a request under a new key while the spend of {k:?} was not settled"
                    ),
                    None => self.open = Some(p.key.clone()),
                }
                self.stored = Some(p.clone());
                match self.provider(tc, &p) {
                    Reply::Answer(a) => {
                        let settled = matches!(a, Answer::Done | Answer::Refused(_));
                        self.apply(tc, SpendEvent::Answer(a));
                        if settled && self.open.as_ref() == Some(&p.key) {
                            self.open = None;
                        }
                    }
                    Reply::Lost if tc.draw(gs::booleans()) => self.restart(),
                    Reply::Lost => self.apply(tc, SpendEvent::Answer(Answer::Unsettled("timeout".into()))),
                }
            }
            Effect::Clear => self.stored = None,
            Effect::None | Effect::List | Effect::ReadAgain => {}
        }
    }

    fn unsettled(tc: &TestCase) -> Reply {
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => Reply::Lost,
            1 => Reply::Answer(Answer::Unsettled("HTTP 401, the login was refused".into())),
            2 => Reply::Answer(Answer::Unsettled("HTTP 409: Claude answered reset_unconfirmed".into())),
            _ => Reply::Answer(Answer::Unsettled("HTTP 503".into())),
        }
    }

    /// The fake Provider. A key that already spent answers done (already redeemed) or an
    /// unsettled answer (lost, 401 after its token expired, a 4xx reset_unconfirmed, 5xx), never a
    /// settled refusal. A new key spends its credit or not, and its answer may be anything.
    fn provider(&mut self, tc: &TestCase, p: &Pending) -> Reply {
        if self.applied.contains_key(&p.key) {
            return match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => Reply::Answer(Answer::Done),
                _ => Self::unsettled(tc),
            };
        }
        if self.applied.values().any(|c| *c == p.offer.credit) {
            return Reply::Answer(Answer::Refused("no_credit".into()));
        }
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => Reply::Answer(Answer::Refused("cooldown".into())),
            1 => Self::unsettled(tc),
            _ => {
                // No second credit while a spend is unsettled: apply() already asserted that this
                // key is the open one, so that check carries the guarantee.
                self.applied.insert(p.key.clone(), p.offer.credit.clone());
                if tc.draw(gs::booleans()) {
                    Reply::Answer(Answer::Done)
                } else {
                    Self::unsettled(tc)
                }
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

// Requirement (spec #63, #64, line 238; review-spend-closure P1 2): no request before Reset now;
// the key is stored before the request and reused until a settled answer, across unsettled
// refusals, Cancel, a new Confirm and restarts; so a credit is never spent under a second key.
#[hegel::test(test_cases = 3000)]
fn never_a_second_key_while_a_spend_is_unsettled(tc: TestCase) {
    let mut w = World {
        state: None,
        stored: None,
        applied: HashMap::new(),
        open: None,
        keys: 0,
    };
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(60));
    for _ in 0..steps {
        let event = match tc.draw(gs::integers::<u8>().max_value(8)) {
            0 => SpendEvent::UseCredit,
            1 => {
                if tc.draw(gs::booleans()) {
                    let n = tc.draw(gs::integers::<usize>().max_value(3));
                    SpendEvent::Listed(Ok((0..n).map(|_| offer(&tc)).collect()))
                } else {
                    SpendEvent::Listed(Err(Answer::Unsettled("HTTP 503".into())))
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
            7 => SpendEvent::Collapse,
            _ => SpendEvent::Answer(Answer::Unsettled("late".into())),
        };
        w.apply(&tc, event);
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

// Requirement (one row per Reset Credit, each with Use behind the confirm step; spec #63): listing
// the credits arms nothing, Reset now sends only the credit whose Use was pressed, and Cancel on
// its confirm step goes back to the list with nothing sent.
#[hegel::test(test_cases = 500)]
fn reset_now_spends_only_the_row_whose_use_was_pressed(tc: TestCase) {
    let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let offers: Vec<Offer> = (0..n)
        .map(|i| Offer {
            credit: format!("c{i}"),
            ..offer(&tc)
        })
        .collect();
    let (s, _) = step(None, SpendEvent::UseCredit);
    let (s, _) = step(s, SpendEvent::Listed(Ok(offers.clone())));
    let (s, e) = step(
        s,
        SpendEvent::Confirm {
            fresh: SpendKey::new("k0").unwrap(),
        },
    );
    assert_eq!(e, Effect::None, "Reset now with no row's Use pressed sent a spend");
    let i = tc.draw(gs::integers::<usize>().max_value(n - 1));
    let (s, _) = step(s, SpendEvent::Select(i));
    let (s, e) = step(s, SpendEvent::Cancel);
    assert_eq!(e, Effect::None, "Cancel on the confirm step produced {e:?}");
    assert!(s.is_some(), "Cancel on the confirm step closed the list");
    let j = tc.draw(gs::integers::<usize>().max_value(n - 1));
    let (s, _) = step(s, SpendEvent::Select(j));
    let key = SpendKey::new("k1").unwrap();
    let (_, e) = step(s, SpendEvent::Confirm { fresh: key.clone() });
    assert_eq!(
        e,
        Effect::Send(Pending {
            key,
            offer: offers[j].clone()
        }),
        "Reset now did not spend the chosen row's credit"
    );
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

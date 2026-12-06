//! Property tests (Hegel) for the refresh scheduler (ticket #6): the lifecycle transition
//! function, the backoff rule, tightest-window selection and one refresh round over fake Providers.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use headroom_core::refresh::{
    BACKOFF_CAP_SECS, Engine, Event, Lifecycle, LoginFingerprint, Outcome, Trigger, backoff_secs, round, step, tightest,
};
use headroom_core::{
    AccountSnapshot, AccountSource, AccountStatus, DetectedAccount, DetectionError, HttpTransport, Percent, Provider,
    ProviderError, ProviderId, RecordedTransport, Secret, SignInMethod, UnixTime, UsageReport, UsageWindow,
};
use hegel::TestCase;
use hegel::generators as gs;

fn draw_trigger(tc: &TestCase) -> Trigger {
    tc.draw(gs::sampled_from(vec![
        Trigger::Scheduled,
        Trigger::PopupOpen,
        Trigger::RefreshNow,
    ]))
}

fn draw_outcome(tc: &TestCase) -> Outcome {
    match tc.draw(gs::integers::<u8>().max_value(4)) {
        0 => Outcome::Read,
        1 => Outcome::RateLimited {
            retry_after_secs: tc.draw(gs::optional(gs::integers::<u64>().max_value(10_000))),
        },
        2 => Outcome::LoginBroken,
        3 => Outcome::UnexpectedResponse,
        _ => Outcome::Network,
    }
}

// Requirement (spec, Refresh scheduler): while login broken, no read is issued until the login
// changes or the user chooses Refresh now; and at most one read is in flight per Account.
#[hegel::test(test_cases = 1000)]
fn no_read_while_login_broken_or_while_reading(tc: TestCase) {
    let mut state = Lifecycle::Idle { last_read: None };
    let mut now = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(40));
    for _ in 0..steps {
        now += tc.draw(gs::integers::<i64>().min_value(0).max_value(4000));
        let event = if tc.draw(gs::booleans()) {
            Event::Due {
                trigger: draw_trigger(&tc),
                now: UnixTime(now),
                login: LoginFingerprint::from_raw(tc.draw(gs::integers::<u64>().max_value(2))),
            }
        } else {
            Event::Finished {
                outcome: draw_outcome(&tc),
                now: UnixTime(now),
            }
        };
        let s = step(state, event);
        if s.read {
            match (state, event) {
                (Lifecycle::LoginBroken { login: broken, .. }, Event::Due { trigger, login, .. }) => assert!(
                    trigger == Trigger::RefreshNow || login != broken,
                    "read while login broken: {state:?} {event:?}"
                ),
                (Lifecycle::Reading { .. }, _) => panic!("second read while one is in flight: {event:?}"),
                (Lifecycle::BackingOff { until, .. }, Event::Due { now, .. }) => {
                    assert!(now >= until, "read before backoff ended: {state:?} {event:?}")
                }
                _ => {}
            }
            assert!(matches!(s.next, Lifecycle::Reading { .. }), "{s:?}");
        }
        state = s.next;
    }
}

// Requirement (spec): HTTP 429 waits max(Retry-After, 5 min × 2^(n−1)), capped at 60 minutes:
// never shorter than Retry-After (up to the cap) and never longer than 60 minutes.
#[hegel::test(test_cases = 1000)]
fn backoff_respects_retry_after_and_cap(tc: TestCase) {
    let strikes = tc.draw(gs::integers::<u32>().min_value(1).max_value(80));
    let retry_after = tc.draw(gs::optional(gs::integers::<u64>()));
    let wait = backoff_secs(strikes, retry_after);
    assert!(wait <= BACKOFF_CAP_SECS, "{wait} > cap");
    assert!(
        wait >= retry_after.unwrap_or(0).min(BACKOFF_CAP_SECS),
        "{wait} < Retry-After {retry_after:?}"
    );
    let exp = 300u128 << (strikes - 1).min(64);
    assert!(
        u128::from(wait) >= exp.min(u128::from(BACKOFF_CAP_SECS)),
        "{wait} < 5 min × 2^(n−1)"
    );
    // The transition function applies the same wait.
    let now = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let login = LoginFingerprint::from_raw(0);
    let s = step(
        Lifecycle::Reading {
            strikes: strikes - 1,
            login,
        },
        Event::Finished {
            outcome: Outcome::RateLimited {
                retry_after_secs: retry_after,
            },
            now: UnixTime(now),
        },
    );
    let Lifecycle::BackingOff { until, strikes: n, .. } = s.next else {
        panic!("429 did not back off: {s:?}");
    };
    assert_eq!(n, strikes);
    assert_eq!(until.0 - now, wait as i64);
    // No read before `until`, for any trigger.
    let early = tc.draw(gs::integers::<i64>().min_value(now).max_value(until.0 - 1));
    let due = step(
        s.next,
        Event::Due {
            trigger: draw_trigger(&tc),
            now: UnixTime(early),
            login,
        },
    );
    assert!(!due.read, "read at {early} before {until:?}");
}

fn window(i: usize, pct: f64, reset: Option<i64>) -> UsageWindow {
    UsageWindow {
        id: format!("w{i}"),
        label: format!("w{i}"),
        percent_used: Percent::clamped(pct).expect("finite"),
        resets_at: reset.map(UnixTime),
        duration_secs: None,
    }
}

// Requirement (spec): the tightest Usage Window is the highest percent used among Accounts with a
// fresh reading whose Window Reset has not passed; ties go to the sooner Window Reset.
#[hegel::test(test_cases = 1000)]
fn tightest_picks_max_and_breaks_ties_by_sooner_reset(tc: TestCase) {
    let now = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let n_accounts = tc.draw(gs::integers::<usize>().max_value(4));
    let mut accounts = Vec::new();
    let mut k = 0;
    for a in 0..n_accounts {
        let ok = tc.draw(gs::booleans());
        let ws: Vec<(u8, Option<i64>)> = tc.draw(gs::vecs(gs::tuples2(
            // Few distinct percents so ties happen.
            gs::integers::<u8>().max_value(4),
            gs::optional(gs::integers::<i64>().min_value(now - 100).max_value(now + 100)),
        )));
        let windows = ws
            .iter()
            .map(|(p, r)| {
                k += 1;
                window(k, f64::from(*p) * 25.0, *r)
            })
            .collect();
        let report = UsageReport {
            subscription: None,
            windows,
            balances: Vec::new(),
            reset_credits: None,
        };
        accounts.push(AccountSnapshot {
            id: format!("codex:{a}"),
            provider: ProviderId::Codex,
            source: AccountSource::Detected,
            label: format!("{a}"),
            status: if ok {
                AccountStatus::Ok(report)
            } else {
                AccountStatus::Failed(ProviderError::LoginBroken {
                    provider: ProviderId::Codex,
                    reason: "HTTP 401".into(),
                })
            },
        });
    }
    // Oracle: every eligible window, sorted by (percent desc, reset asc with none last).
    let mut eligible: Vec<&UsageWindow> = accounts
        .iter()
        .filter_map(|a| match &a.status {
            AccountStatus::Ok(r) => Some(r.windows.iter()),
            _ => None,
        })
        .flatten()
        .filter(|w| w.resets_at.is_none_or(|r| r.0 > now))
        .collect();
    eligible.sort_by(|a, b| {
        b.percent_used.value().total_cmp(&a.percent_used.value()).then(
            a.resets_at
                .map_or(i64::MAX, |t| t.0)
                .cmp(&b.resets_at.map_or(i64::MAX, |t| t.0)),
        )
    });
    let got = tightest(&accounts, UnixTime(now)).map(|(_, w)| w);
    match (got, eligible.first()) {
        (None, None) => {}
        (Some(g), Some(want)) => {
            assert_eq!(g.percent_used, want.percent_used, "{g:?} vs {want:?}");
            assert_eq!(g.resets_at, want.resets_at, "{g:?} vs {want:?}");
        }
        (g, w) => panic!("got {g:?}, want {w:?}"),
    }
}

/// A fake Provider: one Detected Account per entry, each answering with a fixed result.
struct Fake {
    accounts: Vec<(String, Result<UsageReport, ProviderError>)>,
    reads: Vec<AtomicUsize>,
}

impl Fake {
    fn new(accounts: Vec<(String, Result<UsageReport, ProviderError>)>) -> Self {
        let reads = accounts.iter().map(|_| AtomicUsize::new(0)).collect();
        Self { accounts, reads }
    }
}

impl Provider for Fake {
    fn id(&self) -> ProviderId {
        ProviderId::Codex
    }
    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[]
    }
    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError> {
        Ok(self
            .accounts
            .iter()
            .map(|(id, _)| DetectedAccount {
                provider: ProviderId::Codex,
                label: id.clone(),
                provider_account_id: Some(id.clone()),
                source: PathBuf::from("/fake"),
                access_token: Secret::new("t"),
                expires_at: None,
            })
            .collect())
    }
    fn read_usage(
        &self,
        account: &DetectedAccount,
        _http: &dyn HttpTransport,
        _now: UnixTime,
    ) -> Result<UsageReport, ProviderError> {
        let i = self
            .accounts
            .iter()
            .position(|(id, _)| *id == account.label)
            .expect("known");
        self.reads[i].fetch_add(1, Ordering::SeqCst);
        self.accounts[i].1.clone()
    }
}

fn draw_result(tc: &TestCase, pct: f64) -> Result<UsageReport, ProviderError> {
    let p = ProviderId::Codex;
    match tc.draw(gs::integers::<u8>().max_value(4)) {
        0 => Err(ProviderError::UnexpectedResponse {
            provider: p,
            url: "u".into(),
            reason: "HTTP 500".into(),
        }),
        1 => Err(ProviderError::BackingOff {
            provider: p,
            retry_after_secs: Some(600),
        }),
        2 => Err(ProviderError::LoginBroken {
            provider: p,
            reason: "HTTP 401".into(),
        }),
        3 => Err(ProviderError::Network {
            provider: p,
            url: "u".into(),
            reason: "refused".into(),
        }),
        _ => Ok(UsageReport {
            subscription: None,
            windows: vec![window(0, pct, None)],
            balances: Vec::new(),
            reset_credits: None,
        }),
    }
}

// Requirements (ticket #6): one Account failing (500, changed shape, 429, 401, network) leaves the
// others reading normally; opening the popup five times in 10 seconds sends at most one read per
// Account; a scheduled refresh reads every Account not backing off or login broken.
#[hegel::test(test_cases = 300)]
fn rounds_isolate_failures_and_popup_opens_send_at_most_one_read(tc: TestCase) {
    let failing = Fake::new(vec![("bad".into(), draw_result(&tc, 0.0))]);
    let good = Fake::new(vec![(
        "good".into(),
        Ok(UsageReport {
            subscription: None,
            windows: vec![window(0, 42.0, None)],
            balances: Vec::new(),
            reset_credits: None,
        }),
    )]);
    let providers: [&dyn Provider; 2] = [&failing, &good];
    let engine = Mutex::new(Engine::new(None));
    let http = RecordedTransport::new();
    let t0 = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let at = |t: i64| move || UnixTime(t);
    let first = round(&engine, &providers, &http, Trigger::Scheduled, &at(t0));
    assert_eq!(good.reads[0].load(Ordering::SeqCst), 1);
    assert_eq!(failing.reads[0].load(Ordering::SeqCst), 1);
    let good_snap = first
        .snapshot
        .accounts
        .iter()
        .find(|a| a.id == "codex:good")
        .expect("good shown");
    assert!(matches!(good_snap.status, AccountStatus::Ok(_)), "{good_snap:?}");
    // Five popup opens within 10 seconds, starting 31 s after the read: at most one more read each.
    for i in 0..5 {
        round(&engine, &providers, &http, Trigger::PopupOpen, &at(t0 + 31 + i * 2));
    }
    assert!(good.reads[0].load(Ordering::SeqCst) <= 2);
    assert!(failing.reads[0].load(Ordering::SeqCst) <= 2);
    // The next scheduled refresh still reads the good Account.
    let before = good.reads[0].load(Ordering::SeqCst);
    let last = round(&engine, &providers, &http, Trigger::Scheduled, &at(t0 + 300));
    assert_eq!(good.reads[0].load(Ordering::SeqCst), before + 1);
    let good_snap = last
        .snapshot
        .accounts
        .iter()
        .find(|a| a.id == "codex:good")
        .expect("good shown");
    assert!(matches!(good_snap.status, AccountStatus::Ok(_)), "{good_snap:?}");
    assert!(last.generation > first.generation);
    assert!(http.requests().is_empty());
}

// Requirement (#21, "Login expired · Nh ago"): a read that ends login-broken records when it ended,
// and that time stays while later refreshes leave the login broken.
#[hegel::test(test_cases = 500)]
fn login_broken_records_when_it_broke(tc: TestCase) {
    let login = LoginFingerprint::from_raw(tc.draw(gs::integers::<u64>()));
    let at = UnixTime(tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40)));
    let broke = step(
        Lifecycle::Reading { strikes: 0, login },
        Event::Finished {
            outcome: Outcome::LoginBroken,
            now: at,
        },
    );
    assert_eq!(broke.next, Lifecycle::LoginBroken { login, since: at });
    let later = UnixTime(at.0 + tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 30)));
    let trigger = tc.draw(gs::sampled_from(vec![Trigger::Scheduled, Trigger::PopupOpen]));
    let kept = step(
        broke.next,
        Event::Due {
            trigger,
            now: later,
            login,
        },
    );
    assert_eq!(kept.next, Lifecycle::LoginBroken { login, since: at });
}

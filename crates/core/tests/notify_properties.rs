//! Property tests (Hegel) for the notification rules (ticket #20): thresholds, Window Resets,
//! Renewal Dates and broken logins against the notification ledger in a real state store.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::NaiveDate;
use headroom_core::notify::{Alert, AlertKind, Notifier, Rules, unsent};
use headroom_core::{
    AccountId, AccountSnapshot, AccountSource, AccountStatus, CivilDate, Percent, ProviderError, ProviderId,
    Recurrence, RenewalDate, RenewalSchedule, Snapshot, Store, UnixTime, UsageReport, UsageWindow,
};
use hegel::TestCase;
use hegel::generators as gs;

const ACCOUNT: &str = "codex:acct";

struct TempDb(PathBuf);

impl TempDb {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "headroom-notify-prop-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }
    fn open(&self) -> Store {
        Store::open(&self.0.join("state.sqlite3")).expect("open temp store")
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn pct(v: f64) -> Percent {
    Percent::clamped(v).expect("finite")
}

fn rules(lead: u16) -> Rules {
    Rules {
        thresholds: vec![pct(80.0), pct(95.0)],
        renewal_lead_days: lead,
    }
}

fn today() -> CivilDate {
    CivilDate::new(2026, 1, 1).expect("valid")
}

/// One Account's status at one read.
#[derive(Clone, Debug)]
enum Read {
    Window { percent: f64, resets_at: i64 },
    LoginBroken,
    Network,
}

fn snapshot(at: i64, read: &Read) -> Snapshot {
    let status = match read {
        Read::Window { percent, resets_at } => AccountStatus::Ok(UsageReport {
            subscription: None,
            windows: vec![UsageWindow {
                id: "codex:primary".into(),
                label: "5-hour".into(),
                percent_used: pct(*percent),
                resets_at: Some(UnixTime(*resets_at)),
                duration_secs: Some(18_000),
            }],
            balances: Vec::new(),
            reset_credits: None,
        }),
        Read::LoginBroken => AccountStatus::Failed(ProviderError::LoginBroken {
            provider: ProviderId::Codex,
            reason: "HTTP 401".into(),
        }),
        Read::Network => AccountStatus::Failed(ProviderError::Network {
            provider: ProviderId::Codex,
            url: "https://chatgpt.com/backend-api/wham/usage".into(),
            reason: "offline".into(),
        }),
    };
    Snapshot {
        taken_at: UnixTime(at),
        accounts: vec![AccountSnapshot {
            id: ACCOUNT.into(),
            provider: ProviderId::Codex,
            source: AccountSource::Detected,
            label: "me@example.com".into(),
            status,
        }],
    }
}

/// Runs the reads through a Notifier and the ledger; returns what was posted.
fn run(notifier: &mut Notifier, store: &Store, reads: &[(i64, Read)]) -> Vec<Alert> {
    let mut posted = Vec::new();
    for (at, read) in reads {
        let alerts = notifier.observe(&snapshot(*at, read), &[], &rules(3), today());
        posted.extend(unsent(store, alerts, UnixTime(*at)).expect("ledger"));
    }
    posted
}

/// Readings over `cycles` window cycles. Cycle i ends at its Window Reset `ends[i]`; reads in it
/// happen before that. `jitter` moves each reading's reported reset by up to that many seconds;
/// `rising` keeps the percent non-decreasing within a cycle.
fn draw_cycles(tc: &TestCase, jitter: i64, rising: bool) -> (Vec<(i64, Read, usize)>, Vec<i64>) {
    let cycles = tc.draw(gs::integers::<usize>().min_value(1).max_value(5));
    let mut start = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let mut reads = Vec::new();
    let mut ends = Vec::new();
    for i in 0..cycles {
        let len = tc.draw(gs::integers::<i64>().min_value(3_600).max_value(7 * 86_400));
        let end = start + len;
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(8));
        let mut times: Vec<i64> = (0..n)
            .map(|_| tc.draw(gs::integers::<i64>().min_value(start).max_value(end - 1)))
            .collect();
        times.sort();
        let mut floor = 0.0;
        for at in times {
            let mut percent = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0));
            if rising {
                percent = percent.max(floor);
                floor = percent;
            }
            let j = tc.draw(gs::integers::<i64>().min_value(-jitter).max_value(jitter));
            reads.push((
                at,
                Read::Window {
                    percent,
                    resets_at: end + j,
                },
                i,
            ));
        }
        ends.push(end);
        start = end;
    }
    (reads, ends)
}

/// Expected Threshold notifications: one per threshold per cycle in which some reading reached it.
fn expected_thresholds(reads: &[(i64, Read, usize)]) -> BTreeSet<(usize, u32)> {
    let mut out = BTreeSet::new();
    for (_, r, cycle) in reads {
        if let Read::Window { percent, .. } = r {
            for t in [80u32, 95] {
                if *percent >= t as f64 {
                    out.insert((*cycle, t));
                }
            }
        }
    }
    out
}

/// Posts per (cycle, threshold), with the cycle found from the read that posted.
fn posted_thresholds(notifier: &mut Notifier, store: &Store, reads: &[(i64, Read, usize)]) -> Vec<(usize, u32)> {
    let mut out = Vec::new();
    for (at, read, cycle) in reads {
        let alerts = notifier.observe(&snapshot(*at, read), &[], &rules(3), today());
        for a in unsent(store, alerts, UnixTime(*at)).expect("ledger") {
            if let AlertKind::Threshold { threshold, .. } = a.kind {
                out.push((*cycle, threshold.value() as u32));
            }
        }
    }
    out
}

// Requirement (spec, Notifications; user story 57): each threshold notifies exactly once per window
// cycle in which a reading reaches it, and replaying the same reads after a restart (ledger kept,
// Notifier rebuilt from the last Snapshot or from nothing) posts nothing new.
#[hegel::test(test_cases = 300)]
fn thresholds_once_per_cycle_and_replay_posts_nothing(tc: TestCase) {
    let (reads, _) = draw_cycles(&tc, 0, false);
    let db = TempDb::new();
    let store = db.open();
    let mut n = Notifier::new(None);
    let got = posted_thresholds(&mut n, &store, &reads);
    let set: BTreeSet<_> = got.iter().copied().collect();
    assert_eq!(set.len(), got.len(), "a threshold posted twice in one cycle: {got:?}");
    assert_eq!(set, expected_thresholds(&reads));

    // Restart: a fresh store handle on the same file, Notifier from the last Snapshot or nothing.
    drop(store);
    let store = db.open();
    let last = reads.last().map(|(at, r, _)| snapshot(*at, r));
    let mut n = if tc.draw(gs::booleans()) {
        Notifier::new(last.as_ref())
    } else {
        Notifier::new(None)
    };
    let plain: Vec<(i64, Read)> = reads.iter().map(|(a, r, _)| (*a, r.clone())).collect();
    let again = run(&mut n, &store, &plain);
    assert!(again.is_empty(), "replay posted {again:?}");
}

// Requirement: a Provider whose reported Window Reset moves by seconds between reads (now + seconds
// left) still gets each threshold once per cycle while usage rises.
#[hegel::test(test_cases = 300)]
fn thresholds_once_per_cycle_with_jittered_reset_times(tc: TestCase) {
    let (reads, _) = draw_cycles(&tc, 30, true);
    let db = TempDb::new();
    let store = db.open();
    let got = posted_thresholds(&mut Notifier::new(None), &store, &reads);
    let set: BTreeSet<_> = got.iter().copied().collect();
    assert_eq!(set.len(), got.len(), "a threshold posted twice in one cycle: {got:?}");
    assert_eq!(set, expected_thresholds(&reads));
}

// Requirement (spec): a Window Reset (a reading after the previous Window Reset time shows the
// window emptied) notifies once per cycle, and a replay posts nothing new.
#[hegel::test(test_cases = 300)]
fn window_reset_once_per_cycle(tc: TestCase) {
    let (reads, _) = draw_cycles(&tc, 0, false);
    // Oracle: consecutive readings in different cycles where the later one is lower.
    let mut expected = BTreeSet::new();
    for pair in reads.windows(2) {
        let ((_, Read::Window { percent: p, .. }, c0), (_, Read::Window { percent: q, .. }, c1)) = (&pair[0], &pair[1])
        else {
            unreachable!("only window reads drawn")
        };
        if c1 > c0 && q < p {
            expected.insert(*c0);
        }
    }
    let db = TempDb::new();
    let store = db.open();
    let mut n = Notifier::new(None);
    let mut got = Vec::new();
    let mut prev_cycle = None;
    for (at, read, cycle) in &reads {
        let alerts = n.observe(&snapshot(*at, read), &[], &rules(3), today());
        for a in unsent(&store, alerts, UnixTime(*at)).expect("ledger") {
            if matches!(a.kind, AlertKind::WindowReset { .. }) {
                got.push(prev_cycle.expect("a reset needs an earlier reading"));
            }
        }
        prev_cycle = Some(*cycle);
    }
    let set: BTreeSet<usize> = got.iter().copied().collect();
    assert_eq!(set.len(), got.len(), "a Window Reset posted twice: {got:?}");
    assert_eq!(set, expected);
    let plain: Vec<(i64, Read)> = reads.iter().map(|(a, r, _)| (*a, r.clone())).collect();
    assert!(run(&mut Notifier::new(None), &store, &plain).is_empty());
}

// Requirement (spec): an Account's login becoming broken notifies once per transition from working
// to broken; other failures change nothing; a replay posts nothing new.
#[hegel::test(test_cases = 300)]
fn login_broken_once_per_transition(tc: TestCase) {
    let n_reads = tc.draw(gs::integers::<usize>().min_value(1).max_value(30));
    let mut at = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let mut reads = Vec::new();
    for _ in 0..n_reads {
        at += tc.draw(gs::integers::<i64>().min_value(1).max_value(4_000));
        let read = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => Read::Window {
                percent: 10.0,
                resets_at: 1 << 50,
            },
            1 => Read::LoginBroken,
            _ => Read::Network,
        };
        reads.push((at, read));
    }
    let mut expected = 0;
    let mut working = None;
    for (_, r) in &reads {
        match r {
            Read::Window { .. } => working = Some(true),
            Read::LoginBroken => {
                if working == Some(true) {
                    expected += 1;
                }
                working = Some(false);
            }
            Read::Network => {}
        }
    }
    let db = TempDb::new();
    let store = db.open();
    let posted = run(&mut Notifier::new(None), &store, &reads);
    let broken = posted.iter().filter(|a| a.kind == AlertKind::LoginBroken).count();
    assert_eq!(broken, expected);
    // Replay from the same start (ledger kept), and a restart from the stored last Snapshot that
    // reads the same answer again.
    assert!(run(&mut Notifier::new(None), &store, &reads).is_empty());
    let last = &reads[reads.len() - 1..];
    let stored = snapshot(last[0].0, &last[0].1);
    assert!(run(&mut Notifier::new(Some(&stored)), &store, last).is_empty());
}

fn naive(d: CivilDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(d.year(), d.month() as u32, d.day() as u32).expect("valid")
}

fn civil(d: NaiveDate) -> CivilDate {
    use chrono::Datelike;
    CivilDate::new(d.year(), d.month() as u8, d.day() as u8).expect("valid")
}

// Requirement (spec): a Renewal Date notifies once when it is N days away (or less, for a date set
// closer than N) and once on the day, per renewal cycle, checked once a day or many times a day.
#[hegel::test(test_cases = 200)]
fn renewal_soon_and_on_the_day_once_per_cycle(tc: TestCase) {
    let lead = tc.draw(gs::integers::<u16>().max_value(10));
    let start = NaiveDate::from_ymd_opt(2026, 1, 1).expect("valid")
        + chrono::Days::new(tc.draw(gs::integers::<u64>().max_value(400)));
    let anchor = start + chrono::Days::new(tc.draw(gs::integers::<u64>().max_value(60)));
    let recurrence = tc.draw(gs::sampled_from(vec![
        Recurrence::Once,
        Recurrence::Monthly,
        Recurrence::Yearly,
    ]));
    let days = tc.draw(gs::integers::<u64>().min_value(1).max_value(120));
    let checks = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
    let renewal = RenewalDate {
        account_id: AccountId::new(ACCOUNT),
        schedule: RenewalSchedule {
            anchor: civil(anchor),
            recurrence,
        },
    };
    let db = TempDb::new();
    let store = db.open();
    let mut n = Notifier::new(None);
    let empty = Snapshot {
        taken_at: UnixTime(0),
        accounts: Vec::new(),
    };
    let mut soon = Vec::new();
    let mut on_day = Vec::new();
    for d in 0..days {
        let today = start + chrono::Days::new(d);
        for _ in 0..checks {
            let alerts = n.observe(&empty, std::slice::from_ref(&renewal), &rules(lead), civil(today));
            for a in unsent(&store, alerts, UnixTime(0)).expect("ledger") {
                match a.kind {
                    AlertKind::RenewalSoon { date, days } => {
                        assert_eq!((naive(date) - today).num_days(), days);
                        assert!(days >= 1 && days <= i64::from(lead));
                        soon.push(date);
                    }
                    AlertKind::RenewalToday { date } => {
                        assert_eq!(naive(date), today);
                        on_day.push(date);
                    }
                    other => panic!("unexpected alert {other:?}"),
                }
            }
        }
    }
    // Oracle: the occurrences (chrono month arithmetic from the anchor) inside the checked days.
    let end = start + chrono::Days::new(days - 1);
    let step = match recurrence {
        Recurrence::Once => 0,
        Recurrence::Monthly => 1,
        Recurrence::Yearly => 12,
    };
    let mut occurrences = Vec::new();
    for k in 0.. {
        let Some(d) = anchor.checked_add_months(chrono::Months::new(k * step)) else {
            break;
        };
        if d > end + chrono::Days::new(u64::from(lead)) {
            break;
        }
        occurrences.push(d);
        if step == 0 {
            break;
        }
    }
    let want_day: Vec<NaiveDate> = occurrences
        .iter()
        .copied()
        .filter(|d| *d >= start && *d <= end)
        .collect();
    // A reminder comes on the first checked day inside [date - lead, date - 1], if any.
    let want_soon: Vec<NaiveDate> = occurrences
        .iter()
        .copied()
        .filter(|d| lead > 0 && *d > start && *d - chrono::Days::new(u64::from(lead)) <= end)
        .collect();
    assert_eq!(on_day.iter().map(|d| naive(*d)).collect::<Vec<_>>(), want_day);
    assert_eq!(soon.iter().map(|d| naive(*d)).collect::<Vec<_>>(), want_soon);
}

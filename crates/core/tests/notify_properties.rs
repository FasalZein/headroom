//! Property tests (Hegel) for the notification rules (ticket #20): thresholds, Window Resets,
//! Renewal Dates and broken logins against the notification ledger in a real state store.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::NaiveDate;
use std::cell::{Cell, RefCell};

use headroom_core::notify::{
    Alert, AlertKind, Ledger, LedgerKey, Notifier, Rules, SAME_CYCLE_SECS, notify_each, renewal_targets,
};
use headroom_core::{
    AccountId, AccountRecord, AccountSnapshot, AccountSource, AccountStatus, CivilDate, Percent, ProviderError,
    ProviderId, Recurrence, RenewalDate, RenewalSchedule, Snapshot, Store, StoreError, UnixTime, UsageReport,
    UsageWindow,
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

/// Marks and posts through the ledger; returns what was posted.
fn unsent(store: &Store, alerts: Vec<Alert>, at: UnixTime) -> Result<Vec<Alert>, StoreError> {
    let mut posted = Vec::new();
    notify_each(store, alerts, at, &mut |a| posted.push(a.clone()))?;
    Ok(posted)
}

fn pct(v: f64) -> Percent {
    Percent::clamped(v).expect("finite")
}

fn rules(lead: u16) -> Rules {
    Rules {
        thresholds: vec![pct(80.0), pct(95.0)],
        renewal_lead_days: lead,
        burning_fast: false,
        use_it_or_lose_it: false,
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
    let mut n = Notifier::default();
    let got = posted_thresholds(&mut n, &store, &reads);
    let set: BTreeSet<_> = got.iter().copied().collect();
    assert_eq!(set.len(), got.len(), "a threshold posted twice in one cycle: {got:?}");
    assert_eq!(set, expected_thresholds(&reads));

    // Restart: a fresh store handle on the same file, Notifier from the last Snapshot or nothing.
    drop(store);
    let store = db.open();
    let last = reads.last().map(|(at, r, _)| snapshot(*at, r));
    let mut n = if tc.draw(gs::booleans()) {
        Notifier::new(last.as_ref(), &[])
    } else {
        Notifier::default()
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
    let got = posted_thresholds(&mut Notifier::default(), &store, &reads);
    let set: BTreeSet<_> = got.iter().copied().collect();
    assert_eq!(set.len(), got.len(), "a threshold posted twice in one cycle: {got:?}");
    assert_eq!(set, expected_thresholds(&reads));
}

// Requirement (spec): a Window Reset (a reading after the previous Window Reset time shows the
// window emptied) notifies once per cycle, and a replay posts nothing new.
#[hegel::test(test_cases = 300)]
fn window_reset_once_per_cycle(tc: TestCase) {
    let (reads, _) = draw_cycles(&tc, 0, false);
    // Oracle: the first reading after the previous reading's Window Reset time, whatever its percent.
    let mut expected = BTreeSet::new();
    for pair in reads.windows(2) {
        let ((_, Read::Window { .. }, c0), (_, Read::Window { .. }, c1)) = (&pair[0], &pair[1]) else {
            unreachable!("only window reads drawn")
        };
        if c1 > c0 {
            expected.insert(*c0);
        }
    }
    let db = TempDb::new();
    let store = db.open();
    let mut n = Notifier::default();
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
    assert!(run(&mut Notifier::default(), &store, &plain).is_empty());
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
    let posted = run(&mut Notifier::default(), &store, &reads);
    let broken = posted.iter().filter(|a| a.kind == AlertKind::LoginBroken).count();
    assert_eq!(broken, expected);
    // Replay from the same start (ledger kept), and a restart from the stored last Snapshot that
    // reads the same answer again.
    assert!(run(&mut Notifier::default(), &store, &reads).is_empty());
    let last = &reads[reads.len() - 1..];
    let stored = snapshot(last[0].0, &last[0].1);
    assert!(run(&mut Notifier::new(Some(&stored), &[]), &store, last).is_empty());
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
    let hidden = tc.draw(gs::booleans());
    let renewal = RenewalDate {
        account_id: AccountId::new(ACCOUNT),
        schedule: RenewalSchedule {
            anchor: civil(anchor),
            recurrence,
        },
    };
    let account = AccountRecord {
        id: AccountId::new(ACCOUNT),
        provider: ProviderId::Codex,
        source: AccountSource::Detected,
        label: "Work plan".into(),
        hidden,
    };
    let targets = renewal_targets(std::slice::from_ref(&renewal), std::slice::from_ref(&account));
    let db = TempDb::new();
    let store = db.open();
    let mut n = Notifier::default();
    let empty = Snapshot {
        taken_at: UnixTime(0),
        accounts: Vec::new(),
    };
    let mut soon = Vec::new();
    let mut on_day = Vec::new();
    for d in 0..days {
        let today = start + chrono::Days::new(d);
        for _ in 0..checks {
            let alerts = n.observe(&empty, &targets, &rules(lead), civil(today));
            for a in unsent(&store, alerts, UnixTime(0)).expect("ledger") {
                // Requirement: the reminder names the Account's label and Provider, not its id.
                assert_eq!((a.label.as_str(), a.provider), ("Work plan", ProviderId::Codex));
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
    // Requirement (owner decision): a hidden Account gets no notification of any kind.
    let (want_day, want_soon) = if hidden {
        (Vec::new(), Vec::new())
    } else {
        (want_day, want_soon)
    };
    assert_eq!(on_day.iter().map(|d| naive(*d)).collect::<Vec<_>>(), want_day);
    assert_eq!(soon.iter().map(|d| naive(*d)).collect::<Vec<_>>(), want_soon);
}

// ---- Restart after a failed last read (review of #20, P1) ----

/// What the app does with one read: store it (Snapshot + history), then evaluate and post.
fn app_read(n: &mut Notifier, store: &Store, s: &Snapshot) -> Vec<Alert> {
    store.record_read(s).expect("record read");
    let alerts = n.observe(s, &[], &rules(3), today());
    unsent(store, alerts, s.taken_at).expect("ledger")
}

/// The app's launch: the Notifier rebuilt from what the state store holds.
fn restart(store: &Store) -> Notifier {
    Notifier::from_store(store).expect("notifier from store")
}

fn one_window(at: i64, percent: f64, resets_at: Option<i64>, duration: Option<u64>) -> Snapshot {
    let mut s = snapshot(at, &Read::Window { percent, resets_at: 0 });
    if let AccountStatus::Ok(r) = &mut s.accounts[0].status {
        r.windows[0].resets_at = resets_at.map(UnixTime);
        r.windows[0].duration_secs = duration;
    }
    s
}

fn draw_failure(tc: &TestCase) -> Snapshot {
    let status = match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => ProviderError::Network {
            provider: ProviderId::Codex,
            url: "https://example.invalid/usage".into(),
            reason: "offline".into(),
        },
        1 => ProviderError::BackingOff {
            provider: ProviderId::Codex,
            retry_after_secs: Some(600),
        },
        _ => ProviderError::UnexpectedResponse {
            provider: ProviderId::Codex,
            url: "https://example.invalid/usage".into(),
            reason: "changed shape".into(),
        },
    };
    let mut s = snapshot(0, &Read::LoginBroken);
    s.accounts[0].status = AccountStatus::Failed(status);
    s
}

// Requirement (user story 57): a threshold already notified is not notified again after a restart,
// also when the last stored read failed and the window reports no Window Reset time (Amp Free).
#[hegel::test(test_cases = 200)]
fn restart_after_failed_read_does_not_repeat_a_threshold(tc: TestCase) {
    let day: u64 = 86_400;
    let bucket = tc.draw(gs::integers::<i64>().min_value(1).max_value(1 << 20));
    let t1 = bucket * day as i64 + tc.draw(gs::integers::<i64>().min_value(0).max_value(3_600));
    let reset = if tc.draw(gs::booleans()) {
        Some(t1 + 7_200)
    } else {
        None
    };
    let percent = tc.draw(gs::floats::<f64>().min_value(80.0).max_value(100.0));
    let db = TempDb::new();
    let store = db.open();
    let mut n = Notifier::default();
    let first = app_read(&mut n, &store, &one_window(t1, percent, reset, Some(day)));
    assert!(!first.is_empty(), "the first reading over 80% notifies");
    let mut failed = draw_failure(&tc);
    failed.taken_at = UnixTime(t1 + 60);
    app_read(&mut n, &store, &failed);
    let mut n = restart(&store);
    let again = app_read(&mut n, &store, &one_window(t1 + 120, percent, reset, Some(day)));
    assert!(again.is_empty(), "posted again after restart: {again:?}");
}

// Requirement (spec, Window Reset): a Window Reset that falls across a restart whose last stored
// read failed still notifies once.
#[hegel::test(test_cases = 200)]
fn restart_after_failed_read_keeps_the_window_reset(tc: TestCase) {
    let t1 = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let reset = t1 + tc.draw(gs::integers::<i64>().min_value(120).max_value(18_000));
    let before = tc.draw(gs::floats::<f64>().min_value(1.0).max_value(100.0));
    let db = TempDb::new();
    let store = db.open();
    let mut n = Notifier::default();
    app_read(&mut n, &store, &one_window(t1, before, Some(reset), Some(18_000)));
    let mut failed = draw_failure(&tc);
    failed.taken_at = UnixTime(t1 + 60);
    app_read(&mut n, &store, &failed);
    let mut n = restart(&store);
    let after = app_read(
        &mut n,
        &store,
        &one_window(reset + 5, 0.0, Some(reset + 18_000), Some(18_000)),
    );
    let resets = after
        .iter()
        .filter(|a| matches!(a.kind, AlertKind::WindowReset { .. }))
        .count();
    assert_eq!(resets, 1, "posted {after:?}");
}

// Requirement (spec, login broken): a working-to-broken change across a restart whose last stored
// read failed still notifies once, and a second restart does not repeat it.
#[hegel::test(test_cases = 200)]
fn restart_after_failed_read_keeps_the_login_broken_notice(tc: TestCase) {
    let t1 = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let db = TempDb::new();
    let store = db.open();
    let mut n = Notifier::default();
    app_read(&mut n, &store, &one_window(t1, 10.0, Some(t1 + 18_000), Some(18_000)));
    let mut failed = draw_failure(&tc);
    failed.taken_at = UnixTime(t1 + 60);
    app_read(&mut n, &store, &failed);
    let mut n = restart(&store);
    let broken = app_read(&mut n, &store, &snapshot(t1 + 120, &Read::LoginBroken));
    assert_eq!(
        broken.iter().filter(|a| a.kind == AlertKind::LoginBroken).count(),
        1,
        "posted {broken:?}"
    );
    let mut n = restart(&store);
    let again = app_read(&mut n, &store, &snapshot(t1 + 180, &Read::LoginBroken));
    assert!(again.is_empty(), "posted again after restart: {again:?}");
}

// ---- Review of #20, P2 ----

// Requirement (user story 57): a Window Reset time that drifts by up to SAME_CYCLE_SECS is the same
// cycle also when nothing is remembered (a new Notifier: an Account first seen, or no history), so
// no rounding edge between two readings can post a threshold twice.
#[hegel::test(test_cases = 300)]
fn drifting_reset_time_never_reposts_through_the_ledger_alone(tc: TestCase) {
    let reset = tc.draw(gs::integers::<i64>().min_value(10_000).max_value(1 << 40));
    let drift = tc.draw(
        gs::integers::<i64>()
            .min_value(-SAME_CYCLE_SECS)
            .max_value(SAME_CYCLE_SECS),
    );
    let percent = tc.draw(gs::floats::<f64>().min_value(80.0).max_value(100.0));
    let db = TempDb::new();
    let store = db.open();
    let at = reset - 5_000;
    let first = unsent(
        &store,
        Notifier::default().observe(
            &one_window(at, percent, Some(reset), Some(18_000)),
            &[],
            &rules(3),
            today(),
        ),
        UnixTime(at),
    )
    .expect("ledger");
    assert!(!first.is_empty());
    let again = unsent(
        &store,
        Notifier::default().observe(
            &one_window(at + 60, percent, Some(reset + drift), Some(18_000)),
            &[],
            &rules(3),
            today(),
        ),
        UnixTime(at + 60),
    )
    .expect("ledger");
    assert!(again.is_empty(), "drift {drift} posted {again:?}");
}

// Requirement (spec, Window Reset): the reset time passing is the event; the first reading after it
// notifies once also when usage is already higher than before the reset.
#[hegel::test(test_cases = 200)]
fn window_reset_notifies_whatever_the_new_percent(tc: TestCase) {
    let t1 = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let reset = t1 + tc.draw(gs::integers::<i64>().min_value(60).max_value(18_000));
    let before = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0));
    let after = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0));
    let db = TempDb::new();
    let store = db.open();
    let mut n = Notifier::default();
    app_read(&mut n, &store, &one_window(t1, before, Some(reset), Some(18_000)));
    let mut resets = 0;
    for k in 0..3 {
        let s = one_window(reset + 1 + k * 60, after, Some(reset + 18_000), Some(18_000));
        resets += app_read(&mut n, &store, &s)
            .iter()
            .filter(|a| matches!(a.kind, AlertKind::WindowReset { .. }))
            .count();
    }
    assert_eq!(resets, 1);
}

/// A ledger over a real store whose `fail_at`-th mark fails (a busy or broken database).
struct FlakyLedger {
    store: Store,
    fail_at: usize,
    calls: Cell<usize>,
    marked: RefCell<Vec<String>>,
}

impl Ledger for FlakyLedger {
    fn mark(&self, key: &LedgerKey, at: UnixTime) -> Result<bool, StoreError> {
        let n = self.calls.get();
        self.calls.set(n + 1);
        if n == self.fail_at {
            return Err(StoreError::Sqlite {
                op: "mark notified",
                // SQLITE_BUSY
                source: rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(5), None),
            });
        }
        let fresh = self.store.mark(key, at)?;
        if fresh {
            self.marked.borrow_mut().push(key.text());
        }
        Ok(fresh)
    }
}

// Requirement (user story 57 with mark-before-post): a ledger error never leaves an event marked
// but not posted, except the one being marked when it failed.
#[hegel::test(test_cases = 200)]
fn a_ledger_error_posts_everything_marked_before_it(tc: TestCase) {
    let n_accounts = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let at = 1_000_000;
    let accounts = (0..n_accounts)
        .map(|i| {
            let mut s = one_window(at, 99.0, Some(at + 3_600), Some(18_000));
            s.accounts[0].id = format!("codex:acct{i}");
            s.accounts.remove(0)
        })
        .collect();
    let snap = Snapshot {
        taken_at: UnixTime(at),
        accounts,
    };
    let alerts = Notifier::default().observe(&snap, &[], &rules(3), today());
    let db = TempDb::new();
    let ledger = FlakyLedger {
        store: db.open(),
        fail_at: tc.draw(gs::integers::<usize>().max_value(alerts.len())),
        calls: Cell::new(0),
        marked: RefCell::new(Vec::new()),
    };
    let mut posted = Vec::new();
    let result = notify_each(&ledger, alerts.clone(), UnixTime(at), &mut |a| {
        posted.push(a.key.text())
    });
    assert_eq!(result.is_err(), ledger.fail_at < alerts.len());
    assert_eq!(posted, *ledger.marked.borrow());
}

// Requirement: two different (Account, Usage Window) pairs never share a ledger key, also when
// their ids contain the key separator.
#[hegel::test(test_cases = 300)]
fn ledger_keys_never_collide_across_ids(tc: TestCase) {
    let id = || gs::text().alphabet("a|%7C").max_size(4);
    let (a1, w1, a2, w2) = (tc.draw(id()), tc.draw(id()), tc.draw(id()), tc.draw(id()));
    let key = |a: &str, w: &str| {
        let mut s = one_window(500, 99.0, None, None);
        s.accounts[0].id = a.to_owned();
        if let AccountStatus::Ok(r) = &mut s.accounts[0].status {
            r.windows[0].id = w.to_owned();
        }
        let alerts = Notifier::default().observe(&s, &[], &rules(3), today());
        alerts.iter().map(|x| x.key.text()).collect::<Vec<_>>()
    };
    if (a1.as_str(), w1.as_str()) != (a2.as_str(), w2.as_str()) {
        let (k1, k2) = (key(&a1, &w1), key(&a2, &w2));
        assert!(k1.iter().all(|k| !k2.contains(k)), "{k1:?} vs {k2:?}");
    }
}

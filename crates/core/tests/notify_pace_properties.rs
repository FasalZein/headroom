//! Property tests (Hegel) for the Burning fast and Use it or lose it notifications (OpenUsage
//! parity): the pace and near-reset rules against an oracle transcribed from OpenUsage 98d8243
//! (Pace.swift, WidgetData.swift, PaceNotificationLogic.swift), and once-per-cycle through the
//! notification ledger in a real state store.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use headroom_core::notify::{
    Alert, AlertKind, LedgerKey, Notifier, PaceBucket, Rules, notify_each, pace_bucket, unused_near_reset,
};
use headroom_core::{
    AccountSnapshot, AccountSource, AccountStatus, Percent, ProviderError, ProviderId, Snapshot, Store, UnixTime, UsageReport,
    UsageWindow,
};
use hegel::TestCase;
use hegel::generators as gs;

// ---- Oracle: OpenUsage 98d8243, transcribed with its own structure, for a percent limit ----

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Ahead,
    OnTrack,
    Behind,
}

/// Pace.elapsedShare.
fn elapsed_share(resets_at: f64, period: f64, now: f64) -> Option<f64> {
    if period <= 0.0 {
        return None;
    }
    let elapsed = now - (resets_at - period);
    if !(elapsed >= f64::max(60.0, period * 0.01) && now < resets_at) {
        return None;
    }
    Some(elapsed / period)
}

/// Pace.evaluate.
fn evaluate(used: f64, limit: f64, resets_at: f64, period: f64, now: f64) -> Option<(Status, f64)> {
    if !(limit > 0.0 && used > 0.0) {
        return None;
    }
    let share = elapsed_share(resets_at, period, now)?;
    let projected = used / share;
    if used >= limit {
        return Some((Status::Behind, projected));
    }
    let status = if projected <= limit * 0.9 {
        Status::Ahead
    } else if projected <= limit {
        Status::OnTrack
    } else {
        Status::Behind
    };
    Some((status, projected))
}

/// WidgetData.meterState mapped through PaceNotificationLogic.bucket (limit 100, data present).
fn oracle_bucket(used: f64, resets_at: Option<i64>, period: Option<u64>, now: i64) -> PaceBucket {
    let limit = 100.0;
    // isSpent: the rounded remainder at percent precision.
    if (limit - used).round() <= 0.0 {
        return PaceBucket::RunningOut; // .spent
    }
    // paceContext
    let (Some(r), Some(p)) = (resets_at, period) else {
        return PaceBucket::Untracked; // .unpaced
    };
    if p == 0 {
        return PaceBucket::Untracked;
    }
    let Some((status, projected)) = evaluate(used, limit, r as f64, p as f64, now as f64) else {
        return PaceBucket::Untracked;
    };
    if !(status == Status::Ahead || used / limit >= 0.05) {
        return PaceBucket::Untracked;
    }
    let fraction = projected / limit;
    match status {
        Status::Ahead => PaceBucket::Healthy,
        Status::OnTrack => {
            if ((1.0 - fraction) * 100.0).round() >= 1.0 {
                PaceBucket::Close
            } else {
                PaceBucket::RunningOut
            }
        }
        Status::Behind => PaceBucket::RunningOut,
    }
}

/// PaceNotificationLogic.isUnusedNearReset (percent kind; periodDurationMs > MetricPeriod.dayMs).
fn oracle_unused(used: f64, resets_at: Option<i64>, period: Option<u64>, now: i64) -> bool {
    let (Some(r), Some(p)) = (resets_at, period) else {
        return false;
    };
    if !(p * 1000 > 86_400_000) {
        return false;
    }
    let until = (r - now) as f64;
    let remaining = ((100.0 - used) / 100.0).clamp(0.0, 1.0);
    until > 0.0 && until <= 24.0 * 60.0 * 60.0 && (remaining * 100.0).round() as i64 > 50
}

fn pct(v: f64) -> Percent {
    Percent::clamped(v).expect("finite")
}

/// A percent used: tenths (hits the rounding edges) or any float in 0..=100.
fn draw_percent(tc: &TestCase) -> f64 {
    if tc.draw(gs::booleans()) {
        f64::from(tc.draw(gs::integers::<u16>().min_value(0).max_value(1000))) / 10.0
    } else {
        tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0))
    }
}

const PERIODS: [u64; 6] = [0, 3_600, 18_000, 86_400, 604_800, 2_592_000];

// Requirement (owner: OpenUsage parity, Burning Fast): a window's pace bucket is OpenUsage's, on
// every input, also on the 90%, 1%-spare, 5%-used, minute and reset edges.
#[hegel::test(test_cases = 2000)]
fn pace_bucket_matches_openusage(tc: TestCase) {
    let used = draw_percent(&tc);
    let period = tc.draw(gs::sampled_from(PERIODS.to_vec()));
    let reset = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let has_reset = tc.draw(gs::booleans());
    let has_period = tc.draw(gs::booleans());
    // now: anywhere from before the window began to after its reset.
    let span = i64::try_from(period).expect("small") + 120;
    let now = reset + tc.draw(gs::integers::<i64>().min_value(-span - 10).max_value(10));
    let r = has_reset.then_some(reset);
    let p = has_period.then_some(period);
    assert_eq!(
        pace_bucket(pct(used), r.map(UnixTime), p, UnixTime(now)),
        oracle_bucket(used, r, p, now),
        "used {used}, reset {r:?}, period {p:?}, now {now}"
    );
}

// Requirement (owner: OpenUsage parity, Use It or Lose It): over 50% left, the reset at most 24 h
// ahead, only for windows longer than a day, exactly as OpenUsage decides it.
#[hegel::test(test_cases = 2000)]
fn unused_near_reset_matches_openusage(tc: TestCase) {
    let used = draw_percent(&tc);
    let period = tc.draw(gs::sampled_from(vec![
        0u64, 18_000, 86_399, 86_400, 86_401, 604_800, 2_592_000,
    ]));
    let reset = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let now = reset - tc.draw(gs::integers::<i64>().min_value(-10).max_value(2 * 86_400 + 10));
    let r = tc.draw(gs::booleans()).then_some(reset);
    let p = tc.draw(gs::booleans()).then_some(period);
    assert_eq!(
        unused_near_reset(pct(used), r.map(UnixTime), p, UnixTime(now)),
        oracle_unused(used, r, p, now),
        "used {used}, reset {r:?}, period {p:?}, now {now}"
    );
}

// ---- Once per cycle through the ledger ----

const ACCOUNT: &str = "claude:me";

struct TempDb(PathBuf);

impl TempDb {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "headroom-notify-pace-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }
    fn open(&self) -> Store {
        Store::open_for_tests(&self.0.join("state.sqlite3")).expect("open temp store")
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rules(burning_fast: bool, use_it_or_lose_it: bool) -> Rules {
    Rules {
        thresholds: Vec::new(),
        burning_fast,
        use_it_or_lose_it,
    }
}

/// One reading: time, percent used, the cycle it belongs to, that cycle's Window Reset.
#[derive(Clone, Debug)]
struct Reading {
    at: i64,
    percent: f64,
    cycle: usize,
    reset: i64,
    /// The window length this reading reports (a Provider may omit it on some reads).
    duration: Option<u64>,
}

fn snapshot(r: &Reading) -> Snapshot {
    Snapshot {
        taken_at: UnixTime(r.at),
        accounts: vec![AccountSnapshot {
            id: ACCOUNT.into(),
            provider: ProviderId::Claude,
            source: AccountSource::Detected,
            label: "me@example.com".into(),
            status: AccountStatus::Ok(UsageReport {
                subscription: None,
                windows: vec![UsageWindow {
                    id: "claude:weekly".into(),
                    label: "Weekly".into(),
                    percent_used: pct(r.percent),
                    resets_at: Some(UnixTime(r.reset)),
                    duration_secs: r.duration,
                }],
                balances: Vec::new(),
                reset_credits: None,
            }),
        }],
    }
}

/// Readings over 1..=4 consecutive cycles of `period`, the later reads of a cycle mostly near its end
/// (where Use it or lose it applies).
/// With `mixed`, each reading reports the window length or omits it (Codex limit_window_seconds).
fn draw_readings(tc: &TestCase, period: u64, mixed: bool) -> Vec<Reading> {
    let len = i64::try_from(period).expect("small");
    let cycles = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let start = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let mut out = Vec::new();
    for c in 0..cycles {
        let begin = start + len * i64::try_from(c).expect("small");
        let reset = begin + len;
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(8));
        let mut times: Vec<i64> = (0..n)
            .map(|_| {
                let lo = if tc.draw(gs::booleans()) {
                    (reset - 2 * 86_400).max(begin)
                } else {
                    begin
                };
                tc.draw(gs::integers::<i64>().min_value(lo).max_value(reset - 1))
            })
            .collect();
        times.sort();
        for at in times {
            out.push(Reading {
                at,
                percent: draw_percent(tc),
                cycle: c,
                reset,
                duration: if mixed && tc.draw(gs::booleans()) {
                    None
                } else {
                    Some(period)
                },
            });
        }
    }
    out
}

/// The cycles whose event the oracle expects: a reading (not the first ever: that one only primes)
/// where `holds` is true and the reading before it is of another cycle or did not hold.
fn expected(readings: &[Reading], holds: &dyn Fn(&Reading) -> bool) -> BTreeSet<usize> {
    readings
        .windows(2)
        .filter(|w| holds(&w[1]) && !(w[0].cycle == w[1].cycle && holds(&w[0])))
        .map(|w| w[1].cycle)
        .collect()
}

/// Runs the readings through `notifier` and the ledger; the cycles of the posted alerts of `kind`.
fn posted(
    notifier: &mut Notifier,
    store: &Store,
    readings: &[Reading],
    rules: &Rules,
    kind: fn(&AlertKind) -> bool,
) -> Vec<usize> {
    let mut out = Vec::new();
    for r in readings {
        let alerts = notifier.observe(&snapshot(r), rules);
        let mut sent: Vec<Alert> = Vec::new();
        notify_each(store, alerts, UnixTime(r.at), &mut |a| sent.push(a.clone())).expect("ledger");
        for a in sent.iter().filter(|a| kind(&a.kind)) {
            let LedgerKey::Near { at, .. } = a.key else {
                panic!("a cycle event has a Window Reset key: {:?}", a.key)
            };
            let c = readings.iter().find(|x| x.reset == at.0).expect("a known reset").cycle;
            out.push(c);
        }
    }
    out
}

fn is_burning(k: &AlertKind) -> bool {
    matches!(k, AlertKind::BurningFast { .. })
}

fn is_use_it(k: &AlertKind) -> bool {
    matches!(k, AlertKind::UseItOrLoseIt { .. })
}

/// Checks one kind: once per expected cycle, nothing with its switch off, and a replay after a
/// restart (ledger kept, Notifier from nothing) posts nothing new.
/// `holds` gets each reading's own reported window length.
fn once_per_cycle(
    tc: &TestCase,
    kind: fn(&AlertKind) -> bool,
    on: Rules,
    mixed: bool,
    holds: &dyn Fn(&Reading, Option<u64>) -> bool,
) {
    let period = tc.draw(gs::sampled_from(vec![18_000u64, 86_400, 604_800, 2_592_000]));
    let readings = draw_readings(tc, period, mixed);
    let want = expected(&readings, &|r| holds(r, r.duration));

    let db = TempDb::new();
    let store = db.open();
    let got = posted(&mut Notifier::default(), &store, &readings, &on, kind);
    assert_eq!(
        got.iter().copied().collect::<BTreeSet<_>>(),
        want,
        "readings {readings:?}"
    );
    assert_eq!(got.len(), want.len(), "each cycle at most once: {got:?}");
    let replay = posted(&mut Notifier::default(), &store, &readings, &on, kind);
    assert!(replay.is_empty(), "a replay posted {replay:?}");

    let off = TempDb::new();
    let none = posted(
        &mut Notifier::default(),
        &off.open(),
        &readings,
        &rules(false, false),
        kind,
    );
    assert!(none.is_empty(), "posted with the switch off: {none:?}");
}

// Requirement (owner: OpenUsage parity, Burning Fast; user story 57): a window whose pace turns
// Running out notifies once per window cycle; the first reading only primes; off by default.
#[hegel::test(test_cases = 300)]
fn burning_fast_once_per_cycle(tc: TestCase) {
    once_per_cycle(&tc, is_burning, rules(true, false), false, &|r, d| {
        oracle_bucket(r.percent, Some(r.reset), d, r.at) == PaceBucket::RunningOut
    });
}

// Requirement (spec:238 "did not hold at the previous reading"; review chunk B P1 notify.rs:328):
// readings of one cycle that report or omit the window length are judged each by its own length,
// so a reading that newly qualifies after one that did not still notifies.
#[hegel::test(test_cases = 300)]
fn burning_fast_once_per_cycle_with_mixed_lengths(tc: TestCase) {
    once_per_cycle(&tc, is_burning, rules(true, false), true, &|r, d| {
        oracle_bucket(r.percent, Some(r.reset), d, r.at) == PaceBucket::RunningOut
    });
}

// Requirement: as above, for Use it or lose it.
#[hegel::test(test_cases = 300)]
fn use_it_or_lose_it_once_per_cycle_with_mixed_lengths(tc: TestCase) {
    once_per_cycle(&tc, is_use_it, rules(false, true), true, &|r, d| {
        oracle_unused(r.percent, Some(r.reset), d, r.at)
    });
}

// Requirement (owner: OpenUsage parity, Use It or Lose It; user story 57): a window longer than a
// day that comes within 24 h of its reset with over 50% left notifies once per cycle.
#[hegel::test(test_cases = 300)]
fn use_it_or_lose_it_once_per_cycle(tc: TestCase) {
    once_per_cycle(&tc, is_use_it, rules(false, true), false, &|r, d| {
        oracle_unused(r.percent, Some(r.reset), d, r.at)
    });
}

/// Like [`posted`], but every reading is also stored the way the app stores a finished read
/// (`Store::record_read`), and after reading `restart_at` a failed read is stored (it replaces the
/// last Snapshot) and the app restarts: the Notifier is rebuilt with `Notifier::from_store`.
fn posted_across_restart(
    store: &Store,
    readings: &[Reading],
    restart_at: usize,
    rules: &Rules,
    kind: fn(&AlertKind) -> bool,
) -> Vec<usize> {
    let mut notifier = Notifier::default();
    let mut out = Vec::new();
    for (i, r) in readings.iter().enumerate() {
        if i == restart_at {
            let failed = Snapshot {
                taken_at: UnixTime(readings[i - 1].at),
                accounts: vec![AccountSnapshot {
                    status: AccountStatus::Failed(ProviderError::Network {
                        provider: ProviderId::Claude,
                        url: "https://example.invalid".into(),
                        reason: "offline".into(),
                    }),
                    ..snapshot(r).accounts.remove(0)
                }],
            };
            store.record_read(&failed).expect("record failed read");
            notifier = Notifier::from_store(store).expect("notifier from store");
        }
        let snap = snapshot(r);
        let alerts = notifier.observe(&snap, rules);
        store.record_read(&snap).expect("record read");
        let mut sent: Vec<Alert> = Vec::new();
        notify_each(store, alerts, UnixTime(r.at), &mut |a| sent.push(a.clone())).expect("ledger");
        for a in sent.iter().filter(|a| kind(&a.kind)) {
            let LedgerKey::Near { at, .. } = a.key else {
                panic!("a cycle event has a Window Reset key: {:?}", a.key)
            };
            out.push(readings.iter().find(|x| x.reset == at.0).expect("a known reset").cycle);
        }
    }
    out
}

/// A restart after a failed read, at any reading, posts exactly what an uninterrupted run posts.
fn same_across_restart(tc: &TestCase, kind: fn(&AlertKind) -> bool, on: Rules, holds: &dyn Fn(&Reading) -> bool) {
    let period = tc.draw(gs::sampled_from(vec![18_000u64, 86_400, 604_800, 2_592_000]));
    let readings = draw_readings(tc, period, true);
    if readings.len() < 2 {
        return;
    }
    let restart_at = tc.draw(gs::integers::<usize>().min_value(1).max_value(readings.len() - 1));
    let want = expected(&readings, holds);
    let db = TempDb::new();
    let got = posted_across_restart(&db.open(), &readings, restart_at, &on, kind);
    assert_eq!(
        got.iter().copied().collect::<BTreeSet<_>>(),
        want,
        "restart before reading {restart_at}: {readings:?}"
    );
    assert_eq!(got.len(), want.len(), "each cycle at most once: {got:?}");
}

// Requirement (spec:238 "did not hold at the previous reading"; review chunk B closure P1
// notify.rs:391): a restart after a failed read still judges the previous reading by the window
// length that reading reported, so it fabricates no Burning fast crossing.
#[hegel::test(test_cases = 300)]
fn burning_fast_same_across_a_restart_after_a_failed_read(tc: TestCase) {
    same_across_restart(&tc, is_burning, rules(true, false), &|r| {
        oracle_bucket(r.percent, Some(r.reset), r.duration, r.at) == PaceBucket::RunningOut
    });
}

// Requirement: as above, for Use it or lose it.
#[hegel::test(test_cases = 300)]
fn use_it_or_lose_it_same_across_a_restart_after_a_failed_read(tc: TestCase) {
    same_across_restart(&tc, is_use_it, rules(false, true), &|r| {
        oracle_unused(r.percent, Some(r.reset), r.duration, r.at)
    });
}


use super::*;
use headroom_core::Percent;
use hegel::TestCase;
use hegel::generators as gs;

const NOW: i64 = 1_800_000_000;

fn draw_window(tc: &TestCase, i: usize) -> UsageWindow {
    let used = tc.draw(gs::sampled_from(vec![
        0.0, 10.0, 49.0, 50.4, 69.0, 70.0, 85.0, 90.0, 99.4, 99.6, 100.0,
    ]));
    let reset = tc.draw(gs::optional(
        gs::integers::<i64>().min_value(-3600).max_value(9 * 86_400),
    ));
    let duration = tc.draw(gs::optional(gs::sampled_from(vec![
        5 * 3600u64,
        86_400,
        7 * 86_400,
        30 * 86_400,
    ])));
    UsageWindow {
        id: format!("w{i}"),
        label: format!("W{i}"),
        percent_used: Percent::clamped(used).expect("finite"),
        resets_at: reset.map(|r| UnixTime(NOW + r)),
        duration_secs: duration,
    }
}

fn draw_status(tc: &TestCase) -> ReadStatus {
    tc.draw(gs::sampled_from(vec![
        ReadStatus::Current,
        ReadStatus::Current,
        ReadStatus::Waiting,
        ReadStatus::Unavailable("broken".into()),
    ]))
}

/// The independent oracle: the section a limit belongs to, from docs/dashboard.md's words.
fn oracle_section(w: &UsageWindow, unified: bool, t: AlertThresholds, uiol: bool) -> Option<Section> {
    let now = UnixTime(NOW);
    if let Some(r) = w.resets_at
        && r.0 <= NOW
    {
        return None; // no current reading
    }
    let used = w.percent_used.value();
    if (100.0 - used).round() <= 0.0 {
        return Some(Section::UsedUp);
    }
    if used >= f64::from(t.warn()) {
        return Some(Section::RunningOut);
    }
    let resets_within_day = w.resets_at.is_some_and(|r| r.0 > now.0 && r.0 - now.0 <= 86_400);
    let longer_than_day = w.duration_secs.is_some_and(|d| d > 86_400);
    (uiol && !unified && resets_within_day && longer_than_day && (100.0 - used).round() > 50.0)
        .then_some(Section::UseItOrLoseIt)
}

/// The independent rank oracle (docs/dashboard.md, Running Out / Used Up / Use It or Lose It),
/// computed from the generated input window, never from the board's items: runway at the
/// current pace first (linear projection; a unified card has none), then least left; used up by
/// soonest reset; Use It or Lose It by soonest reset.
fn oracle_key(w: &UsageWindow, unified: bool, section: Section) -> (u8, f64) {
    let used = w.percent_used.value();
    match section {
        Section::RunningOut => match (!unified).then(|| oracle_runway(w)).flatten() {
            Some(r) => (0, r),
            None => (1, 100.0 - used),
        },
        Section::UsedUp => (2, w.resets_at.map_or(f64::INFINITY, |r| r.0 as f64)),
        Section::UseItOrLoseIt => (3, w.resets_at.expect("resets").0 as f64),
    }
}

/// Seconds left at the current pace: (1 − used) · length ÷ (used ÷ elapsed share), with no pace
/// under 1% or a minute of the window passed, nothing used, or a projected overrun under 5% used.
fn oracle_runway(w: &UsageWindow) -> Option<f64> {
    let length = w.duration_secs.filter(|d| *d > 0)? as f64;
    let left_secs = (w.resets_at?.0 - NOW) as f64;
    let elapsed = (1.0 - left_secs / length).clamp(0.0, 1.0);
    if elapsed < 0.01 || elapsed * length < 60.0 {
        return None;
    }
    let u = w.percent_used.value() / 100.0;
    if u <= 0.0 || (u / elapsed >= 1.0 && u < 0.05) {
        return None;
    }
    Some(((1.0 - u) * length * elapsed / u).round())
}

/// A section's expected order: its limits in the user's order, stably sorted by the oracle key.
fn oracle_order(
    accounts: &[BoardAccount],
    t: AlertThresholds,
    uiol: bool,
    s: Section,
    skip_pinned: bool,
) -> Vec<(String, String)> {
    let mut v: Vec<((u8, f64), (String, String))> = accounts
        .iter()
        .flat_map(|a| {
            a.limits
                .iter()
                .filter(move |w| oracle_section(w, a.unified, t, uiol) == Some(s) && !(skip_pinned && a.pinned))
                .map(move |w| (oracle_key(w, a.unified, s), (a.id.clone(), w.id.clone())))
        })
        .collect();
    v.sort_by(|x, y| x.0.0.cmp(&y.0.0).then(x.0.1.total_cmp(&y.0.1)));
    v.into_iter().map(|(_, k)| k).collect()
}

// Requirement (docs/dashboard.md, Priority; OpenUsage PriorityBoard.make): every limit lands in
// exactly the section the rules give it; Running Out leaves pinned limits out, Use It or Lose It
// too; Pinned holds each pinned Account's current limits in order except used-up ones; each
// section is ranked (runway, then least left; used up by soonest reset; Use It or Lose It by
// soonest reset) with ties in the user's order; All Clear and the summary follow the read statuses.
#[hegel::test(test_cases = 500)]
fn sections_membership_and_order(tc: TestCase) {
    let warn = tc.draw(gs::integers::<i64>().min_value(1).max_value(98));
    let crit = tc.draw(gs::integers::<i64>().min_value(warn + 1).max_value(99));
    let t = AlertThresholds::new(warn, crit).expect("valid");
    let uiol = tc.draw(gs::booleans());
    let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(4));
    let mut accounts = Vec::new();
    for a in 0..n {
        let m = tc.draw(gs::integers::<usize>().min_value(0).max_value(4));
        let unified = tc.draw(gs::booleans());
        let members = if unified {
            vec![
                (format!("a{a}.0"), draw_status(&tc)),
                (format!("a{a}.1"), draw_status(&tc)),
            ]
        } else {
            Vec::new()
        };
        accounts.push(BoardAccount {
            id: format!("a{a}"),
            limits: (0..m).map(|i| draw_window(&tc, i)).collect(),
            pinned: tc.draw(gs::booleans()),
            unified,
            members,
            status: draw_status(&tc),
        });
    }
    let b = board(&accounts, UnixTime(NOW), t, uiol);

    // Membership: (account, window id) sets per section.
    let key = |i: &Item| (i.account.clone(), i.window.id.clone());
    let want = |s: Section, skip_pinned: bool| {
        let mut v: Vec<(String, String)> = accounts
            .iter()
            .flat_map(|a| {
                a.limits
                    .iter()
                    .filter(move |w| oracle_section(w, a.unified, t, uiol) == Some(s) && !(skip_pinned && a.pinned))
                    .map(move |w| (a.id.clone(), w.id.clone()))
            })
            .collect();
        v.sort();
        v
    };
    let sorted = |items: &[Item]| {
        let mut v: Vec<_> = items.iter().map(key).collect();
        v.sort();
        v
    };
    assert_eq!(sorted(&b.running_out), want(Section::RunningOut, false));
    assert_eq!(sorted(&b.attention), want(Section::RunningOut, true));
    assert_eq!(sorted(&b.used_up), want(Section::UsedUp, false));
    assert_eq!(sorted(&b.use_it_or_lose_it), want(Section::UseItOrLoseIt, true));

    // Pinned: input order, current, not used up.
    let pinned_want: Vec<(String, String)> = accounts
        .iter()
        .filter(|a| a.pinned)
        .flat_map(|a| {
            a.limits
                .iter()
                .filter(|w| {
                    w.is_current(UnixTime(NOW)) && oracle_section(w, a.unified, t, uiol) != Some(Section::UsedUp)
                })
                .map(move |w| (a.id.clone(), w.id.clone()))
        })
        .collect();
    let pinned_got: Vec<_> = b
        .pinned
        .iter()
        .map(|p| (p.account.clone(), p.window.id.clone()))
        .collect();
    assert_eq!(pinned_got, pinned_want);

    // Order inside each section: the oracle's ranking of the input, ties in the user's order (review
    // chunk B P2 priority/tests.rs:155: ranks no longer read the board's own items).
    let ids = |items: &[Item]| -> Vec<(String, String)> { items.iter().map(key).collect() };
    assert_eq!(
        ids(&b.running_out),
        oracle_order(&accounts, t, uiol, Section::RunningOut, false)
    );
    assert_eq!(
        ids(&b.attention),
        oracle_order(&accounts, t, uiol, Section::RunningOut, true)
    );
    assert_eq!(
        ids(&b.used_up),
        oracle_order(&accounts, t, uiol, Section::UsedUp, false)
    );
    assert_eq!(
        ids(&b.use_it_or_lose_it),
        oracle_order(&accounts, t, uiol, Section::UseItOrLoseIt, true)
    );

    // Needs Attention and waiting: each Account (each member of a unified card).
    let statuses: Vec<(String, ReadStatus)> = accounts
        .iter()
        .flat_map(|a| {
            if a.members.is_empty() {
                vec![(a.id.clone(), a.status.clone())]
            } else {
                a.members.clone()
            }
        })
        .collect();
    let notices: Vec<_> = statuses
        .iter()
        .filter_map(|(id, s)| match s {
            ReadStatus::Unavailable(w) => Some((id.clone(), w.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(b.notices, notices);
    let waiting: Vec<_> = statuses
        .iter()
        .filter(|(_, s)| *s == ReadStatus::Waiting)
        .map(|(id, _)| id.clone())
        .collect();
    assert_eq!(b.waiting, waiting);
    let awaiting = accounts.is_empty() || !waiting.is_empty();
    assert_eq!(
        b.shows_clear_row,
        !awaiting && notices.is_empty() && b.running_out.is_empty()
    );
    // Listed: any input limit (pinned or not) that a section's rules take.
    let listed = accounts
        .iter()
        .any(|a| a.limits.iter().any(|w| oracle_section(w, a.unified, t, uiol).is_some()));
    let has_current = accounts
        .iter()
        .any(|a| a.limits.iter().any(|w| w.is_current(UnixTime(NOW))));
    // Review C popup.rs:494: "No account could be read" only when none was read.
    let any_read = statuses.iter().any(|(_, s)| *s == ReadStatus::Current);
    let summary = if listed {
        Summary::Listed
    } else if !notices.is_empty() && any_read {
        Summary::SomeUnread
    } else if !notices.is_empty() {
        Summary::Unavailable
    } else if awaiting {
        Summary::WaitingForUsage
    } else if has_current {
        Summary::AllClear
    } else {
        Summary::NoReportedLimits
    };
    assert_eq!(b.summary, summary);
}

// Requirement (docs/dashboard.md, Running Out): what runs out sooner at the current pace ranks
// first; the runway is the linear projection (1 − used) · length ÷ (used ÷ elapsed share).
#[hegel::test(test_cases = 300)]
fn runway_is_the_linear_projection(tc: TestCase) {
    let length = tc.draw(gs::integers::<u64>().min_value(3600).max_value(30 * 86_400));
    let elapsed_secs = tc.draw(
        gs::integers::<u64>()
            .min_value((length / 50).max(60))
            .max_value(length - 1),
    );
    let used = tc.draw(gs::floats::<f64>().min_value(5.0).max_value(99.0));
    let w = UsageWindow {
        id: "w".into(),
        label: "W".into(),
        percent_used: Percent::clamped(used).expect("finite"),
        resets_at: Some(UnixTime(NOW + (length - elapsed_secs) as i64)),
        duration_secs: Some(length),
    };
    let e = elapsed_secs as f64 / length as f64;
    let want = (1.0 - used / 100.0) * length as f64 / ((used / 100.0) / e);
    let got = runway(&w, UnixTime(NOW)).expect("a pace") as f64;
    assert!((got - want).abs() <= 1.0, "{got} vs {want}");
}

// Requirement (docs/dashboard.md, Running Out: "what runs out sooner at the current pace ranks
// first"): a limit with more left that burns fast ranks above one with less left that burns
// slowly; the left-percent order is reversed by construction.
#[hegel::test(test_cases = 300)]
fn a_faster_rate_outranks_less_left(tc: TestCase) {
    let length = 7 * 86_400u64;
    let a = tc.draw(gs::floats::<f64>().min_value(80.0).max_value(95.0));
    let b = tc.draw(gs::floats::<f64>().min_value(70.0).max_value(a - 5.0));
    // Slow: 95% of A's window has passed. B's elapsed share stays under the bound where B's runway
    // equals A's: (1 − b)·e_b/b < (1 − a)·0.95/a.
    let (ua, ub) = (a / 100.0, b / 100.0);
    let bound = (1.0 - ua) * 0.95 * ub / ((1.0 - ub) * ua);
    let eb = tc.draw(gs::floats::<f64>().min_value(0.02).max_value(0.9 * bound));
    let win = |id: &str, used: f64, elapsed: f64| UsageWindow {
        id: id.into(),
        label: id.into(),
        percent_used: Percent::clamped(used).expect("finite"),
        resets_at: Some(UnixTime(NOW + ((1.0 - elapsed) * length as f64) as i64)),
        duration_secs: Some(length),
    };
    let acct = |id: &str, w: UsageWindow| BoardAccount {
        id: id.into(),
        limits: vec![w],
        pinned: false,
        unified: false,
        members: Vec::new(),
        status: ReadStatus::Current,
    };
    // User's order: the slow one (less left) first, so a sort by left alone keeps it first.
    let accounts = [acct("slow", win("a", a, 0.95)), acct("fast", win("b", b, eb))];
    let t = AlertThresholds::new(50, 99).expect("valid");
    let board = board(&accounts, UnixTime(NOW), t, false);
    let order: Vec<&str> = board.running_out.iter().map(|i| i.account.as_str()).collect();
    assert_eq!(order, ["fast", "slow"], "a={a} b={b} e_b={eb}");
}

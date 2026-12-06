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

    // Order inside each section: by the documented key, ties in input order.
    let position = |i: &Item| {
        accounts
            .iter()
            .enumerate()
            .flat_map(|(ai, a)| {
                a.limits
                    .iter()
                    .enumerate()
                    .map(move |(wi, w)| ((a.id.clone(), w.id.clone()), (ai, wi)))
            })
            .find(|(k, _)| *k == key(i))
            .map(|(_, p)| p)
            .expect("listed limit comes from the input")
    };
    let sort_key = |i: &Item| -> (u8, f64) {
        match &i.reason {
            Reason::Low { runway: Some(r), .. } => (0, *r as f64),
            Reason::Low { runway: None, .. } => (1, 100.0 - i.window.percent_used.value()),
            Reason::UsedUp { .. } => (2, i.window.resets_at.map_or(f64::INFINITY, |r| r.0 as f64)),
            Reason::UseItOrLoseIt { .. } => (3, i.window.resets_at.expect("resets").0 as f64),
        }
    };
    for list in [&b.running_out, &b.used_up, &b.use_it_or_lose_it] {
        for pair in list.windows(2) {
            let (x, y) = (sort_key(&pair[0]), sort_key(&pair[1]));
            assert!(x.0 < y.0 || (x.0 == y.0 && x.1 <= y.1), "{x:?} before {y:?}");
            if x == y {
                assert!(position(&pair[0]) < position(&pair[1]), "tie keeps the user's order");
            }
        }
        // A unified limit never has a runway.
        for i in list.iter() {
            let unified = accounts.iter().any(|a| a.id == i.account && a.unified);
            if unified && let Reason::Low { runway, .. } = &i.reason {
                assert_eq!(*runway, None);
            }
        }
    }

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
    let listed = !b.running_out.is_empty() || !b.used_up.is_empty() || !b.use_it_or_lose_it.is_empty();
    let has_current = accounts
        .iter()
        .any(|a| a.limits.iter().any(|w| w.is_current(UnixTime(NOW))));
    let summary = if listed || b.running_out.iter().any(|i| i.pinned) {
        Summary::Listed
    } else if !notices.is_empty() {
        Summary::Unavailable
    } else if awaiting {
        Summary::WaitingForUsage
    } else if has_current {
        Summary::AllClear
    } else {
        Summary::NoReportedLimits
    };
    // Pinned Use It or Lose It items count as listed too (they are on the ranked list).
    if b.summary == Summary::Listed && summary != Summary::Listed {
        assert!(
            accounts.iter().any(|a| a.pinned),
            "listed only through a pinned Use It or Lose It limit"
        );
    } else {
        assert_eq!(b.summary, summary);
    }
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

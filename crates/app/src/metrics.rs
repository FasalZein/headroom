//! System-wide metrics for the Dashboard (#24, docs/design.md Dashboard window): pure functions
//! over the shown Snapshot. Results point into `snapshot.accounts` by index so the Dashboard
//! draws them with the same values as the popup.

use headroom_core::renewal::CivilDate;
use headroom_core::{AccountStatus, ProviderError, Snapshot, UnixTime};

/// Shown Accounts counted by the state of their last read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatusCounts {
    /// The last read answered.
    pub ok: usize,
    /// HTTP 401/403 or an expired Detected login.
    pub login_expired: usize,
    /// Rate limited, offline, an unexpected answer, or a login that could not be read.
    pub failing: usize,
    /// Switched off where the login is kept (Proxy Hub).
    pub disabled: usize,
}

impl StatusCounts {
    pub fn total(&self) -> usize {
        self.ok + self.login_expired + self.failing + self.disabled
    }
}

pub fn by_status(snapshot: &Snapshot) -> StatusCounts {
    let mut c = StatusCounts::default();
    for a in &snapshot.accounts {
        match &a.status {
            AccountStatus::Ok(_) => c.ok += 1,
            AccountStatus::Failed(ProviderError::LoginBroken { .. }) => c.login_expired += 1,
            AccountStatus::Failed(_) | AccountStatus::Unreadable(_) => c.failing += 1,
            AccountStatus::Disabled { .. } => c.disabled += 1,
        }
    }
    c
}

/// One Usage Window of one Account: `snapshot.accounts[account]`'s report `windows[window]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowRef {
    pub account: usize,
    pub window: usize,
    pub percent: f64,
}

/// Every current Usage Window of the Accounts whose last read answered, tightest first (highest
/// percent used); equal percents keep Snapshot order.
pub fn ranked(snapshot: &Snapshot, now: UnixTime) -> Vec<WindowRef> {
    let mut out: Vec<WindowRef> = Vec::new();
    for (ai, a) in snapshot.accounts.iter().enumerate() {
        if let AccountStatus::Ok(r) = &a.status {
            for (wi, w) in r.windows.iter().enumerate() {
                if w.is_current(now) {
                    out.push(WindowRef {
                        account: ai,
                        window: wi,
                        percent: w.percent_used.value(),
                    });
                }
            }
        }
    }
    // Stable sort: ties stay in Snapshot order.
    out.sort_by(|a, b| b.percent.total_cmp(&a.percent));
    out
}

/// A Window Reset ahead of now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResetRef {
    pub account: usize,
    pub window: usize,
    pub at: UnixTime,
}

/// Every Window Reset after `now` of the Accounts whose last read answered, soonest first; equal
/// times keep Snapshot order.
pub fn next_resets(snapshot: &Snapshot, now: UnixTime) -> Vec<ResetRef> {
    let mut out: Vec<ResetRef> = Vec::new();
    for (ai, a) in snapshot.accounts.iter().enumerate() {
        if let AccountStatus::Ok(r) = &a.status {
            for (wi, w) in r.windows.iter().enumerate() {
                if let Some(at) = w.resets_at.filter(|t| t.0 > now.0) {
                    out.push(ResetRef {
                        account: ai,
                        window: wi,
                        at,
                    });
                }
            }
        }
    }
    out.sort_by_key(|r| r.at.0);
    out
}

/// The shown Accounts that have a next Renewal Date, soonest first; equal dates keep Snapshot
/// order. `renewals` holds each Account's next Renewal Date by Account id (hidden Accounts may be
/// in it; they are left out because they are not in the shown Snapshot).
pub fn next_renewals(snapshot: &Snapshot, renewals: &[(String, CivilDate)]) -> Vec<(usize, CivilDate)> {
    let mut out: Vec<(usize, CivilDate)> = snapshot
        .accounts
        .iter()
        .enumerate()
        .filter_map(|(i, a)| renewals.iter().find(|(id, _)| *id == a.id).map(|(_, d)| (i, *d)))
        .collect();
    out.sort_by_key(|(_, d)| *d);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use headroom_core::{AccountSnapshot, AccountSource, Percent, ProviderId, UsageReport, UsageWindow};
    use hegel::TestCase;
    use hegel::generators as gs;

    const NOW: i64 = 1_800_000_000;

    /// An arbitrary shown Snapshot: Accounts that read OK (random windows, resets around NOW,
    /// some missing), broken logins and disabled ones.
    fn snapshot(tc: &TestCase) -> Snapshot {
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(6));
        let accounts = (0..n)
            .map(|i| {
                let kind = tc.draw(gs::integers::<u8>().min_value(0).max_value(3));
                let status = match kind {
                    0 => AccountStatus::Failed(ProviderError::LoginBroken {
                        provider: ProviderId::Codex,
                        reason: "401".into(),
                    }),
                    1 => AccountStatus::Disabled { reason: "off".into() },
                    _ => {
                        let count = tc.draw(gs::integers::<usize>().min_value(0).max_value(5));
                        let ws: Vec<(f64, Option<i64>)> = (0..count)
                            .map(|_| {
                                // Few distinct values too, so ties and equal reset times occur.
                                let p = if tc.draw(gs::booleans()) {
                                    tc.draw(gs::sampled_from(vec![0.0, 42.0, 88.0, 100.0]))
                                } else {
                                    tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0))
                                };
                                let r = if tc.draw(gs::booleans()) {
                                    tc.draw(gs::optional(gs::sampled_from(vec![NOW - 5, NOW, NOW + 60, NOW + 3600])))
                                } else {
                                    tc.draw(gs::optional(
                                        gs::integers::<i64>().min_value(NOW - 1000).max_value(NOW + 1000),
                                    ))
                                };
                                (p, r)
                            })
                            .collect();
                        AccountStatus::Ok(UsageReport {
                            reset_credits: None,
                            subscription: None,
                            balances: Vec::new(),
                            windows: ws
                                .iter()
                                .enumerate()
                                .map(|(j, (p, r))| UsageWindow {
                                    id: format!("w{j}"),
                                    label: format!("w{j}"),
                                    percent_used: Percent::clamped(*p).expect("finite"),
                                    resets_at: r.map(UnixTime),
                                    duration_secs: Some(18_000),
                                })
                                .collect(),
                        })
                    }
                };
                AccountSnapshot {
                    id: format!("codex:a{i}"),
                    provider: ProviderId::Codex,
                    source: AccountSource::Detected,
                    label: format!("a{i}"),
                    status,
                }
            })
            .collect();
        Snapshot {
            taken_at: UnixTime(NOW),
            accounts,
        }
    }

    fn window(s: &Snapshot, a: usize, w: usize) -> &UsageWindow {
        match &s.accounts[a].status {
            AccountStatus::Ok(r) => &r.windows[w],
            other => panic!("ranked a window of a non-OK Account: {other:?}"),
        }
    }

    // Requirement (#24): "tightest Usage Windows ranked" lists every current window of a read
    // Account exactly once, highest percent used first; the head is the tray's tightest value.
    #[hegel::test(test_cases = 500)]
    fn ranked_lists_every_current_window_once_tightest_first(tc: TestCase) {
        let s = snapshot(&tc);
        let now = UnixTime(NOW);
        let r = ranked(&s, now);
        for pair in r.windows(2) {
            assert!(pair[0].percent >= pair[1].percent, "not tightest first: {r:?}");
            if pair[0].percent == pair[1].percent {
                assert!(
                    (pair[0].account, pair[0].window) < (pair[1].account, pair[1].window),
                    "tie out of order"
                );
            }
        }
        let mut expected = Vec::new();
        for (ai, a) in s.accounts.iter().enumerate() {
            if let AccountStatus::Ok(rep) = &a.status {
                for (wi, w) in rep.windows.iter().enumerate() {
                    if w.resets_at.is_none_or(|t| t.0 > NOW) {
                        expected.push((ai, wi));
                    }
                }
            }
        }
        let mut got: Vec<(usize, usize)> = r.iter().map(|x| (x.account, x.window)).collect();
        got.sort();
        assert_eq!(got, expected);
        for x in &r {
            assert_eq!(x.percent, window(&s, x.account, x.window).percent_used.value());
        }
        let top = headroom_core::refresh::tightest(s.accounts.iter(), now).map(|(_, w)| w.percent_used.value());
        assert_eq!(
            r.first().map(|x| x.percent),
            top,
            "head differs from the tray's tightest"
        );
    }

    // Requirement (#24): "next Window Resets" holds every reset after now of a read Account, once,
    // soonest first.
    #[hegel::test(test_cases = 500)]
    fn next_resets_are_every_future_reset_soonest_first(tc: TestCase) {
        let s = snapshot(&tc);
        let r = next_resets(&s, UnixTime(NOW));
        for pair in r.windows(2) {
            assert!(pair[0].at.0 <= pair[1].at.0, "not soonest first: {r:?}");
        }
        let mut expected = Vec::new();
        for (ai, a) in s.accounts.iter().enumerate() {
            if let AccountStatus::Ok(rep) = &a.status {
                for (wi, w) in rep.windows.iter().enumerate() {
                    if let Some(t) = w.resets_at.filter(|t| t.0 > NOW) {
                        expected.push((ai, wi, t.0));
                    }
                }
            }
        }
        let mut got: Vec<(usize, usize, i64)> = r.iter().map(|x| (x.account, x.window, x.at.0)).collect();
        got.sort();
        assert_eq!(got, expected);
    }

    // Requirement (#24): "next Renewal Dates" lists each shown Account with a Renewal Date once,
    // soonest first, and no Account that is not shown.
    #[hegel::test(test_cases = 500)]
    fn next_renewals_are_shown_accounts_soonest_first(tc: TestCase) {
        let s = snapshot(&tc);
        let days: Vec<(u8, u8)> = tc.draw(gs::vecs(gs::tuples2(
            gs::integers::<u8>().min_value(0).max_value(8),
            gs::integers::<u8>().min_value(1).max_value(28),
        )));
        let mut renewals: Vec<(String, CivilDate)> = Vec::new();
        for (i, d) in days {
            let id = format!("codex:a{i}");
            if !renewals.iter().any(|(x, _)| *x == id) {
                renewals.push((id, CivilDate::new(2026, 12, d).expect("valid")));
            }
        }
        let r = next_renewals(&s, &renewals);
        for pair in r.windows(2) {
            assert!(pair[0].1 <= pair[1].1, "not soonest first: {r:?}");
        }
        let mut got: Vec<usize> = r.iter().map(|(i, _)| *i).collect();
        got.sort();
        let expected: Vec<usize> = (0..s.accounts.len())
            .filter(|i| renewals.iter().any(|(id, _)| *id == s.accounts[*i].id))
            .collect();
        assert_eq!(got, expected);
        for (i, d) in &r {
            assert!(renewals.contains(&(s.accounts[*i].id.clone(), *d)));
        }
    }

    // Requirement (#24): Accounts by status counts every shown Account once.
    #[hegel::test(test_cases = 300)]
    fn status_counts_cover_every_account(tc: TestCase) {
        let s = snapshot(&tc);
        let c = by_status(&s);
        assert_eq!(c.total(), s.accounts.len());
        let ok = s
            .accounts
            .iter()
            .filter(|a| matches!(a.status, AccountStatus::Ok(_)))
            .count();
        assert_eq!(c.ok, ok);
    }
}

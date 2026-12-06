//! The tray popup (docs/design.md, Tray popup): a pure model built from the Snapshot, then drawn
//! with the shared Hairline components.

use chrono::{DateTime, Local};
use headroom::hairline::{self, Ink, Limit, label, space, ty};
use headroom::limits::{self, Pace, WARN_AT};
use headroom_core::{
    AccountId, AccountSnapshot, AccountSource, AccountStatus, Balance, ProviderError, ProviderId, Snapshot, UnixTime,
    UsageReport,
};
use rune::{El, SystemMaterial, Tx, col, row};

/// The Snapshot with Account `id` moved to the front (a clicked notification opens the popup at
/// it; the popup still groups by Provider).
pub fn focused_first(mut snapshot: Snapshot, id: &str) -> Snapshot {
    if let Some(i) = snapshot.accounts.iter().position(|a| a.id == id) {
        let a = snapshot.accounts.remove(i);
        snapshot.accounts.insert(0, a);
    }
    snapshot
}

/// The Snapshot without the Accounts the user hid.
pub fn without_hidden(snapshot: &Snapshot, hidden: &[AccountId]) -> Snapshot {
    Snapshot {
        taken_at: snapshot.taken_at,
        accounts: snapshot
            .accounts
            .iter()
            .filter(|a| !hidden.iter().any(|h| h.as_str() == a.id))
            .cloned()
            .collect(),
    }
}

/// The last successful reading of an Account, kept so a failed read shows the last values dimmed.
#[derive(Clone, Debug, PartialEq)]
pub struct LastOk {
    pub id: String,
    pub report: UsageReport,
    pub taken_at: UnixTime,
}

/// Replaces each Account's last successful reading with the one in `snapshot`, if it read.
pub fn remember_ok(last: &mut Vec<LastOk>, snapshot: &Snapshot) {
    for a in &snapshot.accounts {
        if let AccountStatus::Ok(report) = &a.status {
            last.retain(|l| l.id != a.id);
            last.push(LastOk {
                id: a.id.clone(),
                report: report.clone(),
                taken_at: snapshot.taken_at,
            });
        }
    }
}

/// What the popup needs to know, beside the clock.
pub struct Input<'a> {
    /// The shown Snapshot (hidden Accounts already left out); None before the first read.
    pub snapshot: Option<&'a Snapshot>,
    pub last_ok: &'a [LastOk],
    pub retry_at: &'a dyn Fn(&str) -> Option<UnixTime>,
    pub reading: bool,
    pub interval_secs: u64,
    /// Provider order for the sections.
    pub order: &'a [ProviderId],
    pub now: UnixTime,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Header {
    /// No saved data yet: skeleton rows.
    FirstFetch,
    NoAccounts,
    /// Every Account's last read got no answer.
    Offline {
        since: Option<UnixTime>,
    },
    Limits {
        over: usize,
        next_refill: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// The login no longer works; `fix` says what to do.
    LoginExpired { fix: String },
    /// The read failed; `try_again` offers Refresh now.
    Error { text: String, try_again: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountView {
    pub id: String,
    pub label: String,
    pub plan: Option<String>,
    pub source: &'static str,
    pub notice: Option<Notice>,
    pub limits: Vec<Limit>,
    pub balances: Vec<String>,
    pub reset_credits: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub provider: ProviderId,
    pub accounts: Vec<AccountView>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub header: Header,
    pub sections: Vec<Section>,
    pub footer: String,
}

fn source_name(s: AccountSource) -> &'static str {
    match s {
        AccountSource::SignedIn => "Signed in",
        AccountSource::Detected => "Detected",
        AccountSource::ProxyHub => "Proxy Hub",
    }
}

fn every(secs: u64) -> String {
    let m = secs.div_ceil(60).max(1);
    if m == 1 {
        "every minute".into()
    } else {
        format!("every {m} minutes")
    }
}

fn clock(t: UnixTime) -> String {
    match DateTime::from_timestamp(t.0, 0) {
        Some(t) => t.with_timezone(&Local).format("%H:%M").to_string(),
        None => t.0.to_string(),
    }
}

fn balance_line(b: &Balance) -> String {
    match b.limit_usd {
        Some(limit) => format!("{}: ${:.2} left of ${limit:.2}", b.label, b.remaining_usd),
        None => format!("{}: ${:.2} left", b.label, b.remaining_usd),
    }
}

fn limits_of(report: &UsageReport, now: UnixTime, stale: bool) -> Vec<Limit> {
    report
        .windows
        .iter()
        .map(|w| {
            let current = w.is_current(now);
            let elapsed = limits::elapsed_share(w.resets_at, w.duration_secs, now).filter(|_| current);
            let percent = current.then(|| w.percent_used.value());
            Limit {
                label: w.label.clone(),
                percent,
                elapsed,
                reset: w.resets_at.and_then(|r| limits::reset_label(r, now, &Local)),
                pace: percent.zip(elapsed).map(|(p, e)| Pace::of(p, e).text()),
                stale,
            }
        })
        .collect()
}

fn account_view(a: &AccountSnapshot, input: &Input) -> AccountView {
    let now = input.now;
    let (report, notice) = match &a.status {
        AccountStatus::Ok(r) => (Some(r), None),
        AccountStatus::Failed(e) => {
            let notice = match e {
                ProviderError::LoginBroken { provider, .. } => Notice::LoginExpired {
                    fix: match a.source {
                        AccountSource::Detected => format!("Sign in again in {}.", provider.local_tool()),
                        AccountSource::ProxyHub => {
                            "Sign in again on the Proxy Hub, or connect it again if its management key changed.".into()
                        }
                        _ => format!("Sign in again from the tray menu: Add account: {}.", provider.name()),
                    },
                },
                ProviderError::BackingOff { .. } => Notice::Error {
                    text: match (input.retry_at)(&a.id) {
                        Some(t) if t.0 > now.0 => format!(
                            "Couldn't read usage: rate limited. Trying again at {} (in {}).",
                            clock(t),
                            limits::countdown(t.0 - now.0)
                        ),
                        _ => "Couldn't read usage: rate limited. Trying again soon.".into(),
                    },
                    try_again: false,
                },
                ProviderError::UnexpectedResponse { reason, .. } => Notice::Error {
                    text: format!(
                        "Couldn't read usage: unexpected response ({reason}). Retrying {}.",
                        every(input.interval_secs)
                    ),
                    try_again: true,
                },
                ProviderError::Network { provider, .. } => Notice::Error {
                    text: format!(
                        "Couldn't reach {}. Retrying {}.",
                        provider.name(),
                        every(input.interval_secs)
                    ),
                    try_again: true,
                },
            };
            let last = input.last_ok.iter().find(|l| l.id == a.id).map(|l| &l.report);
            (last, Some(notice))
        }
        AccountStatus::Unreadable(e) => (
            None,
            Some(Notice::Error {
                text: format!("Couldn't read the login: {e}"),
                try_again: true,
            }),
        ),
        AccountStatus::Disabled { reason } => (
            None,
            Some(Notice::Error {
                text: format!("Disabled: {reason}."),
                try_again: false,
            }),
        ),
    };
    let stale = notice.is_some();
    AccountView {
        id: a.id.clone(),
        label: a.label.clone(),
        plan: report.and_then(|r| r.subscription.clone()),
        source: source_name(a.source),
        notice,
        limits: report.map(|r| limits_of(r, now, stale)).unwrap_or_default(),
        balances: report
            .map(|r| r.balances.iter().map(balance_line).collect())
            .unwrap_or_default(),
        reset_credits: report.and_then(|r| r.reset_credits).filter(|n| *n > 0),
    }
}

/// The popup model for the shown Snapshot.
pub fn model(input: &Input) -> Model {
    let footer = if input.reading {
        "Updating…".to_owned()
    } else {
        match input.snapshot {
            Some(s) if input.now.0 - s.taken_at.0 < 60 => "Updated just now".into(),
            Some(s) => format!("Updated {} ago", limits::countdown(input.now.0 - s.taken_at.0)),
            None => String::new(),
        }
    };
    let Some(snapshot) = input.snapshot else {
        return Model {
            header: Header::FirstFetch,
            sections: Vec::new(),
            footer,
        };
    };
    if snapshot.is_empty() {
        return Model {
            header: Header::NoAccounts,
            sections: Vec::new(),
            footer,
        };
    }
    let mut providers: Vec<ProviderId> = input
        .order
        .iter()
        .copied()
        .filter(|p| snapshot.accounts.iter().any(|a| a.provider == *p))
        .collect();
    for a in &snapshot.accounts {
        if !providers.contains(&a.provider) {
            providers.push(a.provider);
        }
    }
    let sections: Vec<Section> = providers
        .into_iter()
        .map(|p| Section {
            provider: p,
            accounts: snapshot
                .accounts
                .iter()
                .filter(|a| a.provider == p)
                .map(|a| account_view(a, input))
                .collect(),
        })
        .collect();
    let offline = snapshot
        .accounts
        .iter()
        .all(|a| matches!(a.status, AccountStatus::Failed(ProviderError::Network { .. })));
    let header = if offline {
        Header::Offline {
            since: input.last_ok.iter().map(|l| l.taken_at).max(),
        }
    } else {
        let fresh = || {
            snapshot.accounts.iter().filter_map(|a| match &a.status {
                AccountStatus::Ok(r) => Some((a, r)),
                _ => None,
            })
        };
        let over = fresh()
            .flat_map(|(_, r)| r.current_windows(input.now))
            .filter(|w| w.percent_used.value() >= WARN_AT)
            .count();
        let next = fresh()
            .flat_map(|(a, r)| r.current_windows(input.now).map(move |w| (a, w)))
            .filter_map(|(a, w)| w.resets_at.map(|t| (t, a, w)))
            .min_by_key(|(t, _, _)| t.0);
        Header::Limits {
            over,
            next_refill: next.map(|(t, a, w)| {
                format!(
                    "Next refill: {} {} {} in {}",
                    a.provider.name(),
                    a.label,
                    w.label.to_lowercase(),
                    limits::countdown(t.0 - input.now.0)
                )
            }),
        }
    };
    Model {
        header,
        sections,
        footer,
    }
}

/// Actions the popup's controls run.
pub struct Actions {
    pub refresh: fn(),
    pub dashboard: fn(),
    pub settings: fn(),
}

fn press<S: 'static>(el: El, f: fn()) -> El {
    el.on_press_tx(move |_: &mut S, tx: &mut Tx| {
        f();
        let _ = tx;
    })
}

fn close_after<S: 'static>(el: El, f: fn()) -> El {
    el.on_press_tx(move |_: &mut S, tx: &mut Tx| {
        tx.close_window();
        f();
    })
}

fn header_el<S: 'static>(m: &Model, sign_in: Option<&str>, ink: &Ink, actions: &Actions) -> El {
    let (title, sub) = match &m.header {
        Header::FirstFetch => (
            "Checking accounts…".to_owned(),
            "This takes a few seconds the first time.".to_owned(),
        ),
        Header::NoAccounts => (
            "No accounts yet".to_owned(),
            "Sign in to a Provider's tool, or add an account from the tray menu.".to_owned(),
        ),
        Header::Offline { since } => (
            "Offline".to_owned(),
            match since {
                Some(t) => format!("Showing values from {}.", clock(*t)),
                None => "No saved values yet.".to_owned(),
            },
        ),
        Header::Limits { over, next_refill } => (
            match over {
                0 => format!("All limits under {WARN_AT}%"),
                1 => format!("1 limit over {WARN_AT}%"),
                n => format!("{n} limits over {WARN_AT}%"),
            },
            next_refill.clone().unwrap_or_default(),
        ),
    };
    let refresh_label = if matches!(m.header, Header::Offline { .. }) {
        "Retry now"
    } else {
        "Refresh"
    };
    let mut text_col = col()
        .key("summary")
        .grow(1.0)
        .gap(2.0)
        .child(label(title, ty::SUMMARY, ink.ink).key("summary-title"));
    if !sub.is_empty() {
        text_col = text_col.child(label(sub, ty::BODY, ink.muted).key("summary-sub").wrap());
    }
    if let Some(s) = sign_in {
        text_col = text_col.child(label(s.to_owned(), ty::SMALL, ink.fill_t).key("sign-in").wrap());
    }
    row()
        .key("header")
        .w_full()
        .px(space::INSET)
        .pt(14.0)
        .pb(12.0)
        .gap(space::ITEM)
        .child(text_col)
        .child(press::<S>(
            hairline::button_sm("refresh", refresh_label, ink),
            actions.refresh,
        ))
}

fn notice_el<S: 'static>(key: &str, n: &Notice, ink: &Ink, actions: &Actions) -> El {
    let (line, button) = match n {
        Notice::LoginExpired { fix } => (format!("⚠ Login expired. {fix}"), None),
        Notice::Error { text, try_again } => (text.clone(), try_again.then_some("Try again")),
    };
    let mut r = row()
        .key(key.to_owned())
        .w_full()
        .gap(space::ITEM)
        .items_center()
        .py(2.0)
        .child(label(line, ty::SMALL, ink.crit_t).grow(1.0).wrap());
    if let Some(b) = button {
        r = r.child(press::<S>(
            hairline::button_sm(&format!("{key}-retry"), b, ink),
            actions.refresh,
        ));
    }
    r
}

fn account_el<S: 'static>(a: &AccountView, ink: &Ink, actions: &Actions) -> El {
    let k = &a.id;
    let mut name = row()
        .grow(1.0)
        .gap(6.0)
        .items_center()
        .child(label(a.label.clone(), ty::NAME, ink.ink).single_line().truncate());
    if let Some(plan) = &a.plan {
        name = name.child(label(plan.clone(), ty::SMALL, ink.muted).single_line());
    }
    let badge = row()
        .px(6.0)
        .h(16.0)
        .radius(8.0)
        .fill(ink.btn)
        .items_center()
        .child(label(a.source, ty::MICRO, ink.muted).single_line());
    let mut c = col().key(format!("acct-{k}")).w_full().gap(0.0).child(
        row()
            .key(format!("acct-{k}-head"))
            .w_full()
            .h(22.0)
            .items_center()
            .gap(space::ITEM)
            .child(name)
            .child(badge),
    );
    if let Some(n) = &a.notice {
        c = c.child(notice_el::<S>(&format!("acct-{k}-notice"), n, ink, actions));
    }
    for (i, l) in a.limits.iter().enumerate() {
        c = c.child(hairline::limit_row(&format!("acct-{k}-w{i}"), l, ink));
    }
    if a.notice.is_none() && a.limits.is_empty() && a.balances.is_empty() {
        c = c.child(label("No Usage Windows reported", ty::SMALL, ink.muted).key(format!("acct-{k}-none")));
    }
    for (i, b) in a.balances.iter().enumerate() {
        c = c.child(
            label(b.clone(), ty::SMALL, ink.muted)
                .key(format!("acct-{k}-b{i}"))
                .h(22.0)
                .opacity(if a.notice.is_some() { hairline::STALE } else { 1.0 }),
        );
    }
    if let Some(n) = a.reset_credits {
        let s = if n == 1 {
            "1 reset credit".to_owned()
        } else {
            format!("{n} reset credits")
        };
        c = c.child(label(s, ty::SMALL, ink.muted).key(format!("acct-{k}-credits")).pt(6.0));
    }
    c
}

fn first_fetch_el(ink: &Ink) -> El {
    let mut c = col().key("skeleton").w_full().px(space::INSET).py(12.0).gap(6.0);
    for i in 0..3 {
        c = c.child(
            row()
                .key(format!("skel-{i}"))
                .w_full()
                .h(space::LIMIT_ROW_H)
                .items_center()
                .gap(space::ROW_GAP)
                .child(hairline::skeleton(&format!("skel-{i}-l"), 60.0, 10.0, ink))
                .child(row().grow(1.0).h(4.0).radius(2.0).fill(ink.track))
                .child(hairline::skeleton(&format!("skel-{i}-p"), 28.0, 10.0, ink))
                .child(hairline::skeleton(&format!("skel-{i}-r"), 52.0, 10.0, ink)),
        );
    }
    c
}

/// The whole popup. `vibrancy`: the popup sits over the macOS popover material (`pop` fill);
/// otherwise it is opaque `bg`.
pub fn popup<S: 'static>(m: &Model, sign_in: Option<&str>, ink: &Ink, vibrancy: bool, actions: &Actions) -> El {
    let mut root = col().key("popup").w_full();
    root = if vibrancy {
        root.system_material(SystemMaterial::Popover).fill(ink.pop)
    } else {
        root.fill(ink.bg)
    };
    root = root
        .on_escape(|_: &mut S, tx: &mut Tx| tx.close_window())
        .child(header_el::<S>(m, sign_in, ink, actions));
    if m.header == Header::FirstFetch {
        root = root
            .child(hairline::hairline("hair-top", ink))
            .child(first_fetch_el(ink));
    }
    for s in &m.sections {
        root = root.child(hairline::hairline(&format!("hair-{}", s.provider.key()), ink));
        let mut sec = col()
            .key(format!("prov-{}", s.provider.key()))
            .w_full()
            .px(space::INSET)
            .pt(12.0)
            .pb(12.0)
            .gap(space::ITEM)
            .child(label(s.provider.name(), ty::PROVIDER, ink.ink).key(format!("prov-{}-name", s.provider.key())));
        for (i, a) in s.accounts.iter().enumerate() {
            if i > 0 {
                sec = sec.child(hairline::hairline(&format!("hair-{}", a.id), ink));
            }
            sec = sec.child(account_el::<S>(a, ink, actions));
        }
        root = root.child(sec);
    }
    root.child(hairline::hairline("hair-foot", ink)).child(
        row()
            .key("footer")
            .w_full()
            .px(space::INSET)
            .py(10.0)
            .items_center()
            .gap(space::ITEM)
            .child(
                label(m.footer.clone(), ty::SMALL, ink.muted)
                    .key("footer-updated")
                    .grow(1.0),
            )
            .child(close_after::<S>(
                hairline::button_sm("dashboard", "Dashboard", ink),
                actions.dashboard,
            ))
            .child(close_after::<S>(
                hairline::button_sm("settings", "Settings", ink),
                actions.settings,
            )),
    )
}

#[cfg(test)]
mod tests {
    use super::{Input, model};
    use headroom_core::{
        AccountSnapshot, AccountSource, AccountStatus, Percent, ProviderId, Snapshot, UnixTime, UsageReport,
        UsageWindow,
    };
    use hegel::TestCase;
    use hegel::generators as gs;

    // Requirement (#2, story 11; #21 criterion 3): the popup shows no percent for a window whose
    // Window Reset time has passed (reset <= now); a window whose reset is ahead, or that reports
    // none, shows its percent used.
    #[hegel::test(test_cases = 1000)]
    fn popup_shows_percent_only_for_windows_whose_reset_is_ahead(tc: TestCase) {
        let now = tc.draw(gs::integers::<i64>().min_value(-(1 << 40)).max_value(1 << 40));
        let windows: Vec<(f64, Option<i64>)> = tc.draw(
            gs::vecs(gs::tuples2(
                gs::floats::<f64>().min_value(0.0).max_value(100.0),
                gs::optional(
                    gs::integers::<i64>()
                        .min_value(now - 1_000_000)
                        .max_value(now + 1_000_000),
                ),
            ))
            .min_size(1),
        );
        let report = UsageReport {
            reset_credits: None,
            subscription: None,
            balances: Vec::new(),
            windows: windows
                .iter()
                .enumerate()
                .map(|(i, (pct, reset))| UsageWindow {
                    id: format!("w{i}"),
                    label: format!("w{i}"),
                    percent_used: Percent::clamped(*pct).expect("finite"),
                    resets_at: reset.map(UnixTime),
                    duration_secs: Some(18_000),
                })
                .collect(),
        };
        let snapshot = Snapshot {
            taken_at: UnixTime(now),
            accounts: vec![AccountSnapshot {
                id: "codex:a".into(),
                provider: ProviderId::Codex,
                source: AccountSource::Detected,
                label: "a@example.com".into(),
                status: AccountStatus::Ok(report),
            }],
        };
        let m = model(&Input {
            snapshot: Some(&snapshot),
            last_ok: &[],
            retry_at: &|_| None,
            reading: false,
            interval_secs: 300,
            order: &[ProviderId::Codex],
            now: UnixTime(now),
        });
        let limits = &m.sections[0].accounts[0].limits;
        assert_eq!(limits.len(), windows.len());
        for ((pct, reset), l) in windows.iter().zip(limits) {
            let passed = reset.is_some_and(|r| r <= now);
            if passed {
                assert_eq!(l.percent, None, "passed reset {reset:?} <= {now} shown as current");
                assert_eq!(l.elapsed, None, "a passed window shows no pace tick");
                assert_eq!(l.reset, None);
            } else {
                assert_eq!(l.percent, Some(*pct), "reset {reset:?} > {now}");
            }
        }
    }
}

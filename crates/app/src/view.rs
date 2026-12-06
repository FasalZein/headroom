//! The tray popup (docs/design.md, Tray popup): a pure model built from the Snapshot, then drawn
//! with the shared Hairline components.

use chrono::{DateTime, Local, NaiveDate};
use headroom::hairline::{self, Ink, Limit, label, space, ty};
use headroom::limits::{self, Pace};
use headroom_core::renewal::CivilDate;
use headroom_core::{
    AccountId, AccountRecord, AccountSnapshot, AccountSource, AccountStatus, AlertThresholds, Balance, ProviderError,
    ProviderId, Snapshot, UnixTime, UsageReport,
};
use rune::{El, ScrollSpec, SystemMaterial, Transition, Tx, col, row};

/// The Snapshot with Account `id` moved to the front (a clicked notification opens the popup at
/// it; the popup still groups by Provider).
pub fn focused_first(mut snapshot: Snapshot, id: &str) -> Snapshot {
    if let Some(i) = snapshot.accounts.iter().position(|a| a.id == id) {
        let a = snapshot.accounts.remove(i);
        snapshot.accounts.insert(0, a);
    }
    snapshot
}

/// The Snapshot as the user set it up in Settings: each stored Account under its stored label
/// (Rename), and no signed-in Account that is no longer stored (removed while its read ran).
pub fn as_stored(mut snapshot: Snapshot, stored: &[AccountRecord]) -> Snapshot {
    let find = |id: &str| stored.iter().find(|r| r.id.as_str() == id);
    snapshot
        .accounts
        .retain(|a| a.source != AccountSource::SignedIn || find(&a.id).is_some());
    for a in &mut snapshot.accounts {
        if let Some(r) = find(&a.id) {
            a.label.clone_from(&r.label);
        }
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
    /// When a login-broken Account's login stopped working.
    pub broken_since: &'a dyn Fn(&str) -> Option<UnixTime>,
    pub reading: bool,
    pub interval_secs: u64,
    /// Provider order for the sections.
    pub order: &'a [ProviderId],
    pub now: UnixTime,
    /// Each Account's next Renewal Date.
    pub renewals: &'a [(String, CivilDate)],
    /// Today in the local zone, for "Renews Dec 19 · 13d".
    pub today: CivilDate,
    /// 24-hour clock (system setting).
    pub h24: bool,
    /// Providers whose sign-in Headroom can start (Settings → Add account).
    pub sign_in: &'a [ProviderId],
    /// The user's warn and critical thresholds (Settings → Alerts).
    pub thresholds: AlertThresholds,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Header {
    /// No saved data yet: skeleton rows.
    FirstFetch,
    NoAccounts,
    /// Every Account's last read got no answer; `since`: the newest values shown.
    Offline {
        since: Option<String>,
    },
    Limits {
        over: usize,
        next_refill: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// The login no longer works: "Login expired 3h ago", `fix` says what to do, `sign_in` offers
    /// Headroom's own sign-in for the Provider.
    LoginExpired {
        ago: Option<String>,
        fix: String,
        sign_in: Option<ProviderId>,
    },
    /// The read failed; `try_again` offers Refresh now.
    Error { text: String, try_again: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountView {
    pub id: String,
    pub label: String,
    pub plan: Option<String>,
    pub source: &'static str,
    /// "Renews Dec 19 · 13d".
    pub renews: Option<String>,
    pub notice: Option<Notice>,
    pub limits: Vec<Limit>,
    pub balances: Vec<String>,
    pub reset_credits: Option<u32>,
    /// Claude and Codex Reset Credits can be spent from the popup.
    pub can_spend: bool,
    /// The inline confirm panel or the last spend's result (reset_spend::decorate).
    pub spend: Option<SpendView>,
}

/// The Reset Credit panel of one Account (docs/design.md, Reset credit).
#[derive(Clone, Debug, PartialEq)]
pub enum SpendView {
    /// Reading the Account's Reset Credits.
    Listing,
    /// The confirm panel; `kinds` lists the kinds to pick from when there is more than one.
    Armed {
        question: String,
        kinds: Vec<String>,
        selected: usize,
    },
    Resetting {
        question: String,
    },
    Failed {
        question: String,
        error: String,
    },
    /// A stored spend that may have gone through: Try again only.
    Held {
        text: String,
    },
    Done {
        text: String,
    },
    Refused {
        text: String,
    },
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
    /// The refresh interval, for "Retrying every minute".
    pub interval_secs: u64,
    /// The user's warn and critical thresholds (Settings → Alerts).
    pub thresholds: AlertThresholds,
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

fn clock(t: UnixTime, h24: bool) -> String {
    match DateTime::from_timestamp(t.0, 0) {
        Some(t) => t
            .with_timezone(&Local)
            .format(if h24 { "%H:%M" } else { "%-I:%M%P" })
            .to_string(),
        None => t.0.to_string(),
    }
}

fn naive(d: CivilDate) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(d.year(), u32::from(d.month()), u32::from(d.day()))
}

/// "Renews Dec 19 · 13d" ("· today" on the day).
pub fn renews_label(next: CivilDate, today: CivilDate) -> Option<String> {
    let (n, t) = (naive(next)?, naive(today)?);
    let days = (n - t).num_days();
    let when = if days == 0 {
        "today".to_owned()
    } else {
        format!("{days}d")
    };
    Some(format!("Renews {} · {when}", n.format("%b %-d")))
}

/// Today in the local zone.
pub fn today() -> CivilDate {
    use chrono::Datelike;
    let d = Local::now().date_naive();
    match CivilDate::new(d.year(), d.month() as u8, d.day() as u8) {
        Ok(c) => c,
        Err(e) => unreachable!("chrono gave a valid date {d}: {e}"),
    }
}

/// Each Account's next Renewal Date on or after `today`, from the state store.
pub fn next_renewals(store: &headroom_core::Store, today: CivilDate) -> Vec<(String, CivilDate)> {
    match store.renewals() {
        Ok(rs) => rs
            .into_iter()
            .filter_map(|r| Some((r.account_id.as_str().to_owned(), r.schedule.next_on_or_after(today)?)))
            .collect(),
        Err(e) => {
            eprintln!("headroom: {e}");
            Vec::new()
        }
    }
}

/// The Provider list's height cap: min(720, screen height − 40) less the header and footer.
pub fn list_cap() -> f32 {
    static CAP: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        let screen = rune::displays()
            .first()
            .map_or(900.0, |d| d.size.1 as f32 / d.scale as f32);
        720f32.min(screen - 40.0) - 150.0
    })
}

fn balance_line(b: &Balance) -> String {
    match b.limit_usd {
        Some(limit) => format!("{}: ${:.2} left of ${limit:.2}", b.label, b.remaining_usd),
        None => format!("{}: ${:.2} left", b.label, b.remaining_usd),
    }
}

fn limits_of(report: &UsageReport, now: UnixTime, stale: bool, h24: bool, thresholds: AlertThresholds) -> Vec<Limit> {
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
                reset: w.resets_at.and_then(|r| limits::reset_label(r, now, &Local, h24)),
                pace: percent.zip(elapsed).map(|(p, e)| Pace::of(p, e).text()),
                stale,
                thresholds,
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
                    ago: (input.broken_since)(&a.id).map(|t| {
                        if now.0 - t.0 < 60 {
                            "just now".to_owned()
                        } else {
                            format!("{} ago", limits::countdown(now.0 - t.0))
                        }
                    }),
                    fix: match a.source {
                        AccountSource::Detected => format!("Sign in again in {}.", provider.local_tool()),
                        AccountSource::ProxyHub => {
                            "Sign in again on the Proxy Hub, or connect it again if its management key changed.".into()
                        }
                        _ => "Sign in again.".to_owned(),
                    },
                    sign_in: (a.source != AccountSource::ProxyHub && input.sign_in.contains(provider))
                        .then_some(*provider),
                },
                ProviderError::BackingOff { .. } => Notice::Error {
                    text: match (input.retry_at)(&a.id) {
                        Some(t) if t.0 > now.0 => format!(
                            "Couldn't read usage: rate limited. Trying again at {} (in {}).",
                            clock(t, input.h24),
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
        renews: input
            .renewals
            .iter()
            .find(|(id, _)| *id == a.id)
            .and_then(|(_, d)| renews_label(*d, input.today)),
        notice,
        limits: report
            .map(|r| limits_of(r, now, stale, input.h24, input.thresholds))
            .unwrap_or_default(),
        balances: report
            .map(|r| r.balances.iter().map(balance_line).collect())
            .unwrap_or_default(),
        reset_credits: report.and_then(|r| r.reset_credits).filter(|n| *n > 0),
        can_spend: matches!(a.provider, ProviderId::Claude | ProviderId::Codex),
        spend: None,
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
    let done = |header| Model {
        header,
        sections: Vec::new(),
        footer: footer.clone(),
        interval_secs: input.interval_secs,
        thresholds: input.thresholds,
    };
    let Some(snapshot) = input.snapshot else {
        return done(Header::FirstFetch);
    };
    if snapshot.is_empty() {
        // An empty Snapshot while a read runs is not yet an answer: keep the first-fetch skeleton.
        return done(if input.reading && input.last_ok.is_empty() {
            Header::FirstFetch
        } else {
            Header::NoAccounts
        });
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
            since: input
                .last_ok
                .iter()
                .map(|l| l.taken_at)
                .max()
                .map(|t| clock(t, input.h24)),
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
            .filter(|w| w.percent_used.value() >= f64::from(input.thresholds.warn()))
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
        interval_secs: input.interval_secs,
        thresholds: input.thresholds,
    }
}

/// Actions the popup's controls run.
pub struct Actions {
    pub refresh: fn(),
    /// Starts Headroom's sign-in for a Provider (the tray menu's Add account).
    pub sign_in: fn(ProviderId),
    pub dashboard: fn(),
    pub settings: fn(),
    /// Opens Settings with the Add account sheet (the no-accounts state).
    pub add_account: fn(),
    pub credit: CreditActions,
    /// Escape: cancels an open Reset Credit panel; false when none is open (the popup closes).
    pub escape: fn(&[String]) -> bool,
}

/// The Reset Credit panel's actions (popup and the Dashboard drawer): Use credit, Cancel (and OK),
/// Reset now, Try again, a kind; by Account id.
#[derive(Clone, Copy)]
pub struct CreditActions {
    pub use_credit: fn(&str),
    pub cancel: fn(&str),
    pub confirm: fn(&str),
    pub retry: fn(&str),
    pub select: fn(&str, usize),
}

fn press_id<S: 'static>(el: El, f: fn(&str), id: &str) -> El {
    let id = id.to_owned();
    el.on_press_tx(move |_: &mut S, _: &mut Tx| f(&id))
}

/// The one primary button of the confirm panel: `pri` fill, `pri-ink` label.
/// The no-accounts state's copy, shared by the popup and the Dashboard (docs/design.md, States).
pub const NO_ACCOUNTS: &str = "No accounts yet";
pub const NO_ACCOUNTS_SUB: &str = "Headroom found no logins on this Mac. Add an account to see its limits.";

/// The no-accounts state's one primary button: opens Settings with the Add account sheet.
pub fn add_account_button(key: &str, ink: &Ink) -> El {
    button_primary(key, "Add account", ink)
}

fn button_primary(key: &str, text_: &str, ink: &Ink) -> El {
    row()
        .key(key.to_owned())
        .h(24.0)
        .px(10.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.pri)
        .items_center()
        .role("button")
        .label(text_.to_owned())
        .child(label(text_.to_owned(), ty::BUTTON, ink.pri_ink).single_line())
}

/// The Reset Credit row and its inline confirm panel (docs/design.md, Reset credit). `use_label`
/// names the button that opens the panel ("Use credit" in the popup, "Use reset credit" in the
/// Dashboard drawer).
pub fn credit_el<S: 'static>(
    a: &AccountView,
    n: Option<u32>,
    use_label: &str,
    ink: &Ink,
    actions: &CreditActions,
) -> El {
    let k = &a.id;
    let count = match n {
        Some(1) => "1 reset credit".to_owned(),
        Some(n) => format!("{n} reset credits"),
        None => "No reset credits left".to_owned(),
    };
    let panel = |q: &str| {
        col()
            .key(format!("acct-{k}-confirm"))
            .w_full()
            .mt(6.0)
            .px(12.0)
            .py(12.0)
            .gap(space::ITEM)
            .radius(8.0)
            .fill(ink.btn)
            .role("alertdialog")
            .label("Confirm reset".to_owned())
            .child(label(q.to_owned(), ty::BODY, ink.ink).wrap())
    };
    let actions_row = || {
        row()
            .key(format!("acct-{k}-confirm-acts"))
            .w_full()
            .gap(space::ITEM)
            .items_center()
    };
    match &a.spend {
        None => {
            let r = row()
                .key(format!("acct-{k}-credits"))
                .w_full()
                .pt(6.0)
                .items_center()
                .child(label(count, ty::SMALL, ink.muted).grow(1.0).single_line());
            if a.can_spend && n.is_some() {
                r.child(press_id::<S>(
                    hairline::button_sm(&format!("acct-{k}-use-credit"), use_label, ink),
                    actions.use_credit,
                    k,
                ))
            } else {
                r
            }
        }
        Some(SpendView::Listing) => row()
            .key(format!("acct-{k}-credits"))
            .w_full()
            .pt(6.0)
            .h(30.0)
            .items_center()
            .child(label("Checking reset credits…", ty::SMALL, ink.muted).single_line()),
        Some(SpendView::Held { text }) => col()
            .key(format!("acct-{k}-confirm"))
            .w_full()
            .mt(6.0)
            .px(12.0)
            .py(12.0)
            .gap(space::ITEM)
            .radius(8.0)
            .fill(ink.btn)
            .role("alertdialog")
            .label("Previous reset".to_owned())
            .child(
                label(text.clone(), ty::BODY, ink.ink)
                    .key(format!("acct-{k}-held"))
                    .wrap(),
            )
            .child(actions_row().child(row().grow(1.0)).child(press_id::<S>(
                button_primary(&format!("acct-{k}-try-again"), "Try again", ink),
                actions.retry,
                k,
            ))),
        Some(SpendView::Armed {
            question,
            kinds,
            selected,
        }) => panel(question).child(
            actions_row()
                .children(kinds.iter().enumerate().map(|(i, name)| {
                    let select = actions.select;
                    let id = k.clone();
                    let chip = hairline::button_sm(&format!("acct-{k}-kind-{i}"), name, ink);
                    let chip = if i == *selected { chip.fill(ink.sel) } else { chip };
                    chip.on_press_tx(move |_: &mut S, _: &mut Tx| select(&id, i))
                }))
                .child(row().grow(1.0))
                .child(press_id::<S>(
                    hairline::button_sm(&format!("acct-{k}-cancel"), "Cancel", ink),
                    actions.cancel,
                    k,
                ))
                .child(press_id::<S>(
                    button_primary(&format!("acct-{k}-reset-now"), "Reset now", ink),
                    actions.confirm,
                    k,
                )),
        ),
        Some(SpendView::Resetting { question }) => panel(question).child(
            actions_row()
                .child(row().grow(1.0))
                .child(hairline::button_sm(&format!("acct-{k}-cancel"), "Cancel", ink).opacity(0.45))
                .child(button_primary(&format!("acct-{k}-resetting"), "Resetting…", ink).opacity(0.45)),
        ),
        Some(SpendView::Failed { question, error }) => panel(question)
            .child(
                label(error.clone(), ty::SMALL, ink.crit_t)
                    .key(format!("acct-{k}-spend-error"))
                    .wrap(),
            )
            .child(
                actions_row()
                    .child(row().grow(1.0))
                    .child(press_id::<S>(
                        hairline::button_sm(&format!("acct-{k}-cancel"), "Cancel", ink),
                        actions.cancel,
                        k,
                    ))
                    .child(press_id::<S>(
                        button_primary(&format!("acct-{k}-try-again"), "Try again", ink),
                        actions.retry,
                        k,
                    )),
            ),
        Some(SpendView::Done { text: t }) | Some(SpendView::Refused { text: t }) => {
            let color = if matches!(a.spend, Some(SpendView::Refused { .. })) {
                ink.crit_t
            } else {
                ink.muted
            };
            col()
                .key(format!("acct-{k}-credits"))
                .w_full()
                .pt(6.0)
                .gap(4.0)
                .child(
                    row()
                        .key(format!("acct-{k}-spend-result"))
                        .w_full()
                        .items_center()
                        .gap(space::ITEM)
                        .child(label(t.clone(), ty::SMALL, color).grow(1.0).shrink().wrap())
                        .child(press_id::<S>(
                            hairline::button_sm(&format!("acct-{k}-ok"), "OK", ink),
                            actions.cancel,
                            k,
                        )),
                )
                .child(
                    label(count, ty::SMALL, ink.muted)
                        .key(format!("acct-{k}-credit-count"))
                        .single_line(),
                )
        }
    }
}

fn press<S: 'static>(el: El, f: fn()) -> El {
    el.on_press_tx(move |_: &mut S, _: &mut Tx| f())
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
        Header::NoAccounts => (NO_ACCOUNTS.to_owned(), NO_ACCOUNTS_SUB.to_owned()),
        Header::Offline { since } => (
            "Offline".to_owned(),
            match since {
                Some(t) => format!("Showing values from {t}. Retrying {}.", every(m.interval_secs)),
                None => format!("No saved values yet. Retrying {}.", every(m.interval_secs)),
            },
        ),
        Header::Limits { over, next_refill } => (
            match over {
                0 => format!("All limits under {}%", m.thresholds.warn()),
                1 => format!("1 limit over {}%", m.thresholds.warn()),
                n => format!("{n} limits over {}%", m.thresholds.warn()),
            },
            next_refill.clone().unwrap_or_default(),
        ),
    };
    let refresh = if matches!(m.header, Header::Offline { .. }) {
        hairline::button_sm("refresh", "Retry now", ink)
    } else {
        hairline::icon_button("refresh", "↻", "Refresh now", ink)
    };
    let mut text_col = col()
        .key("summary")
        .grow(1.0)
        .shrink()
        .gap(2.0)
        .child(label(title, ty::SUMMARY, ink.ink).key("summary-title"));
    if !sub.is_empty() {
        text_col = text_col.child(label(sub, ty::BODY, ink.muted).key("summary-sub").wrap());
    }
    if let Some(s) = sign_in {
        text_col = text_col.child(label(s.to_owned(), ty::SMALL, ink.fill_t).key("sign-in").wrap());
    }
    if m.header == Header::NoAccounts {
        text_col = text_col.child(row().pt(8.0).child(close_after::<S>(
            add_account_button("add-account", ink),
            actions.add_account,
        )));
    }
    row()
        .key("header")
        .w_full()
        .px(space::INSET)
        .pt(14.0)
        .pb(12.0)
        .gap(space::ITEM)
        .child(text_col)
        .child(press::<S>(refresh, actions.refresh))
}

fn notice_el<S: 'static>(key: &str, n: &Notice, ink: &Ink, actions: &Actions) -> El {
    let r = row()
        .key(key.to_owned())
        .w_full()
        .gap(space::ITEM)
        .items_center()
        .py(2.0);
    match n {
        Notice::LoginExpired { ago, fix, sign_in } => {
            let line = match ago {
                Some(ago) => format!("⚠ Login expired {ago}. {fix}"),
                None => format!("⚠ Login expired. {fix}"),
            };
            let r = r.child(label(line, ty::SMALL, ink.crit_t).grow(1.0).shrink().wrap());
            match *sign_in {
                Some(p) => {
                    let f = actions.sign_in;
                    r.child(
                        hairline::button_sm(&format!("{key}-sign-in"), "Sign in", ink).on_press_tx(
                            move |_: &mut S, tx: &mut Tx| {
                                tx.close_window();
                                f(p);
                            },
                        ),
                    )
                }
                None => r,
            }
        }
        Notice::Error { text, try_again } => {
            let r = r.child(label(text.clone(), ty::SMALL, ink.crit_t).grow(1.0).shrink().wrap());
            if *try_again {
                r.child(press::<S>(
                    hairline::button_sm(&format!("{key}-retry"), "Try again", ink),
                    actions.refresh,
                ))
            } else {
                r
            }
        }
    }
}

fn account_el<S: 'static>(a: &AccountView, ink: &Ink, actions: &Actions) -> El {
    let k = &a.id;
    let mut name = row()
        .grow(1.0)
        .shrink()
        .gap(6.0)
        .items_center()
        .child(label(a.label.clone(), ty::NAME, ink.ink).single_line().truncate());
    let detail = match &a.plan {
        Some(plan) => format!("{plan} · {}", a.source),
        None => a.source.to_owned(),
    };
    name = name.child(
        label(detail, ty::SMALL, ink.muted)
            .key(format!("acct-{k}-detail"))
            .single_line(),
    );
    let mut c = col().key(format!("acct-{k}")).w_full().gap(0.0).child(
        row()
            .key(format!("acct-{k}-head"))
            .w_full()
            .h(22.0)
            .items_center()
            .gap(space::ITEM)
            .child(name)
            .children(a.renews.clone().map(|r| {
                label(r, ty::SMALL, ink.muted)
                    .key(format!("acct-{k}-renews"))
                    .single_line()
            })),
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
    if a.reset_credits.is_some() || a.spend.is_some() {
        c = c.child(credit_el::<S>(a, a.reset_credits, "Use credit", ink, &actions.credit));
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
/// otherwise it is opaque `bg`. The Provider list scrolls past `max_list_h`; header and footer
/// stay put.
pub fn popup<S: 'static>(
    m: &Model,
    sign_in: Option<&str>,
    ink: &Ink,
    vibrancy: bool,
    max_list_h: f32,
    actions: &Actions,
) -> El {
    let mut root = col()
        .key("popup")
        .w_full()
        .radius(space::RADIUS_POPUP)
        .border(0.5, ink.hair)
        // Opens with a fade (Rune makes it instant under Reduce Motion); closes with none.
        .transition(Transition::opacity());
    root = if vibrancy {
        root.system_material(SystemMaterial::Popover).fill(ink.pop)
    } else {
        root.fill(ink.bg)
    };
    root = root
        .on_escape({
            let escape = actions.escape;
            // The Accounts whose panel is on screen and can be cancelled.
            let shown: Vec<String> = m
                .sections
                .iter()
                .flat_map(|s| &s.accounts)
                .filter(|a| {
                    a.spend
                        .as_ref()
                        .is_some_and(|s| !matches!(s, SpendView::Resetting { .. } | SpendView::Held { .. }))
                })
                .map(|a| a.id.clone())
                .collect();
            move |_: &mut S, tx: &mut Tx| {
                if !escape(&shown) {
                    tx.close_window();
                }
            }
        })
        .child(header_el::<S>(m, sign_in, ink, actions));
    if m.header == Header::FirstFetch {
        root = root
            .child(hairline::hairline("hair-top", ink))
            .child(first_fetch_el(ink));
    }
    let mut list = col()
        .key("providers")
        .w_full()
        .max_h(max_list_h)
        .scroll(ScrollSpec::default());
    for s in &m.sections {
        list = list.child(hairline::hairline(&format!("hair-{}", s.provider.key()), ink));
        let mut sec = col()
            .key(format!("prov-{}", s.provider.key()))
            .w_full()
            .px(space::INSET)
            .pt(12.0)
            .pb(12.0)
            .gap(space::ITEM)
            .child(
                row()
                    .gap(6.0)
                    .items_center()
                    .child(hairline::monogram(s.provider.name(), ink))
                    .child(
                        label(s.provider.name(), ty::PROVIDER, ink.ink).key(format!("prov-{}-name", s.provider.key())),
                    ),
            );
        for (i, a) in s.accounts.iter().enumerate() {
            if i > 0 {
                sec = sec.child(hairline::hairline(&format!("hair-{}", a.id), ink));
            }
            sec = sec.child(account_el::<S>(a, ink, actions));
        }
        list = list.child(sec);
    }
    root.child(list).child(hairline::hairline("hair-foot", ink)).child(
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
    use super::{Header, Input, as_stored, model};
    use headroom::limits::Level;
    use headroom_core::renewal::CivilDate;
    use headroom_core::{
        AccountId, AccountRecord, AccountSnapshot, AccountSource, AccountStatus, AlertThresholds, Percent, ProviderId,
        Snapshot, UnixTime, UsageReport, UsageWindow,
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
            broken_since: &|_| None,
            renewals: &[],
            today: CivilDate::new(2026, 12, 6).expect("valid"),
            h24: true,
            sign_in: &[],
            thresholds: AlertThresholds::DEFAULT,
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

    fn ok_account(i: usize, source: AccountSource, pcts: &[f64]) -> AccountSnapshot {
        AccountSnapshot {
            id: format!("claude:a{i}"),
            provider: ProviderId::Claude,
            source,
            label: format!("detected{i}"),
            status: AccountStatus::Ok(UsageReport {
                reset_credits: None,
                subscription: None,
                balances: Vec::new(),
                windows: pcts
                    .iter()
                    .enumerate()
                    .map(|(k, p)| UsageWindow {
                        id: format!("w{k}"),
                        label: format!("w{k}"),
                        percent_used: Percent::clamped(*p).expect("finite"),
                        resets_at: None,
                        duration_secs: None,
                    })
                    .collect(),
            }),
        }
    }

    // Requirement (review-ui P1; design "N limits over 80% (threshold follows the setting)"): the
    // header counts the current windows at or above the user's warn threshold, and every limit row
    // takes its level from the user's thresholds.
    #[hegel::test(test_cases = 300)]
    fn header_counts_windows_over_the_users_warn(tc: TestCase) {
        let warn = tc.draw(gs::integers::<i64>().min_value(1).max_value(99));
        let critical = tc.draw(gs::integers::<i64>().min_value(warn + 1).max_value(100));
        let t = AlertThresholds::new(warn, critical).expect("valid");
        let pcts: Vec<i64> = tc.draw(
            gs::vecs(gs::integers::<i64>().min_value(0).max_value(100))
                .min_size(1)
                .max_size(6),
        );
        let pcts: Vec<f64> = pcts.into_iter().map(|p: i64| p as f64).collect();
        let snapshot = Snapshot {
            taken_at: UnixTime(1_800_000_000),
            accounts: vec![ok_account(0, AccountSource::Detected, &pcts)],
        };
        let m = model(&Input {
            snapshot: Some(&snapshot),
            last_ok: &[],
            retry_at: &|_| None,
            reading: false,
            interval_secs: 300,
            order: &[ProviderId::Claude],
            now: UnixTime(1_800_000_000),
            broken_since: &|_| None,
            renewals: &[],
            today: CivilDate::new(2026, 12, 6).expect("valid"),
            h24: true,
            sign_in: &[],
            thresholds: t,
        });
        let want = pcts.iter().filter(|p| **p >= warn as f64).count();
        match m.header {
            Header::Limits { over, .. } => assert_eq!(over, want, "{pcts:?} at {warn}"),
            h => panic!("header {h:?}"),
        }
        for (p, l) in pcts.iter().zip(&m.sections[0].accounts[0].limits) {
            let lv = if *p >= critical as f64 {
                Level::Critical
            } else if *p >= warn as f64 {
                Level::Warn
            } else {
                Level::Normal
            };
            assert_eq!(l.level(), lv, "{p} at {warn}/{critical}");
        }
    }

    // Requirement (review-ui P1 Rename and Remove; spec stories 30, 32): what the popup, Dashboard,
    // tray and feed show carries each stored Account's label, and no signed-in Account that is
    // not stored; Accounts not stored (Detected, Proxy Hub, first seen) keep their read label.
    #[hegel::test(test_cases = 300)]
    fn as_stored_applies_labels_and_drops_removed_signed_in(tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(6));
        let mut accounts = Vec::new();
        let mut stored = Vec::new();
        for i in 0..n {
            let source = tc.draw(gs::sampled_from(vec![
                AccountSource::Detected,
                AccountSource::SignedIn,
                AccountSource::ProxyHub,
            ]));
            let a = ok_account(i, source, &[10.0]);
            if tc.draw(gs::booleans()) {
                stored.push(AccountRecord {
                    id: AccountId::new(a.id.clone()),
                    provider: a.provider,
                    source,
                    label: format!("renamed{i}"),
                    hidden: false,
                });
            }
            accounts.push(a);
        }
        let snapshot = Snapshot {
            taken_at: UnixTime(1_800_000_000),
            accounts: accounts.clone(),
        };
        let got = as_stored(snapshot, &stored);
        let find = |id: &str| stored.iter().find(|r| r.id.as_str() == id);
        let want: Vec<(String, String)> = accounts
            .iter()
            .filter(|a| a.source != AccountSource::SignedIn || find(&a.id).is_some())
            .map(|a| (a.id.clone(), find(&a.id).map_or(a.label.clone(), |r| r.label.clone())))
            .collect();
        let got: Vec<(String, String)> = got.accounts.into_iter().map(|a| (a.id, a.label)).collect();
        assert_eq!(got, want);
    }
}

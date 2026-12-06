//! The Dashboard window (#24, docs/design.md Dashboard window): every shown Account and its Usage
//! Windows in one table, drawn from the popup's model (same values), and a rail of system-wide
//! metrics: Accounts by status, tightest Usage Windows ranked, next Window Resets, next Renewal
//! Dates. It shares the app state with the popup, so it redraws after every read.
//!
//! Seams for the follow-ups: the refill lanes and history columns (#25: "Last 7 days" sparklines,
//! the burn chart drawer) go between the header and the body and into `limit_el`; the month
//! calendar (#26) goes at the top of `rail`, above Renewals.

use chrono::{Datelike, Local, NaiveDate, TimeZone};
use headroom::calendar::{self, Mark};
use headroom::hairline::{self, Ink, label, space, ty};
use headroom::history::{self, Projection, Range};
use headroom::limits::{self, Level};
use headroom::metrics::{self, StatusCounts};
use headroom_core::renewal::CivilDate;
use headroom_core::{AccountStatus, AlertThresholds, ProviderId, Snapshot, UnixTime, UsageWindow};
use rune::{Align, El, ScrollSpec, Tx, col, row};

use crate::view::{AccountView, Header, Model, Notice, SpendView};

/// Default and minimum size (docs/design.md).
pub const SIZE: (f32, f32) = (1180.0, 760.0);
pub const MIN_SIZE: (f32, f32) = (960.0, 600.0);
const RAIL_W: f32 = 320.0;
const SECTION: f32 = 24.0;
/// Table columns: Limit · Used (bar 120 + % 40) · Pace · Refills · Renews.
const COL_BAR: f32 = 120.0;
const COL_PCT: f32 = 40.0;
const COL_PACE: f32 = 110.0;
const COL_REFILL: f32 = 90.0;
const COL_RENEWS: f32 = 110.0;
/// "Last 7 days": 7 bars 5 wide, 2 apart.
const COL_HIST: f32 = 64.0;
const DRAWER_W: f32 = 460.0;
/// Range segment width and the Refresh slot (the e2e clicks segments from the right edge).
const SEG_W: f32 = 72.0;
const REFRESH_W: f32 = 90.0;
const CHART_W: f32 = DRAWER_W - 2.0 * SECTION;
const CHART_H: f32 = 140.0;
const LANE_NAME_W: f32 = 150.0;
/// Rows listed per rail metric.
const RAIL_ROWS: usize = 5;
/// Calendar day cell width: the rail's inner width over 7 columns.
const DAY_W: f32 = (RAIL_W - 2.0 * SECTION) / 7.0;
/// Today's day number (docs/design.md Calendar: `fill-t` 600).
const TODAY: rune::TextStyle = rune::TextStyle::new(13.0, 600.0).lh(18.0);

/// What the Dashboard shows beside the popup's model.
pub struct Input<'a> {
    pub model: &'a Model,
    /// The shown Snapshot (hidden Accounts left out), the one the model was built from.
    pub shown: Option<&'a Snapshot>,
    pub renewals: &'a [(String, CivilDate)],
    /// Each Account's Renewal Date schedule, for the calendar's monthly and yearly repeats.
    pub schedules: &'a [(String, headroom_core::RenewalSchedule)],
    pub now: UnixTime,
    pub today: CivilDate,
    pub h24: bool,
    /// Usage history samples (state store), for the sparklines and the burn chart.
    pub history: &'a history::Index,
    /// The limit row whose drawer is open: Account id and Usage Window index.
    pub selected: Option<(&'a str, usize)>,
    /// The sparklines' range.
    pub range: Range,
}

pub struct Actions {
    pub refresh: fn(),
    pub sign_in: fn(ProviderId),
    /// Opens the drawer for (Account id, Usage Window index), or closes it.
    pub select: fn(Option<(String, usize)>),
    pub set_range: fn(Range),
    /// Opens Settings with the Add account sheet (the no-accounts state).
    pub add_account: fn(),
    /// The drawer's Reset Credit panel (the popup's, view::credit_el).
    pub credit: crate::view::CreditActions,
    /// Escape: cancels an open Reset Credit panel among these Accounts; false when none is open.
    pub escape: fn(&[String]) -> bool,
}

/// The key of the limit row for (Account id, Usage Window index): the drawer hands focus back to
/// it when it closes.
fn row_key(account: &str, i: usize) -> String {
    format!("dash-acct-{account}-w{i}")
}

/// One line of a rail list: name left, figure right.
#[derive(Clone, Debug, PartialEq)]
pub struct RailRow {
    pub name: String,
    pub figure: String,
    pub level: Level,
}

/// The rail's metrics, as text.
#[derive(Clone, Debug, PartialEq)]
pub struct Rail {
    pub status: StatusCounts,
    pub tightest: Vec<RailRow>,
    pub refills: Vec<RailRow>,
    pub renewals: Vec<RailRow>,
}

fn window_name(s: &Snapshot, account: usize, window: usize) -> (String, String) {
    let a = &s.accounts[account];
    let w = match &a.status {
        AccountStatus::Ok(r) => r.windows[window].label.clone(),
        _ => String::new(),
    };
    (format!("{} {}", a.provider.name(), a.label), w)
}

fn date_label(d: CivilDate, today: CivilDate) -> String {
    let n = NaiveDate::from_ymd_opt(d.year(), u32::from(d.month()), u32::from(d.day()));
    let t = NaiveDate::from_ymd_opt(today.year(), u32::from(today.month()), u32::from(today.day()));
    match (n, t) {
        (Some(n), Some(t)) => {
            let days = (n - t).num_days();
            let when = if days == 0 {
                "today".to_owned()
            } else {
                format!("{days}d")
            };
            format!("{} · {when}", n.format("%b %-d"))
        }
        _ => format!("{d:?}"),
    }
}

/// The rail's metrics for the shown Snapshot.
pub fn rail_model(input: &Input) -> Option<Rail> {
    // First fetch: skeleton blocks, not zero counts.
    let s = input.shown.filter(|_| input.model.header != Header::FirstFetch)?;
    let now = input.now;
    Some(Rail {
        status: metrics::by_status(s),
        tightest: metrics::ranked(s, now)
            .into_iter()
            .take(RAIL_ROWS)
            .map(|r| {
                let (acct, w) = window_name(s, r.account, r.window);
                RailRow {
                    name: format!("{acct} · {w}"),
                    figure: format!("{}%", r.percent.round()),
                    level: Level::of(r.percent, input.model.thresholds),
                }
            })
            .collect(),
        refills: metrics::next_resets(s, now)
            .into_iter()
            .take(RAIL_ROWS)
            .map(|r| {
                let (acct, w) = window_name(s, r.account, r.window);
                RailRow {
                    name: format!("{acct} · {w}"),
                    figure: limits::reset_label(r.at, now, &Local, input.h24).unwrap_or_default(),
                    level: Level::Normal,
                }
            })
            .collect(),
        renewals: metrics::next_renewals(s, input.renewals)
            .into_iter()
            .map(|(i, d)| {
                let a = &s.accounts[i];
                RailRow {
                    name: format!("{} {}", a.provider.name(), a.label),
                    figure: date_label(d, input.today),
                    level: Level::Normal,
                }
            })
            .collect(),
    })
}

/// "Accounts: 3 · 2 OK · 1 login expired".
pub fn status_line(c: &StatusCounts) -> String {
    let mut parts = vec![format!("{} OK", c.ok)];
    if c.login_expired > 0 {
        parts.push(format!("{} login expired", c.login_expired));
    }
    if c.failing > 0 {
        parts.push(format!("{} not read", c.failing));
    }
    if c.disabled > 0 {
        parts.push(format!("{} disabled", c.disabled));
    }
    format!(
        "{} · {}",
        if c.total() == 1 {
            "1 account".to_owned()
        } else {
            format!("{} accounts", c.total())
        },
        parts.join(" · ")
    )
}

/// Header summary and context line.
pub fn summary(input: &Input, rail: Option<&Rail>) -> (String, String) {
    let m = input.model;
    match &m.header {
        Header::FirstFetch => (
            "Checking accounts…".into(),
            "This takes a few seconds the first time.".into(),
        ),
        Header::NoAccounts => (crate::view::NO_ACCOUNTS.into(), String::new()),
        Header::Offline { since } => (
            "Offline".into(),
            match since {
                Some(t) => format!("Offline · values from {t}"),
                None => "Offline · no saved values yet".into(),
            },
        ),
        Header::Limits { over, .. } => {
            let total: usize = m
                .sections
                .iter()
                .flat_map(|s| &s.accounts)
                .filter(|a| a.notice.is_none())
                .map(|a| a.limits.iter().filter(|l| l.percent.is_some()).count())
                .sum();
            let title = if *over == 0 {
                format!("All limits under {}%", m.thresholds.warn())
            } else {
                format!("{over} of {total} limits over {}%", m.thresholds.warn())
            };
            let mut ctx = Vec::new();
            if let (Some(s), Some(top)) = (
                input.shown,
                input.shown.and_then(|s| metrics::ranked(s, input.now).first().copied()),
            ) {
                let (acct, w) = window_name(s, top.account, top.window);
                let mut t = format!("Tightest: {acct} {} at {}%", w.to_lowercase(), top.percent.round());
                let reset = match &s.accounts[top.account].status {
                    AccountStatus::Ok(r) => r.windows[top.window].resets_at,
                    _ => None,
                };
                if let Some(at) = reset.filter(|t| t.0 > input.now.0) {
                    t.push_str(&format!(", refills in {}", limits::countdown(at.0 - input.now.0)));
                }
                ctx.push(t);
            }
            for a in m
                .sections
                .iter()
                .flat_map(|s| s.accounts.iter().map(move |a| (s.provider, a)))
            {
                if matches!(a.1.notice, Some(Notice::LoginExpired { .. })) {
                    ctx.push(format!("{} {} needs a new login", a.0.name(), a.1.label));
                }
            }
            let _ = rail;
            (title, ctx.join(" · "))
        }
    }
}

fn press<S: 'static>(el: El, f: fn()) -> El {
    el.on_press_tx(move |_: &mut S, _: &mut Tx| f())
}

fn header_el<S: 'static>(input: &Input, rail: Option<&Rail>, ink: &Ink, actions: &Actions) -> El {
    let (title, sub) = summary(input, rail);
    let mut text_col = col()
        .key("dash-summary")
        .grow(1.0)
        .shrink()
        .gap(2.0)
        .child(label(title, ty::WINDOW_SUMMARY, ink.ink).key("dash-summary-title"));
    if !sub.is_empty() {
        text_col = text_col.child(
            label(sub, ty::BODY, ink.muted)
                .key("dash-summary-sub")
                .single_line()
                .truncate(),
        );
    }
    let refresh = if input.model.footer == "Updating…" {
        "Updating…"
    } else {
        "↻ Refresh"
    };
    let mut seg = row()
        .key("dash-range")
        .h(28.0)
        .px(2.0)
        .py(2.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.btn);
    for r in Range::ALL {
        let on = r == input.range;
        let set = actions.set_range;
        let mut s = row()
            .key(format!("dash-range-{}", r.name()))
            .w(SEG_W)
            .h(24.0)
            .radius(5.0)
            .center()
            .role("button")
            .label(r.name())
            .child(label(r.name(), ty::SMALL, if on { ink.ink } else { ink.muted }).single_line())
            .on_press_tx(move |_: &mut S, _: &mut Tx| set(r));
        if on {
            s = s.fill(ink.raised);
        }
        seg = seg.child(s);
    }
    row()
        .key("dash-header")
        .w_full()
        .px(SECTION)
        .py(space::INSET)
        .gap(space::INSET)
        .items_center()
        .child(text_col)
        .child(seg)
        .child(row().w(REFRESH_W).justify_end().child(press::<S>(
            hairline::button_sm("dash-refresh", refresh, ink),
            actions.refresh,
        )))
}

fn pace_color(pace: &str, ink: &Ink) -> rune::Color {
    if pace.ends_with("ahead") { ink.warn_t } else { ink.muted }
}

/// The shown Usage Window behind a table row, if its Account read.
fn window_of<'a>(input: &'a Input, account: &str, i: usize) -> Option<&'a UsageWindow> {
    let a = input.shown?.accounts.iter().find(|a| a.id == account)?;
    match &a.status {
        AccountStatus::Ok(r) => r.windows.get(i),
        _ => None,
    }
}

/// The 8 local midnights from 6 days ago to tomorrow.
fn day_starts(today: CivilDate) -> Option<[i64; 8]> {
    let d0 = NaiveDate::from_ymd_opt(today.year(), u32::from(today.month()), u32::from(today.day()))?;
    let mut out = [0i64; 8];
    for (k, slot) in out.iter_mut().enumerate() {
        let d = d0 + chrono::Duration::days(k as i64 - 6);
        *slot = Local
            .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
            .earliest()?
            .timestamp();
    }
    Some(out)
}

/// Midnight of `today` and 7 days later (the refill lanes' range).
fn lane_range(today: CivilDate) -> Option<(i64, i64)> {
    let d0 = NaiveDate::from_ymd_opt(today.year(), u32::from(today.month()), u32::from(today.day()))?;
    let at = |d: NaiveDate| {
        Some(
            Local
                .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
                .earliest()?
                .timestamp(),
        )
    };
    Some((at(d0)?, at(d0 + chrono::Duration::days(7))?))
}

fn samples<'a>(input: &'a Input, account: &str, window: &str) -> &'a [history::Sample] {
    input
        .history
        .get(&(account.to_owned(), window.to_owned()))
        .map_or(&[], Vec::as_slice)
}

fn sparkline(key: &str, peaks: &[Option<f64>], resets: &[usize], t: AlertThresholds, ink: &Ink) -> El {
    let mut r = row().key(key.to_owned()).w(COL_HIST).h(16.0).gap(2.0).items_end();
    for (i, p) in peaks.iter().enumerate() {
        let (h, color) = match p {
            Some(p) => (
                ((p / 100.0) * 16.0).clamp(1.0, 16.0) as f32,
                match Level::of(*p, t) {
                    Level::Normal => ink.muted,
                    l => ink.bar(l),
                },
            ),
            None => (1.0, ink.track),
        };
        if resets.contains(&i) {
            // A Window Reset in this span: a hairline before the bar.
            r = r.child(
                row()
                    .key(format!("{key}-r{i}"))
                    .w(1.0)
                    .h(16.0)
                    .ml(-1.5)
                    .mr(-0.5)
                    .fill(ink.ink.alpha(0.3)),
            );
        }
        r = r.child(row().key(format!("{key}-{i}")).w(5.0).h(h).radius(1.0).fill(color));
    }
    r
}

fn limit_el<S: 'static>(
    input: &Input,
    account: &str,
    i: usize,
    l: &hairline::Limit,
    ink: &Ink,
    actions: &Actions,
) -> El {
    let key = &row_key(account, i);
    let series = window_of(input, account, i).map(|w| {
        let s = samples(input, account, &w.id);
        let now = input.now.0;
        match (input.range, day_starts(input.today)) {
            // 7 days: one bar per local day (docs/design.md, daily peaks), reset hairlines on the
            // same days.
            (Range::Week, Some(starts)) => history::downsample_at(s, &starts[..]),
            _ => history::downsample(s, now - input.range.secs(), now + 1, 7),
        }
    });
    let hist = match series {
        Some((p, r)) if p.iter().any(Option::is_some) => {
            sparkline(&format!("{key}-hist"), &p, &r, input.model.thresholds, ink)
        }
        _ => row().w(COL_HIST),
    };
    let selected = input.selected == Some((account, i));
    let level = l.level();
    let pct = match l.percent {
        Some(p) => format!("{}%", p.round()),
        None => "–".into(),
    };
    let r = row()
        .key(key.to_owned())
        .w_full()
        .h(30.0)
        .items_center()
        .gap(space::ROW_GAP)
        .child(
            label(l.label.clone(), ty::BODY, ink.ink)
                .key(format!("{key}-label"))
                .grow(1.0)
                .shrink()
                .pl(22.0)
                .single_line()
                .truncate(),
        )
        .child(row().w(COL_BAR).child(hairline::usage_bar(key, l, ink)))
        .child(
            label(
                pct,
                if level == Level::Critical {
                    ty::FIGURE_CRIT
                } else {
                    ty::FIGURE
                },
                ink.figure(level),
            )
            .key(format!("{key}-pct"))
            .w(COL_PCT)
            .align(Align::End)
            .single_line(),
        )
        .child(
            label(
                l.pace.clone().unwrap_or_default(),
                ty::BODY,
                pace_color(l.pace.as_deref().unwrap_or(""), ink),
            )
            .key(format!("{key}-pace"))
            .w(COL_PACE)
            .pl(space::ROW_GAP)
            .single_line(),
        )
        .child(hist)
        .child(
            label(l.reset.clone().unwrap_or_default(), ty::FIGURE, ink.muted)
                .key(format!("{key}-reset"))
                .w(COL_REFILL)
                .align(Align::End)
                .single_line(),
        )
        .child(row().w(COL_RENEWS));
    let r = if l.stale { r.opacity(hairline::STALE) } else { r };
    let r = if selected { r.fill(ink.sel) } else { r };
    let (f, id) = (actions.select, account.to_owned());
    // Focusable: Tab and Enter reach it, and the drawer hands focus back to it on close.
    r.role("button")
        .focusable(true)
        .label(l.a11y_label())
        .on_press_tx(move |_: &mut S, _: &mut Tx| f(if selected { None } else { Some((id.clone(), i)) }))
}

fn account_el<S: 'static>(input: &Input, provider: ProviderId, a: &AccountView, ink: &Ink, actions: &Actions) -> El {
    let k = &a.id;
    let mut head = row()
        .key(format!("dash-acct-{k}"))
        .w_full()
        .h(34.0)
        .items_center()
        .gap(space::ITEM)
        .child(hairline::monogram(provider.name(), ink))
        .child(label(provider.name(), ty::PROVIDER, ink.ink).single_line())
        .child(
            label(a.label.clone(), ty::NAME, ink.ink)
                .single_line()
                .shrink()
                .truncate(),
        );
    if let Some(plan) = &a.plan {
        head = head.child(label(plan.clone(), ty::BODY, ink.muted).single_line());
    }
    if let Some(n) = a.reset_credits {
        let s = if n == 1 {
            "1 reset credit".to_owned()
        } else {
            format!("{n} reset credits")
        };
        head = head.child(
            label(s, ty::BODY, ink.muted)
                .key(format!("dash-acct-{k}-credits"))
                .pl(space::ITEM)
                .single_line(),
        );
    }
    match &a.notice {
        Some(Notice::LoginExpired { ago, sign_in, .. }) => {
            let line = match ago {
                Some(ago) => format!("⚠ Login expired {ago}"),
                None => "⚠ Login expired".to_owned(),
            };
            head = head.child(
                label(line, ty::BODY, ink.crit_t)
                    .key(format!("dash-acct-{k}-login"))
                    .pl(space::ITEM)
                    .single_line(),
            );
            if let Some(p) = *sign_in {
                let f = actions.sign_in;
                head = head.child(
                    hairline::button_sm(&format!("dash-acct-{k}-sign-in"), "Sign in", ink)
                        .on_press_tx(move |_: &mut S, _: &mut Tx| f(p)),
                );
            }
        }
        Some(Notice::Error { text, .. }) => {
            head = head.child(
                label(text.clone(), ty::SMALL, ink.crit_t)
                    .key(format!("dash-acct-{k}-error"))
                    .pl(space::ITEM)
                    .shrink()
                    .single_line()
                    .truncate(),
            );
        }
        None => {}
    }
    head = head.child(row().grow(1.0)).child(
        label(
            a.renews
                .as_deref()
                .map(|r| r.trim_start_matches("Renews ").to_owned())
                .unwrap_or_default(),
            ty::FIGURE,
            ink.muted,
        )
        .key(format!("dash-acct-{k}-renews"))
        .w(COL_RENEWS)
        .align(Align::End)
        .single_line(),
    );
    let mut c = col().key(format!("dash-acct-{k}-block")).w_full().child(head);
    for (i, l) in a.limits.iter().enumerate() {
        c = c
            .child(hairline::hairline(&format!("dash-acct-{k}-h{i}"), ink))
            .child(limit_el::<S>(input, k, i, l, ink, actions));
    }
    for (i, b) in a.balances.iter().enumerate() {
        c = c.child(hairline::hairline(&format!("dash-acct-{k}-hb{i}"), ink)).child(
            label(b.clone(), ty::BODY, ink.muted)
                .key(format!("dash-acct-{k}-b{i}"))
                .pl(22.0)
                .h(30.0),
        );
    }
    if a.notice.is_none() && a.limits.is_empty() && a.balances.is_empty() {
        c = c.child(
            label("No Usage Windows reported", ty::BODY, ink.muted)
                .key(format!("dash-acct-{k}-none"))
                .pl(22.0)
                .h(30.0),
        );
    }
    c
}

fn column_head(range: Range, ink: &Ink) -> El {
    let h = |s: &str| label(s.to_owned(), ty::SMALL, ink.muted).single_line();
    row()
        .key("dash-cols")
        .w_full()
        .h(28.0)
        .items_center()
        .gap(space::ROW_GAP)
        .child(h("Limit").grow(1.0))
        .child(h("Used").w(COL_BAR + COL_PCT + space::ROW_GAP))
        .child(h("Pace").w(COL_PACE).pl(space::ROW_GAP))
        .child(h(&format!("Last {}", range.name())).w(COL_HIST + 20.0).mr(-20.0))
        .child(h("Refills").w(COL_REFILL).align(Align::End))
        .child(h("Renews").w(COL_RENEWS).align(Align::End))
}

fn skeleton_rows(ink: &Ink) -> El {
    let mut c = col().key("dash-skeleton").w_full().gap(0.0);
    for i in 0..6 {
        c = c.child(
            row()
                .key(format!("dash-skel-{i}"))
                .w_full()
                .h(30.0)
                .items_center()
                .gap(space::ROW_GAP)
                .child(
                    row()
                        .grow(1.0)
                        .pl(22.0)
                        .child(hairline::skeleton(&format!("dash-skel-{i}-l"), 90.0, 10.0, ink)),
                )
                .child(row().w(COL_BAR).h(4.0).radius(2.0).fill(ink.track))
                .child(hairline::skeleton(
                    &format!("dash-skel-{i}-p"),
                    COL_PCT - 8.0,
                    10.0,
                    ink,
                ))
                .child(row().w(COL_PACE).pl(space::ROW_GAP).child(hairline::skeleton(
                    &format!("dash-skel-{i}-pace"),
                    60.0,
                    10.0,
                    ink,
                )))
                .child(row().w(COL_REFILL).justify_end().child(hairline::skeleton(
                    &format!("dash-skel-{i}-r"),
                    52.0,
                    10.0,
                    ink,
                )))
                .child(row().w(COL_RENEWS)),
        );
    }
    c
}

fn table<S: 'static>(input: &Input, ink: &Ink, actions: &Actions) -> El {
    let m = input.model;
    let mut c = col()
        .key("dash-table")
        .grow(1.0)
        .shrink()
        .h_full()
        .px(SECTION)
        .pt(SECTION)
        .pb(SECTION)
        .scroll(ScrollSpec::default())
        .child(
            label("All limits", ty::PROVIDER, ink.ink)
                .key("dash-all-limits")
                .pb(6.0),
        )
        .child(column_head(input.range, ink))
        .child(hairline::hairline("dash-cols-hair", ink));
    match m.header {
        Header::FirstFetch => c = c.child(skeleton_rows(ink)),
        Header::NoAccounts => {
            c = c.child(
                col()
                    .key("dash-empty")
                    .w_full()
                    .py(48.0)
                    .gap(4.0)
                    .items_center()
                    .child(label(crate::view::NO_ACCOUNTS, ty::SUMMARY, ink.ink))
                    .child(label(crate::view::NO_ACCOUNTS_SUB, ty::BODY, ink.muted))
                    .child(row().pt(8.0).child(press::<S>(
                        crate::view::add_account_button("dash-add-account", ink),
                        actions.add_account,
                    ))),
            )
        }
        _ => {}
    }
    for s in &m.sections {
        for a in &s.accounts {
            c = c
                .child(account_el::<S>(input, s.provider, a, ink, actions))
                .child(hairline::hairline(&format!("dash-sep-{}", a.id), ink));
        }
    }
    c
}

fn rail_list(key: &str, title: &str, rows: &[RailRow], empty: &str, ink: &Ink) -> El {
    let mut c = col()
        .key(key.to_owned())
        .w_full()
        .gap(0.0)
        .child(
            label(title.to_owned(), ty::PROVIDER, ink.ink)
                .key(format!("{key}-title"))
                .pb(6.0),
        )
        .child(hairline::hairline(&format!("{key}-hair"), ink));
    if rows.is_empty() {
        c = c.child(
            label(empty.to_owned(), ty::BODY, ink.muted)
                .key(format!("{key}-empty"))
                .h(32.0)
                .items_center(),
        );
    }
    for (i, r) in rows.iter().enumerate() {
        c = c.child(
            row()
                .key(format!("{key}-{i}"))
                .w_full()
                .h(32.0)
                .items_center()
                .gap(space::ITEM)
                .child(
                    label(r.name.clone(), ty::BODY, ink.ink)
                        .key(format!("{key}-{i}-name"))
                        .grow(1.0)
                        .shrink()
                        .single_line()
                        .truncate(),
                )
                .child(
                    label(
                        r.figure.clone(),
                        if r.level == Level::Critical {
                            ty::FIGURE_CRIT
                        } else {
                            ty::FIGURE
                        },
                        ink.figure(r.level),
                    )
                    .key(format!("{key}-{i}-fig"))
                    .single_line(),
                ),
        );
    }
    c
}

/// The local calendar day of a unix time.
fn local_day(t: UnixTime) -> Option<CivilDate> {
    let d = Local.timestamp_opt(t.0, 0).single()?.date_naive();
    CivilDate::new(d.year(), d.month() as u8, d.day() as u8).ok()
}

/// Refill and renewal marks of the shown Accounts between `from` and `to`: each current Window
/// Reset in its window's state (local day), and every occurrence of each Renewal Date schedule.
pub fn calendar_marks(input: &Input, from: CivilDate, to: CivilDate) -> Vec<(CivilDate, Mark)> {
    let Some(s) = input.shown else { return Vec::new() };
    let mut out = Vec::new();
    for a in &s.accounts {
        if let AccountStatus::Ok(r) = &a.status {
            for w in r.current_windows(input.now) {
                if let Some(d) = w.resets_at.and_then(local_day) {
                    out.push((
                        d,
                        Mark::Refill(Level::of(w.percent_used.value(), input.model.thresholds)),
                    ));
                }
            }
        }
    }
    for (id, sched) in input.schedules {
        if s.accounts.iter().any(|a| a.id == *id) {
            out.extend(
                calendar::occurrences(*sched, from, to)
                    .into_iter()
                    .map(|d| (d, Mark::Renewal)),
            );
        }
    }
    out
}

fn mark_el(m: Mark, ink: &Ink) -> El {
    match m {
        Mark::Refill(level) => row().size(5.0, 5.0).radius(2.5).fill(ink.bar(level)),
        // The renewal diamond: an outlined square turned 45°.
        Mark::Renewal => row()
            .size(5.0, 5.0)
            .border(1.2, ink.ink)
            .rotate(std::f32::consts::FRAC_PI_4),
    }
}

/// The month calendar (#26): today's month, Monday first, up to 3 marks a day, today in `sel`.
fn calendar_el(input: &Input, ink: &Ink) -> El {
    let (y, m) = calendar::month_of(input.today);
    let grid = calendar::month_grid(y, m);
    let marks = match (grid.first(), grid.last()) {
        (Some(f), Some(l)) => calendar_marks(input, f.date, l.date),
        _ => Vec::new(),
    };
    let placed = calendar::place(&grid, &marks);
    let title = NaiveDate::from_ymd_opt(y, u32::from(m), 1).map_or_else(String::new, |d| d.format("%B %Y").to_string());
    let mut c = col()
        .key("dash-calendar")
        .w_full()
        .child(label(title, ty::PROVIDER, ink.ink).key("dash-cal-title").pb(8.0));
    let mut head = row().w_full();
    for d in ["M", "T", "W", "T", "F", "S", "S"] {
        head = head.child(label(d, ty::MICRO, ink.muted).w(DAY_W).align(Align::Center));
    }
    c = c.child(head.pb(4.0));
    for (wk, week) in grid.chunks(7).enumerate() {
        let mut r = row().key(format!("dash-cal-w{wk}")).w_full();
        for (i, cell) in week.iter().enumerate() {
            let idx = wk * 7 + i;
            let today = cell.date == input.today;
            let color = if today {
                ink.fill_t
            } else if cell.in_month {
                ink.ink
            } else {
                ink.faint
            };
            let style = if today { TODAY } else { ty::BODY };
            let mut dots = row().h(5.0).gap(2.0).justify_center();
            for mk in &placed[idx] {
                dots = dots.child(mark_el(*mk, ink));
            }
            let mut day = col()
                .key(format!("dash-cal-d{idx}"))
                .w(DAY_W)
                .h(34.0)
                .radius(6.0)
                .items_center()
                .justify_center()
                .gap(3.0)
                .child(label(cell.date.day().to_string(), style, color))
                .child(dots);
            if today {
                day = day.fill(ink.sel);
            }
            r = r.child(day);
        }
        c = c.child(r);
    }
    c
}

fn rail_el(input: &Input, rail: Option<&Rail>, ink: &Ink) -> El {
    let mut c = col()
        .key("dash-rail")
        .w(RAIL_W)
        .h_full()
        .px(SECTION)
        .pt(SECTION)
        .pb(SECTION)
        .gap(SECTION)
        .scroll(ScrollSpec::default());
    match rail {
        None => {
            for i in 0..3 {
                c = c.child(hairline::skeleton(
                    &format!("dash-rail-skel-{i}"),
                    RAIL_W - 2.0 * SECTION,
                    80.0,
                    ink,
                ));
            }
        }
        Some(r) => {
            c = c
                .child(calendar_el(input, ink))
                .child(
                    col()
                        .key("dash-status")
                        .w_full()
                        .child(label("Accounts", ty::PROVIDER, ink.ink).pb(6.0))
                        .child(hairline::hairline("dash-status-hair", ink))
                        .child(
                            label(status_line(&r.status), ty::BODY, ink.muted)
                                .key("dash-status-line")
                                .pt(8.0)
                                .wrap(),
                        ),
                )
                .child(rail_list(
                    "dash-tightest",
                    "Tightest limits",
                    &r.tightest,
                    "No current limits",
                    ink,
                ))
                .child(rail_list(
                    "dash-refills",
                    "Next refills",
                    &r.refills,
                    "No refill times reported",
                    ink,
                ))
                .child(rail_list(
                    "dash-renewals",
                    "Renewals",
                    &r.renewals,
                    "No Renewal Dates set",
                    ink,
                ));
        }
    }
    c
}

/// Absolutely placed block at (x, y) inside a fixed-size container.
fn at(el: El, x: f32, y: f32) -> El {
    el.absolute(x, y)
}

/// "Refills and renewals, next 7 days" (#25): one lane per shown Account, Today plus 6 days.
fn lanes_el(input: &Input, ink: &Ink) -> Option<El> {
    let s = input.shown.filter(|_| input.model.header != Header::FirstFetch)?;
    let (from, to) = lane_range(input.today)?;
    let span = (to - from) as f32;
    let mut c = col()
        .key("dash-lanes")
        .w_full()
        .px(SECTION)
        .pt(space::INSET)
        .pb(space::INSET)
        .child(
            row()
                .w_full()
                .items_center()
                .pb(8.0)
                .child(label("Refills and renewals, next 7 days", ty::PROVIDER, ink.ink).grow(1.0))
                .child(row().size(8.0, 8.0).radius(4.0).fill(ink.fill))
                .child(label("Limit refills", ty::SMALL, ink.muted).pl(4.0).pr(space::INSET))
                .child(mark_el(Mark::Renewal, ink))
                .child(label("Renewal", ty::SMALL, ink.muted).pl(4.0)),
        );
    let mut axis = row().grow(1.0).h(18.0);
    let d0 = NaiveDate::from_ymd_opt(
        input.today.year(),
        u32::from(input.today.month()),
        u32::from(input.today.day()),
    )?;
    for k in 0..7 {
        let name = if k == 0 {
            "Today".to_owned()
        } else {
            (d0 + chrono::Duration::days(k)).format("%a %-d").to_string()
        };
        axis = axis.child(
            label(name, ty::MICRO, ink.muted)
                .w_frac(1.0 / 7.0)
                .pl(4.0)
                .single_line(),
        );
    }
    c = c.child(row().w_full().child(row().w(LANE_NAME_W)).child(axis));
    let now_x = ((input.now.0 - from) as f32 / span).clamp(0.0, 1.0);
    for a in &s.accounts {
        let refills: Vec<(String, i64, Level)> = match &a.status {
            AccountStatus::Ok(r) => r
                .current_windows(input.now)
                .filter_map(|w| {
                    w.resets_at.map(|t| {
                        (
                            w.label.clone(),
                            t.0,
                            Level::of(w.percent_used.value(), input.model.thresholds),
                        )
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        let renewal = input
            .renewals
            .iter()
            .find(|(id, _)| *id == a.id)
            .and_then(|(_, d)| NaiveDate::from_ymd_opt(d.year(), u32::from(d.month()), u32::from(d.day())))
            .and_then(|d| Local.from_local_datetime(&d.and_hms_opt(12, 0, 0)?).earliest())
            .map(|t| t.timestamp());
        let events = history::lane(&refills, renewal, from, to);
        let stale = !matches!(a.status, AccountStatus::Ok(_));
        let mut days = row().w_full().h(24.0);
        for _ in 0..7 {
            days = days.child(
                col()
                    .w_frac(1.0 / 7.0)
                    .h(24.0)
                    .child(row().w(1.0).h(24.0).fill(ink.hair)),
            );
        }
        let mut track = col().key(format!("dash-lane-{}", a.id)).grow(1.0).h(24.0).child(days);
        track = track.child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h(24.0)
                .child(row().w_frac(now_x).h(24.0))
                .child(row().w(2.0).h(24.0).ml(-1.0).fill(ink.ink)),
        );
        for (j, e) in events.iter().enumerate() {
            let x = ((e.at - from) as f32 / span).clamp(0.0, 1.0);
            let marker = match e.mark {
                Mark::Refill(l) => row().size(10.0, 10.0).radius(5.0).border(2.0, ink.bg).fill(ink.bar(l)),
                Mark::Renewal => row()
                    .size(9.0, 9.0)
                    .border(1.5, ink.ink)
                    .fill(ink.bg)
                    .rotate(std::f32::consts::FRAC_PI_4),
            };
            let text = e.labels.join(" · ");
            track = track.child(
                row()
                    .key(format!("dash-lane-{}-e{j}", a.id))
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h(24.0)
                    .items_center()
                    .child(row().w_frac(x).h(24.0))
                    .child(marker.ml(-5.0))
                    .child(label(text, ty::MICRO, ink.ink).pl(4.0).single_line()),
            );
        }
        let lane = row()
            .w_full()
            .h(24.0)
            .items_center()
            .child(
                row()
                    .w(LANE_NAME_W)
                    .gap(6.0)
                    .items_center()
                    .child(hairline::monogram(a.provider.name(), ink))
                    .child(label(a.provider.name(), ty::BUTTON, ink.ink).single_line())
                    .child(
                        label(a.label.clone(), ty::SMALL, ink.muted)
                            .shrink()
                            .single_line()
                            .truncate(),
                    ),
            )
            .child(track);
        c = c.child(if stale { lane.opacity(0.4) } else { lane });
    }
    Some(c)
}

fn window_length(secs: u64) -> String {
    match secs {
        s if s % 86_400 == 0 => format!("{} days", s / 86_400),
        s if s % 3_600 == 0 => format!("{} hours", s / 3_600),
        s => limits::countdown(s as i64),
    }
}

fn clock_at(t: i64, h24: bool) -> String {
    Local.timestamp_opt(t, 0).single().map_or_else(String::new, |d| {
        d.format(if h24 { "%a %H:%M" } else { "%a %-I:%M%P" }).to_string()
    })
}

/// "Thu Dec 3" for the chart's x axis.
fn day_at(t: i64) -> String {
    Local
        .timestamp_opt(t, 0)
        .single()
        .map_or_else(String::new, |d| d.format("%a %b %-d").to_string())
}

/// "At this pace it runs out Sun 22:12, 2d 20h before it refills." / "… lasts until it refills."
pub fn projection_sentence(p: Projection, resets_at: i64, h24: bool) -> String {
    match p {
        Projection::RunsOut { at } => format!(
            "At this pace it runs out {}, {} before it refills.",
            clock_at(at, h24),
            limits::countdown(resets_at - at)
        ),
        Projection::Lasts => "At this pace it lasts until it refills.".into(),
    }
}

fn dots(key: &str, from: (f32, f32), to: (f32, f32), step: f32, size: f32, color: rune::Color) -> Vec<El> {
    let len = ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt();
    let n = (len / step).floor() as usize;
    (0..=n)
        .map(|k| {
            let f = if n == 0 { 0.0 } else { k as f32 / n as f32 };
            at(
                row()
                    .key(format!("{key}-{k}"))
                    .size(size, size)
                    .radius(size / 2.0)
                    .fill(color),
                from.0 + (to.0 - from.0) * f - size / 2.0,
                from.1 + (to.1 - from.1) * f - size / 2.0,
            )
        })
        .collect()
}

/// The burn chart: the current window from start to refill, 0–100%, threshold lines at warn and
/// critical, the even-pace diagonal, the used line from history to now and the projection.
fn burn_chart(input: &Input, account: &str, w: &UsageWindow, ink: &Ink) -> El {
    let (Some(reset), Some(dur)) = (w.resets_at, w.duration_secs) else {
        return label(
            "This window reports no length, so it has no chart.",
            ty::SMALL,
            ink.muted,
        );
    };
    let start = reset.0 - dur as i64;
    let x = |t: i64| ((t - start) as f32 / dur as f32).clamp(0.0, 1.0) * CHART_W;
    let y = |p: f64| CHART_H - (p.clamp(0.0, 100.0) as f32 / 100.0) * CHART_H;
    let t = input.model.thresholds;
    let level = Level::of(w.percent_used.value(), t);
    let color = ink.bar(level);
    let mut c = row().key("dash-burn").w(CHART_W).h(CHART_H);
    for p in [0.0, 50.0, 100.0] {
        c = c.child(at(row().w(CHART_W).h(1.0).fill(ink.hair), 0.0, y(p)));
    }
    for (k, p) in [f64::from(t.warn()), f64::from(t.critical())].into_iter().enumerate() {
        let mut xs = 0.0;
        while xs < CHART_W {
            c = c.child(at(
                row()
                    .key(format!("dash-burn-th{k}-{xs}"))
                    .w(4.0)
                    .h(1.0)
                    .fill(ink.bar(Level::of(p, t))),
                xs,
                y(p),
            ));
            xs += 8.0;
        }
    }
    c = c.children(dots(
        "dash-burn-even",
        (0.0, CHART_H),
        (CHART_W, 0.0),
        6.0,
        1.5,
        ink.muted,
    ));
    let mut pts: Vec<(f32, f32)> = samples(input, account, &w.id)
        .iter()
        .filter(|s| s.0 >= start && s.0 <= input.now.0)
        .map(|s| (x(s.0), y(s.1)))
        .collect();
    let now = (x(input.now.0), y(w.percent_used.value()));
    pts.push(now);
    if pts.len() == 1 {
        c = c.child(at(
            label(
                "History starts now. Charts fill as Headroom records usage.",
                ty::SMALL,
                ink.muted,
            ),
            8.0,
            8.0,
        ));
    }
    for (k, pair) in pts.windows(2).enumerate() {
        c = c.children(dots(&format!("dash-burn-used{k}"), pair[0], pair[1], 1.5, 2.0, color));
    }
    if let Some(p) = history::project(w.percent_used.value(), input.now.0, reset.0, dur) {
        let end = match p {
            Projection::RunsOut { at } => (x(at), y(100.0)),
            Projection::Lasts => {
                let elapsed = (input.now.0 - start).max(1) as f64;
                (CHART_W, y(w.percent_used.value() * dur as f64 / elapsed))
            }
        };
        c = c.children(dots("dash-burn-proj", now, end, 5.0, 2.0, color));
    }
    c = c.child(at(row().w(1.0).h(CHART_H).fill(ink.ink), now.0, 0.0)).child(at(
        label("Now", ty::MICRO, ink.ink),
        (now.0 + 4.0).min(CHART_W - 24.0),
        0.0,
    ));
    col().w(CHART_W).gap(4.0).child(c).child(
        row()
            .w(CHART_W)
            .child(label(day_at(start), ty::MICRO, ink.muted).grow(1.0))
            .child(label(format!("Refills {}", day_at(reset.0)), ty::MICRO, ink.muted)),
    )
}

/// The row detail drawer (#25) for the selected limit row, over the rail.
fn drawer<S: 'static>(input: &Input, account: &str, i: usize, ink: &Ink, actions: &Actions) -> Option<El> {
    let (provider, a) = input
        .model
        .sections
        .iter()
        .flat_map(|s| s.accounts.iter().map(move |a| (s.provider, a)))
        .find(|(_, a)| a.id == account)?;
    let l = a.limits.get(i)?;
    let level = l.level();
    let mut head = format!("{} · {}", provider.name(), a.label);
    if let Some(plan) = &a.plan {
        head.push_str(&format!(" · {plan}"));
    }
    let f = actions.select;
    let back = row_key(account, i);
    let mut c = col()
        .key("dash-drawer")
        .w(DRAWER_W)
        .h_full()
        .fill(ink.raised)
        .px(SECTION)
        .pt(SECTION)
        .gap(space::INSET)
        .scroll(ScrollSpec::default())
        .child(
            row()
                .w_full()
                .items_center()
                .child(
                    label(head, ty::SMALL, ink.muted)
                        .grow(1.0)
                        .shrink()
                        .single_line()
                        .truncate(),
                )
                .child(
                    hairline::icon_button("dash-drawer-close", "✕", "Close", ink).on_press_tx(
                        move |_: &mut S, tx: &mut Tx| {
                            f(None);
                            tx.focus(back.clone(), true);
                        },
                    ),
                ),
        )
        .child(label(l.label.clone(), ty::PROVIDER, ink.ink))
        .child(
            label(
                l.percent.map_or("–".into(), |p| format!("{}%", p.round())),
                rune::TextStyle::new(32.0, 500.0).lh(36.0).family(ty::FIGURES_FACE),
                ink.figure(level),
            )
            .key("dash-drawer-pct"),
        );
    let w = window_of(input, account, i);
    if let Some(w) = w {
        if let (Some(r), Some(d)) = (w.resets_at, w.duration_secs)
            && let Some(p) = history::project(w.percent_used.value(), input.now.0, r.0, d)
        {
            c = c.child(
                label(projection_sentence(p, r.0, input.h24), ty::BODY, ink.ink)
                    .key("dash-drawer-projection")
                    .wrap(),
            );
        }
        c = c.child(burn_chart(input, account, w, ink));
    }
    let fact = |k: &str, v: String| {
        row()
            .w_full()
            .h(30.0)
            .items_center()
            .child(label(k.to_owned(), ty::BODY, ink.muted).grow(1.0))
            .child(label(v, ty::FIGURE, ink.ink))
    };
    let mut facts = col().w_full().child(hairline::hairline("dash-drawer-hair", ink));
    facts = facts.child(fact("Pace", l.pace.clone().unwrap_or_else(|| "–".into())));
    facts = facts.child(fact("Refills", l.reset.clone().unwrap_or_else(|| "–".into())));
    facts = facts.child(fact(
        "Window",
        w.and_then(|w| w.duration_secs)
            .map_or_else(|| "–".into(), window_length),
    ));
    facts = facts.child(fact(
        "Reset credits",
        a.reset_credits.map_or_else(|| "0".into(), |n| n.to_string()),
    ));
    c = c.child(facts);
    // "Use reset credit" when the Account has credits (docs/design.md, Row detail): the popup's
    // panel, the same stored spend and confirm rules (crates/app/src/reset_spend.rs).
    if a.can_spend && (a.reset_credits.is_some() || a.spend.is_some()) {
        c = c.child(crate::view::credit_el::<S>(
            a,
            a.reset_credits,
            "Use reset credit",
            ink,
            &actions.credit,
        ));
    }
    Some(c)
}

/// The whole Dashboard window.
pub fn window<S: 'static>(input: &Input, ink: &Ink, actions: &Actions) -> El {
    let rail = rail_model(input);
    let (f, escape) = (actions.select, actions.escape);
    // Escape cancels the drawer's open Reset Credit panel first; else it closes the drawer and
    // returns focus to the selected row (docs/design.md, Row detail).
    let open_panel: Vec<String> = input
        .selected
        .and_then(|(id, _)| {
            input
                .model
                .sections
                .iter()
                .flat_map(|s| &s.accounts)
                .find(|a| a.id == id)
        })
        .filter(|a| {
            a.spend
                .as_ref()
                .is_some_and(|s| !matches!(s, SpendView::Resetting { .. } | SpendView::Held { .. }))
        })
        .map(|a| vec![a.id.clone()])
        .unwrap_or_default();
    let back = input.selected.map(|(id, i)| row_key(id, i));
    col()
        .key("dashboard")
        .on_escape(move |_: &mut S, tx: &mut Tx| {
            if escape(&open_panel) {
                return;
            }
            f(None);
            if let Some(k) = &back {
                tx.focus(k.clone(), true);
            }
        })
        .w_full()
        .h_full()
        .fill(ink.bg)
        .child(header_el::<S>(input, rail.as_ref(), ink, actions))
        .child(hairline::hairline("dash-header-hair", ink))
        .children(lanes_el(input, ink).map(|l| {
            col()
                .w_full()
                .child(l)
                .child(hairline::hairline("dash-lanes-hair", ink))
        }))
        .child(
            row()
                .key("dash-body")
                .w_full()
                .grow(1.0)
                .shrink()
                .child(table::<S>(input, ink, actions))
                .child(col().w(1.0).h_full().fill(ink.hair))
                .child(
                    match input.selected.and_then(|(a, i)| drawer::<S>(input, a, i, ink, actions)) {
                        Some(d) => d,
                        None => rail_el(input, rail.as_ref(), ink),
                    },
                ),
        )
}

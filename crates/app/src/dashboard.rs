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
use headroom::limits::{self, Level, WARN_AT};
use headroom::metrics::{self, StatusCounts};
use headroom_core::renewal::CivilDate;
use headroom_core::{AccountStatus, ProviderId, Snapshot, UnixTime};
use rune::{Align, El, ScrollSpec, Tx, col, row};

use crate::view::{AccountView, Header, Model, Notice};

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
    pub now: UnixTime,
    pub today: CivilDate,
    pub h24: bool,
}

pub struct Actions {
    pub refresh: fn(),
    pub sign_in: fn(ProviderId),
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
    let s = input.shown?;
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
                    level: Level::of(r.percent),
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
        Header::NoAccounts => ("No accounts yet".into(), String::new()),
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
                format!("All limits under {WARN_AT}%")
            } else {
                format!("{over} of {total} limits over {WARN_AT}%")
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
    row()
        .key("dash-header")
        .w_full()
        .px(SECTION)
        .py(space::INSET)
        .gap(space::INSET)
        .items_center()
        .child(text_col)
        .child(press::<S>(
            hairline::button_sm("dash-refresh", refresh, ink),
            actions.refresh,
        ))
}

fn pace_color(pace: &str, ink: &Ink) -> rune::Color {
    if pace.ends_with("ahead") { ink.warn_t } else { ink.muted }
}

fn limit_el(key: &str, l: &hairline::Limit, ink: &Ink) -> El {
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
        .child(
            label(l.reset.clone().unwrap_or_default(), ty::FIGURE, ink.muted)
                .key(format!("{key}-reset"))
                .w(COL_REFILL)
                .align(Align::End)
                .single_line(),
        )
        .child(row().w(COL_RENEWS));
    if l.stale { r.opacity(hairline::STALE) } else { r }
}

fn account_el<S: 'static>(provider: ProviderId, a: &AccountView, ink: &Ink, actions: &Actions) -> El {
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
            .child(limit_el(&format!("dash-acct-{k}-w{i}"), l, ink));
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

fn column_head(ink: &Ink) -> El {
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

fn table<S: 'static>(m: &Model, ink: &Ink, actions: &Actions) -> El {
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
        .child(column_head(ink))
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
                    .child(label("No accounts yet", ty::SUMMARY, ink.ink))
                    .child(label(
                        "Sign in to a Provider's tool, or add an account from the tray menu.",
                        ty::BODY,
                        ink.muted,
                    )),
            )
        }
        _ => {}
    }
    for s in &m.sections {
        for a in &s.accounts {
            c = c
                .child(account_el::<S>(s.provider, a, ink, actions))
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

/// Refill and renewal marks of the shown Accounts: each current Window Reset in its window's
/// state, and each next Renewal Date.
pub fn calendar_marks(input: &Input) -> Vec<(CivilDate, Mark)> {
    let Some(s) = input.shown else { return Vec::new() };
    let mut out = Vec::new();
    for a in &s.accounts {
        if let AccountStatus::Ok(r) = &a.status {
            for w in r.current_windows(input.now) {
                if let Some(d) = w.resets_at.and_then(local_day) {
                    out.push((d, Mark::Refill(Level::of(w.percent_used.value()))));
                }
            }
        }
    }
    for (_, d) in metrics::next_renewals(s, input.renewals) {
        out.push((d, Mark::Renewal));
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
    let placed = calendar::place(&grid, &calendar_marks(input));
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

/// The whole Dashboard window.
pub fn window<S: 'static>(input: &Input, ink: &Ink, actions: &Actions) -> El {
    let rail = rail_model(input);
    col()
        .key("dashboard")
        .w_full()
        .h_full()
        .fill(ink.bg)
        .child(header_el::<S>(input, rail.as_ref(), ink, actions))
        .child(hairline::hairline("dash-header-hair", ink))
        // #25 (refill lanes and history) goes here, between the header and the body.
        .child(
            row()
                .key("dash-body")
                .w_full()
                .grow(1.0)
                .shrink()
                .child(table::<S>(input.model, ink, actions))
                .child(col().w(1.0).h_full().fill(ink.hair))
                .child(rail_el(input, rail.as_ref(), ink)),
        )
}

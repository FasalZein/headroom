//! The Dashboard window (#24, docs/design.md Dashboard window): every shown Account and its Usage
//! Windows in one table, drawn from the popup's model (same values), and a rail of system-wide
//! metrics: Accounts by status, tightest Usage Windows ranked, next Window Resets. It shares the
//! app state with the popup, so it redraws after every read. The refill lanes and history columns
//! (#25: "Last 7 days" sparklines, the burn chart drawer) sit between the header and the body and
//! in `limit_el`.

use chrono::{Local, NaiveDate, TimeZone};
use headroom::hairline::{self, Ink, label, space, ty};
use headroom::history::{self, Projection, Range};
use headroom::interact::{self, AccountAction, Entry, LimitAction, ProviderAction, Toggle};
use headroom::kit::{self, ButtonKind, ButtonSize, Look, UiIcon};
use headroom::limits::{self, Level};
use headroom::metrics::{self, StatusCounts};
use headroom_core::display::DisplayPrefs;
use headroom_core::{AccountStatus, AlertThresholds, ProviderId, Snapshot, UnixTime, UsageWindow};
use rune::{Align, El, ScrollSpec, Tx, col, row};

use crate::view::{self, AccountView, Header, Model, Notice, SpendView, press};

mod drawer;
#[cfg(feature = "test-endpoints")]
pub mod fixture;
mod header;
mod lanes;
mod rail;
mod shown;
mod table;
pub(crate) use self::drawer::*;
pub(crate) use self::header::*;
use self::lanes::*;
use self::rail::*;
pub(crate) use self::shown::*;
use self::table::*;

/// Default and minimum size (docs/design.md).
pub const SIZE: (f32, f32) = (1180.0, 760.0);
pub const MIN_SIZE: (f32, f32) = (960.0, 600.0);
const RAIL_W: f32 = 320.0;
const SECTION: f32 = 24.0;
/// Table columns: Limit · Used (bar 120 + % 40) · Pace · Refills.
const COL_BAR: f32 = 120.0;
const COL_PCT: f32 = 40.0;
const COL_PACE: f32 = 110.0;
const COL_REFILL: f32 = 90.0;
/// "Last 7 days": 7 bars 5 wide, 2 apart.
const COL_HIST: f32 = 64.0;
const DRAWER_W: f32 = 460.0;
/// Range segment width and the Refresh slot (the e2e clicks segments from the right edge).
const SEG_W: f32 = 72.0;
const REFRESH_W: f32 = 100.0;
const CHART_W: f32 = DRAWER_W - 2.0 * SECTION;
const CHART_H: f32 = 140.0;
/// The burn chart's y-axis label gutter.
const Y_GUTTER: f32 = 34.0;
const LANE_NAME_W: f32 = 150.0;
/// Rows listed per rail metric.
const RAIL_ROWS: usize = 5;

/// What the Dashboard shows beside the popup's model.
pub struct Input<'a> {
    pub model: &'a Model,
    /// The shown Snapshot (hidden Accounts left out), the one the model was built from.
    pub shown: Option<&'a Snapshot>,
    pub now: UnixTime,
    /// Today in the local zone (the lanes' and sparklines' days).
    pub today: NaiveDate,
    pub h24: bool,
    /// Usage history samples (state store), for the sparklines and the burn chart.
    pub history: &'a history::Index,
    /// The limit row whose drawer is open: Account id and Usage Window index.
    pub selected: Option<(&'a str, usize)>,
    /// The sparklines' range.
    pub range: Range,
    /// Reset and amount formats, Privacy Mode, Unify (already applied to `shown` and `model`).
    pub prefs: DisplayPrefs,
    /// Pinned Account ids (the menus' Pin / Unpin).
    pub pinned: &'a [String],
    /// Merged Accounts' credit owners: (merged id, each owner as its own AccountView, decorated
    /// with its spend state). The drawer shows one Reset Credit panel per owner.
    pub credit_owners: &'a [(String, Vec<AccountView>)],
    /// The window's width in points (`Cx::window_size`): below the default width an open drawer
    /// leaves the table too little room for every column.
    pub width: f32,
    /// The window's height in points (an in-window menu stays inside it).
    pub height: f32,
    /// Menus are drawn in the window from `menu` (Linux: no native pop-up menus, and Rune's shared
    /// windows have no `on_popup_menu` hook; review C windows.rs:318).
    pub in_window_menus: bool,
    /// The open in-window menu.
    pub menu: Option<&'a Menu>,
}

/// A right-click / Shift+F10 menu the Dashboard draws itself: where it opens, its item titles,
/// and what a pick of item `i` does (the action captured when the menu opened).
#[derive(Clone)]
pub struct Menu {
    pub at: (f32, f32),
    pub items: Vec<String>,
    pub pick: std::sync::Arc<dyn Fn(usize) + Send + Sync>,
}

impl std::fmt::Debug for Menu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Menu")
            .field("at", &self.at)
            .field("items", &self.items)
            .finish()
    }
}

impl Input<'_> {
    /// The table drops its Pace and history columns: the drawer is open and the window is
    /// narrower than the default 1180 (at the 960 × 600 minimum the limit names and refills
    /// otherwise crop away).
    pub fn narrow(&self) -> bool {
        self.selected.is_some() && self.width < SIZE.0
    }
}

/// The Accounts whose Reset Credit panels the drawer for `id` shows: the owners of a merged
/// Account, else the Account itself.
pub fn credit_accounts<'a>(input: &'a Input, a: &'a AccountView) -> Vec<&'a AccountView> {
    match input.credit_owners.iter().find(|(m, _)| *m == a.id) {
        Some((_, owners)) => owners.iter().collect(),
        None => vec![a],
    }
}

pub struct Actions {
    pub refresh: fn(),
    pub sign_in: fn(ProviderId),
    /// Opens (Account id, window id) in the drawer, or closes it.
    pub select: fn(Option<(String, String)>),
    pub set_range: fn(Range),
    /// Opens Settings with the Add account sheet (the no-accounts state).
    pub add_account: fn(),
    /// The drawer's Reset Credit panel (the popup's, view::credit_el).
    pub credit: crate::view::CreditActions,
    /// Escape: cancels an open Reset Credit panel among these Accounts; false when none is open.
    pub escape: fn(&[String]) -> bool,
    /// A click on a reset time or an amount flips every row's format (the popup's, persisted).
    pub flip: fn(Toggle),
    /// An Account's right-click menu item.
    pub account: fn(&str, AccountAction),
    /// A merged Account's right-click menu item (the popup's Provider menu).
    pub provider: fn(ProviderId, ProviderAction),
    /// A limit row's right-click menu item: the Accounts it writes to (`Limit::pick_targets`),
    /// Usage Window id.
    pub limit: fn(&[String], &str, LimitAction),
    /// Opens (Some) or closes (None) the in-window menu.
    pub menu: fn(Option<Menu>),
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
}

fn window_name(s: &Snapshot, account: usize, window: usize) -> (String, String) {
    let a = &s.accounts[account];
    let w = match &a.status {
        AccountStatus::Ok(r) => r.windows[window].label.clone(),
        _ => String::new(),
    };
    (format!("{} {}", a.provider.name(), a.label), w)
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
        .map(|a| {
            credit_accounts(input, a)
                .into_iter()
                .filter(|a| {
                    a.spend
                        .as_ref()
                        .is_some_and(|s| !matches!(s, SpendView::Resetting { .. } | SpendView::Held { .. }))
                })
                .map(|a| a.id.clone())
                .collect()
        })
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
                        None => rail_el(rail.as_ref(), ink),
                    },
                ),
        )
        .children(input.menu.map(|m| menu_el::<S>(m, input, ink, actions.menu)))
}

/// The open in-window menu, inside the window: a pick closes it and runs the action captured when
/// it opened; Escape or a click outside closes it.
fn menu_el<S: 'static>(m: &Menu, input: &Input, ink: &Ink, set: fn(Option<Menu>)) -> El {
    let rows: Vec<(String, bool, bool)> = m.items.iter().map(|t| (t.clone(), false, true)).collect();
    let at = hairline::menu_origin(m.at.0, m.at.1, m.at.1, rows.len(), 0.0, (input.width, input.height));
    let pick = m.pick.clone();
    hairline::in_window_menu(
        "dash-menu",
        &rows,
        at,
        0.0,
        ink,
        move |_: &mut S, _: &mut Tx, i| {
            set(None);
            pick(i);
        },
        move |_: &mut S, _: &mut Tx| set(None),
    )
}

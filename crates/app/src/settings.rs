//! The Settings window (docs/design.md, Settings window; tickets #22 and #23): Accounts (list,
//! hide/show, rename, remove, Renewal Date, Add account sheet with Found on this Mac, Sign in and
//! Proxy Hub), Alerts (thresholds, renewal lead days) and General (refresh interval, launch at
//! login, Pinned Accounts). Every change saves at once to the state store; there is no Save button.

use headroom::hairline::{self, Ink, space, ty};
use headroom_core::{
    AccountId, AccountRecord, AccountSource, AccountStatus, AlertThresholds, Appearance, CivilDate, PinRefused,
    Recurrence, RefreshInterval, RenewalDate, RenewalSchedule, Settings, Store, TimeFormat, lead_days,
};
use rune::{App, AppSpec, Cx, El, TextEdit, Tx, WindowSpec, col, row, text, text_input};

use crate::{PROVIDERS, ctx, lock};

mod accounts;
mod add_sheet;
mod alerts;
mod general;
use self::accounts::*;
use self::add_sheet::*;
use self::alerts::*;
use self::general::*;

const WIDTH: f32 = 720.0;
const KEY: &str = "settings";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Accounts,
    Alerts,
    General,
}

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Tab::Accounts => "Accounts",
            Tab::Alerts => "Alerts",
            Tab::General => "General",
        }
    }
}

/// One Account as Settings lists it.
#[derive(Clone, Debug)]
struct Row {
    record: AccountRecord,
    /// The plan, or the login error.
    detail: Option<String>,
    login_broken: bool,
    renewal: Option<RenewalSchedule>,
}

/// An open inline editor on one Account row.
enum Editing {
    Rename(String, TextEdit),
    Renewal(String, TextEdit, Recurrence, rune_headless::DatePickerState),
    /// The remove confirmation for an in-app Account.
    Remove(String),
}

pub struct State {
    tab: Tab,
    rows: Vec<Row>,
    /// The Pinned Accounts in pin order (the tray title's order).
    pinned: Vec<AccountId>,
    settings: Settings,
    sheet: bool,
    editing: Option<Editing>,
    api_key: Option<(headroom_core::ProviderId, TextEdit)>,
    hub_url: TextEdit,
    hub_key: TextEdit,
    hub_status: Option<String>,
    /// The last action's outcome or error, shown at the top of the window.
    message: Option<String>,
    /// What the OS reports for Headroom's login item; the Launch at login switch follows it.
    login_item: rune::LoginItemStatus,
    /// A running sign-in's progress line (device code, waiting, done), shown in the sheet.
    sign_in: Option<String>,
    /// The global shortcut recorder (General).
    shortcut: rune_headless::ShortcutRecorderState,
    /// A row drag in progress: (row index it started on, index it would land on).
    drag: Option<(usize, usize)>,
}

/// Test builds: opens Settings at a named page (accounts, alerts, general, add).
#[cfg(feature = "test-endpoints")]
pub fn open_page(tx: &mut Tx, page: &str) {
    match page {
        "alerts" => open_with(tx, Tab::Alerts, false),
        "general" => open_with(tx, Tab::General, false),
        "add" => open_with(tx, Tab::Accounts, true),
        _ => open_with(tx, Tab::Accounts, false),
    }
}

/// Opens the Settings window (or brings it forward), on the UI thread.
pub fn open(tx: &mut Tx, tab: Tab) {
    open_with(tx, tab, false)
}

/// The Settings window once opened: later opens show it again instead of creating another.
static WINDOW: std::sync::Mutex<Option<rune::AppHandle<State>>> = std::sync::Mutex::new(None);

/// After a read or a sign-in: the open window lists the Accounts again and shows `message`.
pub fn refresh(message: Option<String>) {
    if let Some(h) = lock(&WINDOW).as_ref() {
        h.update(move |s, _| {
            reload(s);
            if message.is_some() {
                s.message = message;
            }
        });
    }
}

/// Redraws the open Settings window from what it reads at draw time (the update row), keeping its loaded data and
/// unsaved edits.
pub fn redraw() {
    if let Some(h) = lock(&WINDOW).as_ref() {
        h.update(|_, _| {});
    }
}

/// A sign-in's progress line: the open Settings window shows it in the Add account sheet.
pub fn sign_in_status(line: String) {
    if let Some(h) = lock(&WINDOW).as_ref() {
        h.update(move |s, _| s.sign_in = Some(line));
    }
}

pub fn open_with(tx: &mut Tx, tab: Tab, sheet: bool) {
    if let Some(h) = lock(&WINDOW).as_ref() {
        h.update(move |s, tx| {
            s.tab = tab;
            s.sheet = sheet;
            reload(s);
            tx.set_title(tab.name());
        });
        h.open();
        h.focus();
        return;
    }
    let spec = AppSpec::new(tab.name(), (WIDTH, 520.0), || init(Tab::Accounts), view);
    let app = App::new(spec)
        .init(move || State { sheet, ..init(tab) })
        .app_id(headroom::keychain::BUNDLE_ID)
        .keep_running()
        // A standard title bar showing the tab name (Rune's default draws content under it).
        .chrome(rune::Chrome {
            full_size_content: false,
            ..Default::default()
        })
        .fit_content_height();
    *lock(&WINDOW) = Some(app.handle());
    rune::open_window(WindowSpec::from_app(KEY, app));
    tx.focus_window(KEY);
}

fn init(tab: Tab) -> State {
    let mut s = State {
        tab,
        rows: Vec::new(),
        pinned: Vec::new(),
        settings: Settings::default(),
        sheet: false,
        editing: None,
        api_key: None,
        hub_url: TextEdit::new(headroom_core::proxy_hub::DEFAULT_HUB_URL),
        hub_key: TextEdit::new(""),
        hub_status: None,
        message: None,
        login_item: rune::LoginItemStatus::Disabled,
        sign_in: None,
        drag: None,
        shortcut: rune_headless::ShortcutRecorderState::new(crate::hotkey::current()),
    };
    reload(&mut s);
    s
}

/// Reads Accounts, Renewal Dates and settings from the state store.
fn reload(s: &mut State) {
    let guard = lock(&ctx().store);
    let Some(store) = guard.as_ref() else {
        s.message = Some("No state store: settings cannot be kept.".into());
        return;
    };
    s.settings = store.settings().unwrap_or_else(|e| {
        s.message = Some(e.to_string());
        Settings::default()
    });
    if let Ok(Some(url)) = store.proxy_hub() {
        s.hub_url = TextEdit::new(url.to_string());
        s.hub_status = Some(format!("Connected to {url}"));
    }
    s.rows = rows(store).unwrap_or_else(|e| {
        s.message = Some(e);
        Vec::new()
    });
    s.pinned = store.pinned_accounts().unwrap_or_else(|e| {
        s.message = Some(e.to_string());
        Vec::new()
    });
    s.login_item = rune::login_item_status();
}

fn rows(store: &Store) -> Result<Vec<Row>, String> {
    let accounts = store.accounts().map_err(|e| e.to_string())?;
    let renewals = store.renewals().map_err(|e| e.to_string())?;
    let snapshot = store.last_snapshot().map_err(|e| e.to_string())?;
    let mut rows: Vec<Row> = accounts
        .into_iter()
        .map(|record| {
            let seen = snapshot
                .as_ref()
                .and_then(|snap| snap.accounts.iter().find(|a| a.id == record.id.as_str()));
            let (detail, login_broken) = match seen.map(|a| &a.status) {
                Some(AccountStatus::Ok(r)) => (r.subscription.clone(), false),
                Some(AccountStatus::Failed(headroom_core::ProviderError::LoginBroken { .. })) => {
                    (Some("Login expired".to_owned()), true)
                }
                Some(AccountStatus::Failed(e)) => (Some(short(&e.to_string())), false),
                Some(AccountStatus::Unreadable(e)) => (Some(short(&e.to_string())), false),
                Some(AccountStatus::Disabled { reason }) => (Some(format!("Disabled: {reason}")), false),
                None => (None, false),
            };
            let renewal = renewals.iter().find(|r| r.account_id == record.id).map(|r| r.schedule);
            Row {
                record,
                detail,
                login_broken,
                renewal,
            }
        })
        .collect();
    // Hidden Accounts at the end, dimmed (design: Account row).
    rows.sort_by_key(|r| r.record.hidden);
    Ok(rows)
}

/// A Provider message cut to one row's width.
fn short(s: &str) -> String {
    const MAX: usize = 44;
    match s.char_indices().nth(MAX) {
        Some((at, _)) => format!("{}…", &s[..at]),
        None => s.to_owned(),
    }
}

/// Runs `f` with the state store, then reloads; an error becomes the window's message.
fn with_store(s: &mut State, f: impl FnOnce(&Store) -> Result<Option<String>, String>) {
    let result = match lock(&ctx().store).as_ref() {
        Some(store) => f(store),
        None => Err("no state store".into()),
    };
    match result {
        Ok(msg) => {
            reload(s);
            if msg.is_some() {
                s.message = msg;
            }
        }
        Err(e) => s.message = Some(e),
    }
}

fn save_settings(s: &mut State, change: impl FnOnce(&mut Settings)) {
    let mut next = s.settings.clone();
    change(&mut next);
    with_store(s, |store| {
        store.save_settings(&next).map(|()| None).map_err(|e| e.to_string())
    });
    crate::settings_changed();
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (dark, _) = crate::appearance(cx.system_dark());
    let ink = Ink::of(dark);
    hairline::focus_ring(cx, &ink);
    let body = if s.sheet {
        add_sheet(s, &ink)
    } else {
        match s.tab {
            Tab::Accounts => accounts_tab(s, &ink),
            Tab::Alerts => alerts_tab(s, &ink),
            Tab::General => general_tab(s, &ink),
        }
    };
    let mut page = col()
        .w(WIDTH)
        .fill(ink.bg)
        .child(tabs(s, &ink))
        .child(hairline::hairline("tabs-line", &ink));
    if let Some(m) = &s.message {
        page = page.child(
            row()
                .px(32.0)
                .py(8.0)
                .child(hairline::label(m.clone(), ty::SMALL, ink.muted).key("message")),
        );
    }
    page.child(col().px(32.0).py(16.0).gap(0.0).child(body))
}

fn tabs(s: &State, ink: &Ink) -> El {
    let tab = |t: Tab, glyph: &str| {
        let on = s.tab == t && !s.sheet;
        col()
            .key(format!("tab-{}", t.name()))
            .size(84.0, 48.0)
            .center()
            .radius(space::RADIUS_CONTROL)
            .fill(if on { ink.btn } else { ink.bg })
            .role("tab")
            .label(t.name())
            .gap(2.0)
            .child(hairline::label(
                glyph.to_owned(),
                rune::tok::TextStyle::new(14.0, 400.0),
                if on { ink.ink } else { ink.muted },
            ))
            .child(hairline::label(
                t.name(),
                ty::MICRO,
                if on { ink.ink } else { ink.muted },
            ))
            .on_press_tx(move |s: &mut State, tx: &mut Tx| {
                s.tab = t;
                s.sheet = false;
                s.message = None;
                tx.set_title(t.name());
            })
    };
    row()
        .w_full()
        .py(6.0)
        .gap(4.0)
        .justify_center()
        .child(tab(Tab::Accounts, "◉"))
        .child(tab(Tab::Alerts, "◔"))
        .child(tab(Tab::General, "⚙"))
}

/// A Settings row: label left, control right, min height 44, hairline under it.
fn setting_row(key: &str, label: &str, sub: Option<&str>, control: El, ink: &Ink) -> El {
    let mut left = col()
        .grow(1.0)
        .child(hairline::label(label.to_owned(), ty::BODY, ink.ink));
    if let Some(sub) = sub {
        left = left.child(hairline::label(sub.to_owned(), ty::SMALL, ink.muted));
    }
    col()
        .key(key.to_owned())
        .w_full()
        .child(
            row()
                .w_full()
                .min_h(44.0)
                .items_center()
                .gap(space::ITEM)
                .child(left)
                .child(control),
        )
        .child(hairline::hairline(&format!("{key}-line"), ink))
}

/// A segmented control: 24 tall in a 2 pt `btn` track, active segment `raised`.
fn segmented<T: Copy + PartialEq + 'static>(
    key: &str,
    options: &[(T, &str)],
    current: T,
    ink: &Ink,
    pick: fn(&mut State, T),
) -> El {
    let mut track = row()
        .key(key.to_owned())
        .h(24.0)
        .padding(2.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.btn)
        .gap(2.0);
    for (i, (value, label)) in options.iter().enumerate() {
        let on = *value == current;
        let value = *value;
        track = track.child(
            row()
                .key(format!("{key}-{i}"))
                .h(20.0)
                .px(10.0)
                .radius(4.0)
                .center()
                .fill(if on { ink.raised } else { rune::Color::TRANSPARENT })
                .role("radio")
                .label((*label).to_owned())
                .child(hairline::label(
                    (*label).to_owned(),
                    ty::BUTTON,
                    if on { ink.ink } else { ink.muted },
                ))
                .on_press(move |s: &mut State| pick(s, value)),
        );
    }
    track
}

fn primary(key: &str, label: &str, ink: &Ink) -> El {
    row()
        .key(key.to_owned())
        .h(28.0)
        .px(12.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.pri)
        .items_center()
        .role("button")
        .label(label.to_owned())
        .child(text(label.to_owned()).font(ty::BUTTON).color(ink.pri_ink).single_line())
}

fn field(edit: &TextEdit, key: &str, w: f32, ink: &Ink) -> El {
    text_input(edit, ty::BODY)
        .key(key.to_owned())
        .single_line()
        .w(w)
        .h(28.0)
        .px(8.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.raised)
        .border(1.0, ink.hair)
        .color(ink.ink)
}

// ---------------------------------------------------------------- Accounts

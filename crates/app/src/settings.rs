//! The Settings window (docs/design.md, Settings window; tickets #22 and #23): Accounts (list,
//! hide/show, rename, remove, Add account sheet with Found on this Mac, Sign in and Proxy Hub),
//! Alerts (thresholds) and General (refresh interval, launch at login, Pinned Accounts). Every
//! change saves at once to the state store; there is no Save button.

use headroom::hairline::{self, Ink, space, ty};
use headroom_core::{
    AccountId, AccountRecord, AccountSource, AccountStatus, AlertThresholds, Appearance, PinRefused, RefreshInterval,
    Settings, Store, TimeFormat,
};
use rune::{App, AppSpec, Cx, El, TextEdit, Tx, WindowSpec, col, row};

use crate::{PROVIDERS, ctx, lock};

mod accounts;
mod add_sheet;
mod alerts;
mod general;
use self::accounts::*;
pub(crate) use self::add_sheet::API_KEY;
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
}

/// An open inline editor on one Account row.
enum Editing {
    Rename(String, Box<TextEdit>),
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
    /// The API-key field: its Provider, the key, and the Account a Replace key… / Sign in is for
    /// (None: a new Account). A key for another Account is refused (review C settings.rs:211).
    api_key: Option<(headroom_core::ProviderId, TextEdit, Option<AccountId>)>,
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
    /// A pop-up menu drawn in the window where the platform has no native menus (Linux).
    menu: Option<rune::PopupMenuRequest>,
    /// Every Account id and name this window has listed (kept after a removal), so Privacy Mode
    /// masks them in status lines at paint time (review C add_sheet.rs:253).
    known: Vec<String>,
}

/// Status text Settings paints (the message line, the sign-in line) that may name an Account:
/// under Privacy Mode every name and id it has listed, any e-mail and a sign-in's added name are
/// masked at paint, whenever the text was made.
fn painted(s: &State, text: &str, privacy: bool) -> String {
    let names: Vec<&str> = s.known.iter().map(String::as_str).collect();
    headroom::privacy::top_line(text, &names, privacy)
}

/// Privacy Mode turned on: an open Rename field stops showing the name it was prefilled with.
fn hide_open_names(s: &mut State, privacy: bool) {
    if let (true, Some(Editing::Rename(_, e))) = (privacy, &mut s.editing) {
        **e = TextEdit::new("");
    }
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

/// Test builds: seeds sample Accounts into an empty store and renders `page` headless (run with
/// `--snap <png>`, `RUNE_DIRS_ROOT=<tmp>`); see AGENTS.md "Kit".
#[cfg(feature = "test-endpoints")]
pub fn snap(page: &str) {
    use headroom_core::ProviderId;
    // `<page>-privacy` renders the page with Privacy Mode on.
    let (page, privacy) = page.strip_suffix("-privacy").map_or((page, false), |p| (p, true));
    if privacy {
        let mut prefs = *lock(&crate::windows::PREFS);
        prefs.privacy_mode = true;
        *lock(&crate::windows::PREFS) = prefs;
        if let Some(store) = lock(&ctx().store).as_ref()
            && let Err(e) = store.save_display_prefs(&prefs)
        {
            eprintln!("headroom: snap privacy: {e}");
        }
    }
    if let Some(store) = lock(&ctx().store).as_ref() {
        let seed = [
            (
                "claude:work@example.com",
                ProviderId::Claude,
                AccountSource::SignedIn,
                "Work",
            ),
            ("codex:acct-1", ProviderId::Codex, AccountSource::Detected, "Personal"),
            ("cursor:me", ProviderId::Cursor, AccountSource::SignedIn, "Team"),
            (
                "openrouter:key",
                ProviderId::OpenRouter,
                AccountSource::SignedIn,
                "OpenRouter key",
            ),
            (
                "copilot:github.com/octocat",
                ProviderId::Copilot,
                AccountSource::Detected,
                "octocat",
            ),
        ];
        for (id, provider, source, label) in seed {
            let record = AccountRecord {
                id: AccountId::new(id),
                provider,
                source,
                label: label.to_owned(),
                hidden: false,
            };
            if let Err(e) = store.add_account_if_new(&record) {
                eprintln!("headroom: snap seed {id}: {e}");
            }
        }
        for id in ["claude:work@example.com", "codex:acct-1"] {
            let _ = store.set_pinned(&AccountId::new(id), true);
        }
    }
    let (tab, sheet) = match page {
        "alerts" => (Tab::Alerts, false),
        "general" => (Tab::General, false),
        "add" => (Tab::Accounts, true),
        _ => (Tab::Accounts, false),
    };
    App::new(AppSpec {
        fonts: &hairline::FONTS,
        // Headless runs do not fit the height to content: render tall, scripts/snap-settings.sh trims.
        ..AppSpec::new(tab.name(), (WIDTH, 900.0), || init(Tab::Accounts), view)
    })
    .init(move || State { sheet, ..init(tab) })
    .tab_visits_controls(true)
    .on_popup_menu(|s: &mut State, req, _| s.menu = Some(req))
    .run();
}

/// Opens the Settings window (or brings it forward), on the UI thread.
pub fn open(tx: &mut Tx, tab: Tab) {
    open_with(tx, tab, false)
}

/// What an Account menu pick (popup, Dashboard) opens in Settings > Accounts on that Account's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountEdit {
    Rename,
    Remove,
    ReplaceKey,
}

/// Opens Settings > Accounts at Account `id` with `edit` open: the Rename field (empty under
/// Privacy Mode), the remove confirmation, or the Add account sheet's key field for its Provider.
pub fn open_account(tx: &mut Tx, id: String, edit: AccountEdit) {
    open_with(tx, Tab::Accounts, false);
    if let Some(h) = lock(&WINDOW).as_ref() {
        h.update(move |s, _| {
            reload(s);
            apply_edit(s, &id, edit);
        });
    }
}

/// Opens `edit` on Account `id`'s row; an unknown Account says so.
fn apply_edit(s: &mut State, id: &str, edit: AccountEdit) {
    let Some(r) = s.rows.iter().find(|r| r.record.id.as_str() == id) else {
        s.message = Some("That account is no longer listed.".into());
        return;
    };
    match edit {
        AccountEdit::Rename => {
            let label = if privacy_on() {
                String::new()
            } else {
                r.record.label.clone()
            };
            s.editing = Some(Editing::Rename(id.to_owned(), Box::new(TextEdit::new(label))));
        }
        AccountEdit::Remove => s.editing = Some(Editing::Remove(id.to_owned())),
        AccountEdit::ReplaceKey => {
            s.sheet = true;
            s.api_key = Some((r.record.provider, TextEdit::new(""), Some(r.record.id.clone())));
        }
    }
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
        h.update(|s, _| hide_open_names(s, accounts::privacy_on()));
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
        .tab_visits_controls(true)
        .on_popup_menu(|s: &mut State, req, _| s.menu = Some(req))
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
        menu: None,
        shortcut: rune_headless::ShortcutRecorderState::new(crate::hotkey::current()),
        known: Vec::new(),
    };
    reload(&mut s);
    s
}

/// Reads Accounts and settings from the state store.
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
    for r in &s.rows {
        for n in [r.record.id.as_str(), r.record.label.as_str()] {
            if !s.known.iter().any(|k| k == n) {
                s.known.push(n.to_owned());
            }
        }
    }
    s.pinned = store.pinned_accounts().unwrap_or_else(|e| {
        s.message = Some(e.to_string());
        Vec::new()
    });
    s.login_item = rune::login_item_status();
}

fn rows(store: &Store) -> Result<Vec<Row>, String> {
    let accounts = store.accounts().map_err(|e| e.to_string())?;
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
            Row {
                record,
                detail,
                login_broken,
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
    // A failure already shows as the window's message.
    let _ = try_save_settings(s, change);
}

/// Saves the changed settings; an error also shows as the window's message.
fn try_save_settings(s: &mut State, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
    let mut next = s.settings.clone();
    change(&mut next);
    let result = match lock(&ctx().store).as_ref() {
        Some(store) => store.save_settings(&next).map_err(|e| e.to_string()),
        None => Err("no state store".into()),
    };
    match &result {
        Ok(()) => reload(s),
        Err(e) => s.message = Some(e.clone()),
    }
    crate::settings_changed();
    result
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (dark, _) = crate::appearance(cx.system_dark());
    let ink = Ink::of(dark);
    hairline::focus_ring(cx, &ink);
    // The Add account sheet sits over the Accounts tab (docs/design.md: 480 wide sheet).
    let body = match (s.sheet, s.tab) {
        (true, _) | (false, Tab::Accounts) => accounts_tab(s, &ink),
        (false, Tab::Alerts) => alerts_tab(s, &ink),
        (false, Tab::General) => general_tab(s, &ink),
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
                .child(hairline::label(painted(s, m, accounts::privacy_on()), ty::SMALL, ink.muted).key("message")),
        );
    }
    page = page.child(col().px(32.0).py(16.0).gap(0.0).child(body));
    if s.sheet {
        // Tall enough for the sheet; the scrim covers the whole window.
        page = page.min_h(SHEET_WINDOW_H).child(
            col()
                .key("sheet-scrim")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(rune::Color::BLACK.alpha(if dark { 0.45 } else { 0.25 }))
                .items_center()
                .pt(20.0)
                .child(add_sheet(s, &ink)),
        );
    }
    if let Some(req) = &s.menu {
        page = page.child(hairline::fallback_menu(req, cx.window_size(), &ink, |s: &mut State| {
            s.menu = None
        }));
    }
    page
}

/// The window height while the Add account sheet is open.
const SHEET_WINDOW_H: f32 = 700.0;

fn tabs(s: &State, ink: &Ink) -> El {
    use headroom::kit::{Look, UiIcon, tab_item};
    let tab = |t: Tab, icon: UiIcon| {
        let on = s.tab == t && !s.sheet;
        tab_item(&format!("tab-{}", t.name()), icon, t.name(), on, Look::Rest, ink).on_press_tx(
            move |s: &mut State, tx: &mut Tx| {
                s.tab = t;
                s.sheet = false;
                s.message = None;
                tx.set_title(t.name());
            },
        )
    };
    row()
        .w_full()
        .py(6.0)
        .gap(4.0)
        .justify_center()
        .child(tab(Tab::Accounts, UiIcon::Accounts))
        .child(tab(Tab::Alerts, UiIcon::Alerts))
        .child(tab(Tab::General, UiIcon::General))
}

/// A Settings row: label left, control right, min height 44, hairline under it.
fn setting_row(key: &str, label: &str, sub: Option<&str>, control: El, ink: &Ink) -> El {
    let mut left = col()
        .grow(1.0)
        .shrink()
        .gap(2.0)
        .child(hairline::label(label.to_owned(), ty::BODY, ink.ink));
    if let Some(sub) = sub {
        left = left.child(hairline::label(sub.to_owned(), ty::SMALL, ink.muted).wrap());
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

/// A Settings row whose control takes the full width under the label (chip lists).
fn setting_row_below(key: &str, label: &str, sub: Option<&str>, control: El, ink: &Ink) -> El {
    let mut left = col()
        .w_full()
        .gap(2.0)
        .child(hairline::label(label.to_owned(), ty::BODY, ink.ink));
    if let Some(sub) = sub {
        left = left.child(hairline::label(sub.to_owned(), ty::SMALL, ink.muted).wrap());
    }
    col()
        .key(key.to_owned())
        .w_full()
        .child(col().w_full().py(10.0).gap(space::ITEM).child(left).child(control))
        .child(hairline::hairline(&format!("{key}-line"), ink))
}

/// A segmented control (the kit's): 24 tall in a 2 pt `btn` track, active segment `raised`.
fn segmented<T: Copy + PartialEq + 'static>(
    key: &str,
    options: &[(T, &str)],
    current: T,
    ink: &Ink,
    pick: fn(&mut State, T),
) -> El {
    let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
    let at = options.iter().position(|(v, _)| *v == current).unwrap_or(usize::MAX);
    let values: Vec<T> = options.iter().map(|(v, _)| *v).collect();
    headroom::kit::segmented(key, &labels, at, headroom::kit::Look::Rest, ink, move |i, e| {
        let value = values[i];
        e.on_press(move |s: &mut State| pick(s, value))
    })
}

/// A select (the kit's trigger, 132 wide) that opens a native popup menu with the choices, the
/// current one checked.
fn select_menu<T: Copy + PartialEq + std::fmt::Debug + 'static>(
    key: &str,
    options: &[(T, &str)],
    current: T,
    ink: &Ink,
    pick: fn(&mut State, T),
) -> El {
    let shown = options.iter().find(|(v, _)| *v == current).map_or("–", |(_, l)| *l);
    let items: Vec<(T, String)> = options.iter().map(|(v, l)| (*v, (*l).to_owned())).collect();
    let anchor = key.to_owned();
    headroom::kit::select(key, shown, headroom::kit::Look::Rest, ink)
        .min_w(132.0)
        .justify_between()
        .on_press_tx(move |_: &mut State, tx: &mut Tx| {
            let mut menu = rune::PopupMenu::new();
            for (i, (v, l)) in items.iter().enumerate() {
                menu = menu.item(rune::PopupItem::new(i.to_string(), l.clone()).checked(*v == current));
            }
            let values: Vec<T> = items.iter().map(|(v, _)| *v).collect();
            tx.popup_menu(menu, anchor.clone(), move |s: &mut State, picked, _| {
                if let Some(v) = picked.and_then(|p| p.parse::<usize>().ok()).and_then(|i| values.get(i)) {
                    pick(s, *v);
                }
            });
        })
}

fn primary(key: &str, label: &str, ink: &Ink) -> El {
    use headroom::kit::{ButtonKind, ButtonSize, Look, button};
    button(key, label, ButtonKind::Primary, ButtonSize::Regular, Look::Rest, ink)
}

fn field(edit: &TextEdit, key: &str, w: f32, ink: &Ink) -> El {
    headroom::kit::text_field(edit, key, w, ink)
}

// ---------------------------------------------------------------- Accounts

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::TestCase;
    use hegel::generators as gs;

    fn state(rows: Vec<Row>) -> State {
        State {
            tab: Tab::Accounts,
            rows,
            pinned: Vec::new(),
            settings: Settings::default(),
            sheet: false,
            editing: None,
            api_key: None,
            hub_url: TextEdit::new(""),
            hub_key: TextEdit::new(""),
            hub_status: None,
            message: None,
            login_item: rune::LoginItemStatus::Disabled,
            sign_in: None,
            drag: None,
            menu: None,
            shortcut: rune_headless::ShortcutRecorderState::new(None),
            known: Vec::new(),
        }
    }

    // Requirement (Privacy Mode hides names/e-mails everywhere Headroom shows; review C
    // add_sheet.rs:253): a status line made before or after the switch went on (Removing/Removed
    // an Account no longer listed, a sign-in's added name) shows no listed id, name or e-mail
    // while Privacy Mode is on, keeps its status words, and is unchanged off. An open Rename field
    // empties when the switch goes on.
    #[hegel::test(test_cases = 200)]
    fn settings_status_lines_hide_names_under_privacy(tc: TestCase) {
        // Letters no status word holds ("added" holds "dde"), so the search finds only the name.
        let user = tc.draw(gs::text().alphabet("qjz").min_size(3).max_size(8));
        let id = format!("codex:{user}@example.com");
        let label = tc.draw(gs::text().alphabet("ABCDEFGH").min_size(3).max_size(8));
        let mut s = state(Vec::new());
        s.known = vec![id.clone(), label.clone()];
        let line = tc.draw(gs::sampled_from(vec![
            format!("Removing {id}…"),
            format!("Removed {id}; its saved login was deleted from the keychain."),
            format!("Codex: added {label}"),
            format!("{label} not removed: the keychain entry could not be deleted"),
        ]));
        let on = painted(&s, &line, true);
        assert!(
            !on.contains(&user) && !on.contains(&label) && !on.contains('@'),
            "{line} -> {on}"
        );
        assert!(on.contains(headroom::privacy::MASK), "{on}");
        assert_eq!(painted(&s, &line, false), line);
        s.editing = Some(Editing::Rename(id.clone(), Box::new(TextEdit::new(label.clone()))));
        hide_open_names(&mut s, false);
        assert!(matches!(&s.editing, Some(Editing::Rename(_, e)) if e.text == label));
        hide_open_names(&mut s, true);
        assert!(matches!(&s.editing, Some(Editing::Rename(_, e)) if e.text.is_empty()));
    }

    // Requirement (review P1 dashboard/table.rs:67; upstream "An account: ... Rename, Edit Account…"):
    // an Account menu pick opens that Account's own editor in Settings (Rename prefilled with its
    // name, the remove confirmation, or the key field for its Provider), never another Account's,
    // and an Account no longer listed opens nothing.
    #[hegel::test(test_cases = 200)]
    fn an_account_pick_opens_that_accounts_editor(tc: TestCase) {
        let providers = [
            headroom_core::ProviderId::OpenRouter,
            headroom_core::ProviderId::Zai,
            headroom_core::ProviderId::Claude,
        ];
        let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
        let rows: Vec<Row> = (0..n)
            .map(|i| Row {
                record: AccountRecord {
                    id: AccountId::new(format!("p:{i}")),
                    provider: providers[i % 3],
                    source: AccountSource::SignedIn,
                    label: format!("name{i}"),
                    hidden: false,
                },
                detail: None,
                login_broken: false,
            })
            .collect();
        let k = tc.draw(gs::integers::<usize>().min_value(0).max_value(n));
        let edit = tc.draw(gs::sampled_from(vec![
            AccountEdit::Rename,
            AccountEdit::Remove,
            AccountEdit::ReplaceKey,
        ]));
        let mut s = state(rows);
        let id = format!("p:{k}");
        apply_edit(&mut s, &id, edit);
        if k == n {
            assert!(s.editing.is_none() && s.api_key.is_none() && !s.sheet);
            assert!(s.message.is_some());
            return;
        }
        match edit {
            AccountEdit::Rename => match &s.editing {
                Some(Editing::Rename(e, field)) => {
                    assert_eq!(e, &id);
                    assert_eq!(field.text, format!("name{k}"));
                }
                _ => panic!("no rename editor"),
            },
            AccountEdit::Remove => assert!(matches!(&s.editing, Some(Editing::Remove(e)) if *e == id)),
            AccountEdit::ReplaceKey => {
                assert!(s.sheet);
                assert_eq!(s.api_key.as_ref().map(|(p, _, _)| *p), Some(providers[k % 3]));
                // The key field remembers which Account it replaces the key of.
                assert_eq!(
                    s.api_key
                        .as_ref()
                        .and_then(|(_, _, t)| t.as_ref())
                        .map(AccountId::as_str),
                    Some(id.as_str())
                );
            }
        }
    }
}

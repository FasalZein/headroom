//! The Settings window (docs/design.md, Settings window; tickets #22 and #23): Accounts (list,
//! hide/show, rename, remove, Renewal Date, Add account sheet with Found on this Mac, Sign in and
//! Proxy Hub), Alerts (thresholds, renewal lead days) and General (refresh interval, launch at
//! login, menu bar mode). Every change saves at once to the state store; there is no Save button.

use headroom::hairline::{self, Ink, space, ty};
use headroom_core::{
    AccountRecord, AccountSource, AccountStatus, AlertThresholds, Appearance, CivilDate, PinRefused, Pinned,
    PinnedProviders, ProviderId, Recurrence, RefreshInterval, RenewalDate, RenewalSchedule, Settings, Store, TrayMode,
    lead_days,
};
use rune::{App, AppSpec, Cx, El, TextEdit, Tx, WindowSpec, col, row, text, text_input};

use crate::{PROVIDERS, ctx, lock};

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
    /// Providers in the order their first Account was added (the default pinned set's order).
    added: Vec<ProviderId>,
    settings: Settings,
    sheet: bool,
    editing: Option<Editing>,
    api_key: Option<(headroom_core::ProviderId, TextEdit)>,
    hub_url: TextEdit,
    hub_key: TextEdit,
    hub_status: Option<String>,
    /// The last action's outcome or error, shown at the top of the window.
    message: Option<String>,
    login_item: String,
    /// A running sign-in's progress line (device code, waiting, done), shown in the sheet.
    sign_in: Option<String>,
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
        added: Vec::new(),
        settings: Settings::default(),
        sheet: false,
        editing: None,
        api_key: None,
        hub_url: TextEdit::new(headroom_core::proxy_hub::DEFAULT_HUB_URL),
        hub_key: TextEdit::new(""),
        hub_status: None,
        message: None,
        login_item: String::new(),
        sign_in: None,
        drag: None,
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
    // As the tray (main.rs tray_targets): a Provider whose Accounts are all hidden is not pinned.
    let shown: Vec<ProviderId> = s
        .rows
        .iter()
        .filter(|r| !r.record.hidden)
        .map(|r| r.record.provider)
        .collect();
    s.added = store.providers_in_added_order().unwrap_or_else(|e| {
        s.message = Some(e.to_string());
        Vec::new()
    });
    s.added.retain(|p| shown.contains(p));
    s.login_item = format!("{:?}", rune::login_item_status());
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

fn source_badge(source: AccountSource) -> &'static str {
    match source {
        AccountSource::SignedIn => "Signed in",
        AccountSource::ProxyHub => "Proxy Hub",
        _ => "Detected",
    }
}

fn accounts_tab(s: &State, ink: &Ink) -> El {
    let mut list = col().w_full().radius(8.0).border(1.0, ink.hair).fill(ink.raised);
    if s.rows.is_empty() {
        list = list.child(row().min_h(48.0).px(12.0).items_center().child(hairline::label(
            "No accounts yet",
            ty::BODY,
            ink.muted,
        )));
    }
    // While a row is dragged it shows at the place it would land, highlighted.
    let mut shown: Vec<(usize, &Row)> = s.rows.iter().enumerate().collect();
    if let Some((from, to)) = s.drag
        && from < shown.len()
    {
        let moved = shown.remove(from);
        shown.insert(to.min(shown.len()), moved);
    }
    for (pos, (i, r)) in shown.into_iter().enumerate() {
        if pos > 0 {
            list = list.child(hairline::hairline(&format!("acct-line-{pos}"), ink));
        }
        let el = account_row(s, r, i, ink);
        list = list.child(if s.drag.is_some_and(|(f, _)| f == i) {
            el.fill(ink.sel)
        } else {
            el
        });
    }
    col().w_full().gap(space::ITEM + 2.0).child(list).child(
        row()
            .w_full()
            .items_center()
            .child(
                hairline::label(
                    "Drag, or focus a grip and press Up or Down, to set the order in the tray popup.",
                    ty::SMALL,
                    ink.muted,
                )
                .grow(1.0),
            )
            .child(primary("add-account", "Add account", ink).on_press(|s: &mut State| {
                s.sheet = true;
                s.message = None;
            })),
    )
}

fn account_row(s: &State, r: &Row, i: usize, ink: &Ink) -> El {
    let id = r.record.id.as_str().to_owned();
    let name = format!("{} · {}", r.record.provider.name(), r.record.label);
    let sub = match (&r.detail, r.login_broken) {
        (Some(e), true) => hairline::label(e.clone(), ty::SMALL, ink.crit_t),
        (Some(p), false) => hairline::label(p.clone(), ty::SMALL, ink.muted),
        (None, _) => hairline::label("", ty::SMALL, ink.muted),
    };
    let text_col = col()
        .grow(1.0)
        .child(hairline::label(name.clone(), ty::NAME, ink.ink))
        .child(sub);
    let mut line = row()
        .key(format!("acct-{i}"))
        .w_full()
        .min_h(48.0)
        .px(12.0)
        .gap(10.0)
        .items_center()
        .child(grip(i, ink))
        .child(hairline::monogram(r.record.provider.name(), ink))
        .child(text_col);
    if r.login_broken {
        let p = r.record.provider;
        line = line.child(
            hairline::button_sm(&format!("acct-{i}-signin"), "Sign in", ink).on_press(move |s: &mut State| {
                if API_KEY.contains(&p) {
                    s.sheet = true;
                    s.api_key = Some((p, TextEdit::new("")));
                } else {
                    crate::sign_in(p)
                }
            }),
        );
    } else {
        line = line.child(
            row()
                .h(18.0)
                .px(6.0)
                .radius(4.0)
                .fill(ink.btn)
                .items_center()
                .child(hairline::label(source_badge(r.record.source), ty::MICRO, ink.muted)),
        );
    }
    let editing_this = match &s.editing {
        Some(Editing::Rename(e, _)) | Some(Editing::Renewal(e, _, _, _)) | Some(Editing::Remove(e)) => *e == id,
        None => false,
    };
    // Renewal Date field (132 wide).
    let renew_label = match r.renewal {
        Some(sch) => fmt_date(sch.anchor),
        None => "Set date".into(),
    };
    let rid = id.clone();
    line = line.child(
        row()
            .key(format!("acct-{i}-renews"))
            .w(132.0)
            .h(28.0)
            .px(8.0)
            .radius(space::RADIUS_CONTROL)
            .fill(ink.raised)
            .border(1.0, ink.hair)
            .items_center()
            .role("button")
            .label("Renewal Date")
            .gap(6.0)
            .child(hairline::label("▦", ty::MICRO, ink.muted))
            .child(hairline::label(
                renew_label,
                if r.renewal.is_some() { ty::FIGURE } else { ty::SMALL },
                if r.renewal.is_some() { ink.ink } else { ink.muted },
            ))
            .on_press(move |s: &mut State| {
                let current = s
                    .rows
                    .iter()
                    .find(|r| r.record.id.as_str() == rid)
                    .and_then(|r| r.renewal);
                let (text, rec) = match current {
                    Some(sch) => (sch.anchor.to_string(), sch.recurrence),
                    None => (String::new(), Recurrence::Monthly),
                };
                let picked = CivilDate::parse(&text).ok().and_then(date_value);
                let picker = match picked {
                    Some(v) => rune_headless::DatePickerState::new(Some(v)),
                    None => match date_value(crate::view::today()) {
                        Some(t) => rune_headless::DatePickerState::with_focus(None, t),
                        None => rune_headless::DatePickerState::new(None),
                    },
                };
                s.editing = Some(Editing::Renewal(rid.clone(), TextEdit::new(text), rec, picker));
            }),
    );
    // More menu: Rename, Hide or Show (not for an in-app Account), Remove (in-app Accounts only).
    let (mid, signed, hidden) = (id.clone(), r.record.source == AccountSource::SignedIn, r.record.hidden);
    let more_key = format!("acct-{i}-more");
    let anchor = more_key.clone();
    line = line.child(hairline::icon_button(&more_key, "⋯", "More", ink).on_press_tx(
        move |_: &mut State, tx: &mut Tx| {
            let mut menu = rune::PopupMenu::new().item(rune::PopupItem::new("rename", "Rename…"));
            if signed {
                menu = menu.separator().item(rune::PopupItem::new("remove", "Remove…"));
            } else {
                menu = menu.item(rune::PopupItem::new("hide", if hidden { "Show" } else { "Hide" }));
            }
            let id = mid.clone();
            tx.popup_menu(menu, anchor.clone(), move |s: &mut State, picked, _| match picked {
                Some("rename") => {
                    let label = s
                        .rows
                        .iter()
                        .find(|r| r.record.id.as_str() == id)
                        .map(|r| r.record.label.clone())
                        .unwrap_or_default();
                    s.editing = Some(Editing::Rename(id, TextEdit::new(label)));
                }
                Some("remove") => s.editing = Some(Editing::Remove(id)),
                Some("hide") => {
                    let aid = headroom_core::AccountId::new(id);
                    with_store(s, |st| {
                        st.set_hidden(&aid, !hidden).map(|()| None).map_err(|e| e.to_string())
                    });
                    crate::settings_changed();
                }
                _ => {}
            });
        },
    ));
    let line = if r.record.hidden {
        line.opacity(hairline::STALE)
    } else {
        line
    };
    let mut block = col().w_full().child(line);
    if editing_this {
        block = block.child(editor(s, i, ink));
    }
    block
}

fn fmt_date(d: CivilDate) -> String {
    const M: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{} {}, {}", M[usize::from(d.month() - 1)], d.day(), d.year())
}

fn editor(s: &State, i: usize, ink: &Ink) -> El {
    let base = row()
        .key(format!("acct-{i}-editor"))
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(space::ITEM)
        .items_center();
    match &s.editing {
        Some(Editing::Rename(_, edit)) => base
            .child(hairline::label("Name", ty::SMALL, ink.muted))
            .child(
                field(edit, "rename-field", 240.0, ink).on_edit(|s: &mut State| match &mut s.editing {
                    Some(Editing::Rename(_, e)) => e,
                    _ => unreachable!("the rename field shows only while renaming"),
                }),
            )
            .child(primary("rename-save", "Rename", ink).on_press(|s: &mut State| {
                if let Some(Editing::Rename(id, e)) = s.editing.take() {
                    let id = headroom_core::AccountId::new(id);
                    let label = e.text.trim().to_owned();
                    if label.is_empty() {
                        s.message = Some("A name cannot be empty.".into());
                        return;
                    }
                    with_store(s, |st| {
                        st.set_label(&id, &label).map(|()| None).map_err(|e| e.to_string())
                    });
                    crate::settings_changed();
                }
            }))
            .child(hairline::button_sm("edit-cancel", "Cancel", ink).on_press(|s: &mut State| s.editing = None)),
        Some(Editing::Renewal(_, edit, rec, picker)) => base.items_start().child(calendar(picker, ink)).child(
            col()
                .gap(space::ITEM)
                .child(
                    row()
                        .gap(space::ITEM)
                        .items_center()
                        .child(hairline::label("Renews", ty::SMALL, ink.muted))
                        .child(
                            field(edit, "renewal-field", 120.0, ink)
                                .placeholder("2026-12-19", ink.faint)
                                .on_edit(|s: &mut State| match &mut s.editing {
                                    Some(Editing::Renewal(_, e, _, _)) => e,
                                    _ => unreachable!("the date field shows only while editing a Renewal Date"),
                                }),
                        )
                        .child(segmented(
                            "renewal-repeat",
                            &[
                                (Recurrence::Monthly, "Monthly"),
                                (Recurrence::Yearly, "Yearly"),
                                (Recurrence::Once, "Once"),
                            ],
                            *rec,
                            ink,
                            |s, v| {
                                if let Some(Editing::Renewal(_, _, r, _)) = &mut s.editing {
                                    *r = v;
                                }
                            },
                        )),
                )
                .child(
                    row()
                        .gap(space::ITEM)
                        .child(primary("renewal-save", "Save", ink).on_press(|s: &mut State| {
                            if let Some(Editing::Renewal(id, e, rec, _)) = &s.editing {
                                let (id, text, rec) = (
                                    headroom_core::AccountId::new(id.clone()),
                                    e.text.trim().to_owned(),
                                    *rec,
                                );
                                match CivilDate::parse(&text) {
                                    Ok(date) => {
                                        s.editing = None;
                                        let r = RenewalDate {
                                            account_id: id,
                                            schedule: RenewalSchedule {
                                                anchor: date,
                                                recurrence: rec,
                                            },
                                        };
                                        with_store(s, |st| {
                                            st.set_renewal(&r).map(|()| None).map_err(|e| e.to_string())
                                        });
                                        crate::settings_changed();
                                    }
                                    Err(_) => {
                                        s.message = Some(format!("\"{text}\" is not a date; enter it as 2026-12-19."))
                                    }
                                }
                            }
                        }))
                        .child(
                            hairline::button_sm("renewal-clear", "Clear", ink).on_press(|s: &mut State| {
                                if let Some(Editing::Renewal(id, _, _, _)) = s.editing.take() {
                                    let id = headroom_core::AccountId::new(id);
                                    with_store(s, |st| st.clear_renewal(&id).map(|()| None).map_err(|e| e.to_string()));
                                    crate::settings_changed();
                                }
                            }),
                        )
                        .child(
                            hairline::button_sm("edit-cancel", "Cancel", ink)
                                .on_press(|s: &mut State| s.editing = None),
                        ),
                ),
        ),
        Some(Editing::Remove(id)) => {
            let name = s
                .rows
                .iter()
                .find(|r| r.record.id.as_str() == id)
                .map(|r| format!("{} · {}", r.record.provider.name(), r.record.label))
                .unwrap_or_else(|| id.clone());
            col()
                .key(format!("acct-{i}-confirm"))
                .w_full()
                .px(12.0)
                .py(10.0)
                .gap(space::ITEM)
                .fill(ink.btn)
                .child(hairline::label(
                    format!("Remove {name}? Headroom deletes its saved login from the keychain."),
                    ty::BODY,
                    ink.ink,
                ))
                .child(
                    row()
                        .w_full()
                        .gap(space::ITEM)
                        .child(row().grow(1.0))
                        .child(
                            hairline::button_sm("remove-cancel", "Cancel", ink)
                                .on_press(|s: &mut State| s.editing = None),
                        )
                        .child(primary("remove-confirm", "Remove", ink).on_press(|s: &mut State| {
                            if let Some(Editing::Remove(id)) = s.editing.take() {
                                remove(s, &id);
                            }
                        })),
                )
        }
        None => base,
    }
}

/// Removes an in-app (signed-in) Account: its keychain entry first, then the stored Account. Runs
/// off the UI thread (a keychain prompt must not freeze the windows) and keeps the store lock only
/// for the row delete. The delete goes through the token refresher, so a refresh in flight cannot
/// write the entry back.
fn remove(s: &mut State, id: &str) {
    let record = s.rows.iter().map(|r| &r.record).find(|r| r.id.as_str() == id);
    let Some(account) = record.and_then(headroom_core::token_refresh::SignedInAccount::new) else {
        s.message = Some(format!(
            "{id} not removed: only Accounts signed in inside Headroom can be removed."
        ));
        return;
    };
    s.message = Some(format!("Removing {id}…"));
    std::thread::spawn(move || {
        let id = account.id().clone();
        let deleted = headroom::signed_in::refresher().forget(&account, &headroom::keychain::system_store());
        let message = match deleted {
            Ok(()) => {
                let removed = match lock(&ctx().store).as_ref() {
                    Some(st) => st.remove_account(&id).map_err(|e| e.to_string()),
                    None => Err("no state store".into()),
                };
                match removed {
                    Ok(()) => format!("Removed {id}; its saved login was deleted from the keychain."),
                    Err(e) => format!("{id}: the keychain entry was deleted, but the Account was not removed: {e}"),
                }
            }
            Err(e) => format!("{id} not removed: the keychain entry could not be deleted: {e}"),
        };
        refresh(Some(message));
        // Tray items are rebuilt there, and macOS creates trays on the main thread only.
        ctx().app.update(|_, _| crate::settings_changed());
    });
}

// ---------------------------------------------------------------- Add account sheet

/// Providers with an API-key sign-in.
const API_KEY: [headroom_core::ProviderId; 3] = [
    headroom_core::ProviderId::OpenRouter,
    headroom_core::ProviderId::Ollama,
    headroom_core::ProviderId::Zai,
];

fn add_sheet(s: &State, ink: &Ink) -> El {
    let heading = |t: &str| hairline::label(t.to_owned(), ty::NAME, ink.ink);
    // Found on this Mac: the Detected Accounts the last read saw.
    let mut found = col().w_full().gap(space::TIGHT);
    let detected: Vec<&Row> = s
        .rows
        .iter()
        .filter(|r| r.record.source == AccountSource::Detected)
        .collect();
    if detected.is_empty() {
        found = found.child(hairline::label(
            "No logins found on this computer.",
            ty::SMALL,
            ink.muted,
        ));
    }
    for (i, r) in detected.iter().enumerate() {
        found = found.child(
            row()
                .key(format!("found-{i}"))
                .w_full()
                .min_h(32.0)
                .gap(space::ITEM)
                .items_center()
                .child(hairline::monogram(r.record.provider.name(), ink))
                .child(
                    col()
                        .grow(1.0)
                        .child(hairline::label(
                            format!("{} · {}", r.record.provider.name(), r.record.label),
                            ty::BODY,
                            ink.ink,
                        ))
                        .child(hairline::label(
                            "read only, Headroom never refreshes it",
                            ty::SMALL,
                            ink.muted,
                        )),
                )
                .child(hairline::label(
                    if r.record.hidden { "Hidden" } else { "Added" },
                    ty::SMALL,
                    ink.muted,
                )),
        );
    }
    // Sign in: a 3-column grid of Providers.
    let mut grid = col().w_full().gap(space::ITEM);
    let mut line = row().w_full().gap(space::ITEM);
    let providers: Vec<headroom_core::ProviderId> = PROVIDERS
        .iter()
        .copied()
        .chain(crate::device_sign_in::ITEMS.iter().map(|(_, p)| *p))
        .filter(|p| {
            crate::SIGN_IN.contains(p)
                || API_KEY.contains(p)
                || *p == headroom_core::ProviderId::Devin
                || crate::device_sign_in::ITEMS.iter().any(|(_, q)| q == p)
        })
        .collect();
    for (i, p) in providers.iter().copied().enumerate() {
        if i > 0 && i % 3 == 0 {
            grid = grid.child(std::mem::replace(&mut line, row().w_full().gap(space::ITEM)));
        }
        line = line.child(
            row()
                .key(format!("signin-{}", p.key()))
                .w((WIDTH - 64.0 - 2.0 * space::ITEM) / 3.0)
                .h(32.0)
                .px(10.0)
                .gap(space::ITEM)
                .radius(space::RADIUS_CONTROL)
                .fill(ink.btn)
                .hover_fill(ink.btn_h)
                .items_center()
                .role("button")
                .label(format!("Sign in to {}", p.name()))
                .child(hairline::monogram(p.name(), ink))
                .child(hairline::label(p.name(), ty::BODY, ink.ink))
                .on_press(move |s: &mut State| {
                    if API_KEY.contains(&p) {
                        s.api_key = Some((p, TextEdit::new("")));
                    } else {
                        s.message = Some(format!("{}: finish signing in in your browser…", p.name()));
                        crate::sign_in(p);
                    }
                }),
        );
    }
    grid = grid.child(line);
    if let Some((p, edit)) = &s.api_key {
        grid = grid.child(
            row()
                .w_full()
                .gap(space::ITEM)
                .items_center()
                .child(hairline::label(format!("{} API key", p.name()), ty::SMALL, ink.muted))
                .child(field(edit, "api-key-field", 240.0, ink).secure().on_edit(
                    |s: &mut State| match &mut s.api_key {
                        Some((_, e)) => e,
                        None => unreachable!("the key field shows only while a Provider is chosen"),
                    },
                ))
                .child(primary("api-key-add", "Add", ink).on_press(|s: &mut State| {
                    if let Some((p, e)) = s.api_key.take() {
                        s.message = Some(format!("{}: checking the key…", p.name()));
                        crate::sign_in_api_key(p, headroom_core::Secret::new(e.text.clone()));
                    }
                })),
        );
    }
    // Proxy Hub.
    let mut hub = col()
        .w_full()
        .gap(space::ITEM)
        .child(
            row()
                .gap(space::ITEM)
                .items_center()
                .child(hairline::label("URL", ty::SMALL, ink.muted).w(110.0))
                .child(field(&s.hub_url, "hub-url", 280.0, ink).on_edit(|s: &mut State| &mut s.hub_url)),
        )
        .child(
            row()
                .gap(space::ITEM)
                .items_center()
                .child(hairline::label("Management key", ty::SMALL, ink.muted).w(110.0))
                .child(
                    field(&s.hub_key, "hub-key", 280.0, ink)
                        .secure()
                        .on_edit(|s: &mut State| &mut s.hub_key),
                )
                .child(hairline::button_sm("hub-connect", "Connect", ink).on_press(connect_hub)),
        );
    if let Some(st) = &s.hub_status {
        hub = hub.child(hairline::label(st.clone(), ty::SMALL, ink.muted).key("hub-status"));
    }
    col()
        .w_full()
        .gap(space::INSET)
        .child(
            row()
                .w_full()
                .items_center()
                .child(hairline::label("Add account", rune::tok::TextStyle::new(15.0, 600.0), ink.ink).grow(1.0))
                .child(primary("sheet-done", "Done", ink).on_press(|s: &mut State| {
                    s.sheet = false;
                    s.api_key = None;
                    s.message = None;
                    s.sign_in = None;
                    reload(s);
                })),
        )
        .child(heading("Found on this Mac"))
        .child(found)
        .child(hairline::hairline("sheet-line-1", ink))
        .child(heading("Sign in"))
        .children(s.sign_in.as_ref().map(|line| sign_in_box(line, ink)))
        .child(grid)
        .child(hairline::hairline("sheet-line-2", ink))
        .child(heading("Proxy Hub"))
        .child(hairline::label(
            "Loopback addresses only; the key goes to the keychain.",
            ty::SMALL,
            ink.muted,
        ))
        .child(hub)
}

fn connect_hub(s: &mut State) {
    let url = s.hub_url.text.trim().to_owned();
    let key = headroom_core::Secret::new(s.hub_key.text.clone());
    s.hub_key = TextEdit::new("");
    s.hub_status = Some(format!("Connecting to {url}…"));
    // The hub request and the keychain write run on a worker, off the UI thread and without the
    // store lock; only the save takes it.
    std::thread::spawn(move || {
        use headroom_core::proxy_hub::{self, ConnectError};
        let result = proxy_hub::connect_then(
            &url,
            &key,
            &headroom_providers::DirectTransport::new(),
            &headroom::keychain::system_store(),
            |hub, listed| match lock(&ctx().store).as_ref() {
                Some(store) => proxy_hub::save(store, hub, listed),
                None => Err(ConnectError::Store("no state store".into())),
            },
        );
        let status = match result {
            Ok(listed) => {
                crate::settings_changed();
                format!("Connected: {} Accounts", listed.len())
            }
            Err(e) => format!("Couldn't connect: {e}"),
        };
        if let Some(h) = lock(&WINDOW).as_ref() {
            h.update(move |s, _| s.hub_status = Some(status));
        }
    });
}

// ---------------------------------------------------------------- Alerts

fn stepper(key: &str, value: u8, ink: &Ink, step: fn(&mut State, i64)) -> El {
    row()
        .key(key.to_owned())
        .h(28.0)
        .gap(2.0)
        .items_center()
        .child(hairline::button_sm(&format!("{key}-down"), "−", ink).on_press(move |s: &mut State| step(s, -5)))
        .child(
            text(format!("{value}%"))
                .font(ty::FIGURE)
                .color(ink.ink)
                .w(44.0)
                .align(rune::Align::Center),
        )
        .child(hairline::button_sm(&format!("{key}-up"), "+", ink).on_press(move |s: &mut State| step(s, 5)))
}

fn thresholds(s: &State) -> AlertThresholds {
    AlertThresholds::from_percents(&s.settings.thresholds).unwrap_or(AlertThresholds::DEFAULT)
}

fn set_thresholds(s: &mut State, warn: i64, critical: i64) {
    match AlertThresholds::new(warn, critical) {
        Some(t) => save_settings(s, |st| st.thresholds = t.percents()),
        None => s.message = Some("Warn at stays below Critical at, both between 1% and 100%.".into()),
    }
}

fn alerts_tab(s: &State, ink: &Ink) -> El {
    let t = thresholds(s);
    let lead = s.settings.renewal_lead_days;
    // The scale under the steppers shows the bands.
    let w = WIDTH - 64.0;
    let scale = row()
        .key("bands")
        .w(w)
        .h(6.0)
        .child(row().w(w * f32::from(t.warn()) / 100.0).h(6.0).fill(ink.fill))
        .child(
            row()
                .w(w * f32::from(t.critical() - t.warn()) / 100.0)
                .h(6.0)
                .fill(ink.warn),
        )
        .child(row().grow(1.0).h(6.0).fill(ink.crit));
    col()
        .w_full()
        .child(setting_row(
            "warn",
            "Warn at",
            None,
            stepper("warn-at", t.warn(), ink, |s, d| {
                let t = thresholds(s);
                set_thresholds(s, i64::from(t.warn()) + d, i64::from(t.critical()))
            }),
            ink,
        ))
        .child(setting_row(
            "critical",
            "Critical at",
            None,
            stepper("critical-at", t.critical(), ink, |s, d| {
                let t = thresholds(s);
                set_thresholds(s, i64::from(t.warn()), i64::from(t.critical()) + d)
            }),
            ink,
        ))
        .child(col().py(10.0).child(scale))
        .child(setting_row(
            "lead",
            "Remind me before a renewal",
            Some("A reminder also comes on the day."),
            segmented(
                "lead-days",
                &[(0u16, "Off"), (1, "1 day"), (3, "3 days"), (7, "7 days")],
                lead,
                ink,
                |s, v| match lead_days(i64::from(v)) {
                    Some(d) => save_settings(s, |st| st.renewal_lead_days = d),
                    None => s.message = Some(format!("{v} is not a lead time")),
                },
            ),
            ink,
        ))
}

// ---------------------------------------------------------------- General

fn general_tab(s: &State, ink: &Ink) -> El {
    let secs = s.settings.refresh_interval.secs();
    let launch = s.settings.launch_at_login;
    col()
        .w_full()
        .child(setting_row(
            "interval",
            "Refresh every",
            None,
            segmented(
                "refresh",
                &[
                    (60u32, "1 min"),
                    (120, "2 min"),
                    (300, "5 min"),
                    (900, "15 min"),
                    (1800, "30 min"),
                ],
                secs,
                ink,
                |s, v| match RefreshInterval::from_secs(v) {
                    Some(i) => save_settings(s, |st| st.refresh_interval = i),
                    None => s.message = Some(format!("{v} s is not a refresh interval")),
                },
            ),
            ink,
        ))
        .child(setting_row(
            "launch",
            "Launch at login",
            Some(&s.login_item),
            switch("launch-switch", launch, ink).on_press(|s: &mut State| {
                let on = !s.settings.launch_at_login;
                match rune::set_login_item(on) {
                    Ok(status) => {
                        s.login_item = format!("{status:?}");
                        save_settings(s, |st| st.launch_at_login = on);
                    }
                    Err(e) => s.message = Some(format!("Launch at login not changed: {e}")),
                }
            }),
            ink,
        ))
        .child(setting_row(
            "tray-mode",
            "Menu bar",
            Some("Applies at once."),
            segmented(
                "tray",
                &[
                    (TrayMode::TightestLimit, "Tightest limit"),
                    (TrayMode::PinnedProviders, "Pinned providers"),
                ],
                s.settings.tray_mode,
                ink,
                |s, v| save_settings(s, |st| st.tray_mode = v),
            ),
            ink,
        ))
        .child(pinned_row(s, ink))
        .child(setting_row(
            "appearance",
            "Appearance",
            None,
            segmented(
                "appearance",
                &[
                    (Appearance::System, "System"),
                    (Appearance::Light, "Light"),
                    (Appearance::Dark, "Dark"),
                ],
                s.settings.appearance,
                ink,
                |s, v| save_settings(s, |st| st.appearance = v),
            ),
            ink,
        ))
}

/// The pinned Providers now: the chosen ones, else the first 2 added (as the tray shows them).
fn pinned_now(s: &State) -> Vec<ProviderId> {
    s.settings.pinned.resolve(&s.added)
}

/// "Pinned": a chip per Provider with an Account; pinned chips in `sel` with a `fill` edge.
fn pinned_row(s: &State, ink: &Ink) -> El {
    let pinned = pinned_now(s);
    let mut providers: Vec<ProviderId> = Vec::new();
    for p in pinned.iter().copied().chain(s.rows.iter().map(|r| r.record.provider)) {
        if !providers.contains(&p) {
            providers.push(p);
        }
    }
    let mut chips = row().gap(6.0).wrap();
    for p in providers {
        let on = pinned.contains(&p);
        let chip = row()
            .key(format!("pin-{}", p.key()))
            .h(26.0)
            .px(10.0)
            .gap(6.0)
            .radius(13.0)
            .items_center()
            .fill(if on { ink.sel } else { ink.btn })
            .role("checkbox")
            .checked(on)
            .label(p.name())
            .child(hairline::monogram(p.name(), ink))
            .child(hairline::label(p.name(), ty::SMALL, ink.ink))
            .on_press(move |s: &mut State| toggle_pin(s, p));
        chips = chips.child(if on { chip.border(1.0, ink.fill) } else { chip });
    }
    let on = s.settings.tray_mode == TrayMode::PinnedProviders;
    let r = setting_row("pinned", "Pinned", Some("Up to 3, shown in the menu bar."), chips, ink);
    if on { r } else { r.opacity(hairline::STALE) }
}

fn toggle_pin(s: &mut State, p: ProviderId) {
    let now = pinned_now(s);
    let current = match PinnedProviders::new(now) {
        Some(c) => c.toggle(p),
        None => PinnedProviders::new(vec![p]).ok_or(PinRefused::LastOne),
    };
    match current {
        Ok(next) => save_settings(s, |st| st.pinned = Pinned::Chosen(next)),
        Err(PinRefused::Full) => s.message = Some("Unpin one first.".into()),
        Err(PinRefused::LastOne) => s.message = Some("Keep at least one Provider pinned.".into()),
    }
}

/// A 34 × 20 switch.
fn switch(key: &str, on: bool, ink: &Ink) -> El {
    let knob = row().size(16.0, 16.0).radius(8.0).fill(ink.raised);
    let mut track = row()
        .key(key.to_owned())
        .size(34.0, 20.0)
        .padding(2.0)
        .radius(10.0)
        .fill(if on { ink.fill } else { ink.track })
        .role("switch")
        .label(if on { "On" } else { "Off" });
    if on {
        track = track.child(row().grow(1.0)).child(knob);
    } else {
        track = track.child(knob);
    }
    track
}

/// A Renewal Date's civil date as Rune's calendar value.
fn date_value(c: CivilDate) -> Option<rune_headless::DateValue> {
    rune_headless::DateValue::new(c.year(), c.month(), c.day())
}

/// Rune's DatePicker (rune-headless) drawn with the Hairline tokens: 7 columns, today in `sel`,
/// the picked day in `pri`. Picking a day writes it into the typed field.
fn calendar(picker: &rune_headless::DatePickerState, ink: &Ink) -> El {
    let ink = *ink;
    rune_headless::DatePicker::new(picker)
        .key("renewal-calendar")
        .label("Renewal Date")
        .first_day_of_week(rune_headless::Weekday::Monday)
        .on_edit(|s: &mut State| match &mut s.editing {
            Some(Editing::Renewal(_, _, _, p)) => p,
            _ => unreachable!("the calendar shows only while editing a Renewal Date"),
        })
        .on_select(|s: &mut State, v| {
            if let Some(Editing::Renewal(_, e, _, _)) = &mut s.editing {
                *e = TextEdit::new(format!("{:04}-{:02}-{:02}", v.year(), v.month(), v.day()));
            }
        })
        .root_container(col().w(7.0 * 30.0).gap(4.0))
        .render_heading(move |m| {
            const M: [&str; 12] = [
                "January",
                "February",
                "March",
                "April",
                "May",
                "June",
                "July",
                "August",
                "September",
                "October",
                "November",
                "December",
            ];
            hairline::label(format!("{} {}", M[usize::from(m.month - 1)], m.year), ty::NAME, ink.ink)
        })
        .render_nav(move |n| {
            let glyph = match n.action {
                rune_headless::CalendarNavAction::PrevYear => "«",
                rune_headless::CalendarNavAction::PrevMonth => "‹",
                rune_headless::CalendarNavAction::NextMonth => "›",
                rune_headless::CalendarNavAction::NextYear => "»",
            };
            row()
                .size(22.0, 22.0)
                .radius(space::RADIUS_CONTROL)
                .center()
                .child(hairline::label(glyph, ty::BODY, ink.muted))
        })
        .render_weekday(move |w| {
            row().w(30.0).center().child(hairline::label(
                format!("{:?}", w.weekday).chars().take(2).collect::<String>(),
                ty::MICRO,
                ink.muted,
            ))
        })
        .render_day(move |d| {
            let (fill, color) = if d.selected {
                (ink.pri, ink.pri_ink)
            } else if d.today {
                (ink.sel, ink.fill_t)
            } else {
                (
                    rune::Color::TRANSPARENT,
                    if d.day.in_month { ink.ink } else { ink.faint },
                )
            };
            row()
                .size(30.0, 26.0)
                .radius(space::RADIUS_CONTROL)
                .center()
                .fill(fill)
                .child(text(d.day.date.day().to_string()).font(ty::FIGURE).color(color))
        })
        .build()
}

/// Moves Account row `from` to `to` and saves the order (the popup, Dashboard and tray order).
fn move_row(s: &mut State, from: usize, to: usize) {
    let row = s.rows.remove(from);
    s.rows.insert(to, row);
    let ids: Vec<headroom_core::AccountId> = s.rows.iter().map(|r| r.record.id.clone()).collect();
    with_store(s, |st| {
        st.set_account_order(&ids).map(|()| None).map_err(|e| e.to_string())
    });
    crate::settings_changed();
}

/// The drag grip on an Account row: dragging it moves the row; the new order is saved on release.
/// With keyboard focus, Up and Down move the row one place and focus follows it.
fn grip(i: usize, ink: &Ink) -> El {
    const ROW: f32 = 49.0;
    row()
        .key(format!("acct-{i}-grip"))
        .size(14.0, 28.0)
        .center()
        .radius(space::RADIUS_CONTROL)
        .role("button")
        .label("Reorder: drag, or press Up or Down")
        .focusable(true)
        .on_key(move |s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx| {
            let to = match ev.key {
                rune::Key::Up => i.checked_sub(1),
                rune::Key::Down => Some(i + 1).filter(|to| *to < s.rows.len()),
                _ => return false,
            };
            if let Some(to) = to {
                move_row(s, i, to);
                tx.focus(format!("acct-{to}-grip"), true);
            }
            true
        })
        .child(hairline::label("⠿", ty::BODY, ink.muted))
        .on_drag(move |s: &mut State, d: &mut rune::Drag, _tx: &mut Tx| {
            let last = s.rows.len().saturating_sub(1) as f32;
            let to = (i as f32 + (d.dy / ROW).round()).clamp(0.0, last) as usize;
            match d.phase {
                rune::Phase::Down | rune::Phase::Move => s.drag = Some((i, to)),
                _ => {
                    s.drag = None;
                    if !d.cancelled() && to != i {
                        move_row(s, i, to);
                    }
                }
            }
        })
}

/// The running sign-in's line in the sheet: the device code to enter and where, or the browser
/// wait, or the outcome.
fn sign_in_box(line: &str, ink: &Ink) -> El {
    match Some(line) {
        None => row(),
        Some(line) => row()
            .key("sheet-sign-in")
            .w_full()
            .px(12.0)
            .py(10.0)
            .radius(8.0)
            .fill(ink.btn)
            .child(hairline::label(line.to_owned(), ty::BODY, ink.ink)),
    }
}

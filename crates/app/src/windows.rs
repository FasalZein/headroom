//! The popup, Dashboard and Settings windows: view functions, view settings (order, thresholds, appearance) and opening each window.

use super::*;

pub(super) fn view(s: &Popup, cx: &mut Cx<Popup>) -> El {
    let (dark, vibrancy) = appearance(cx.system_dark());
    hairline::focus_ring(cx, &hairline::Ink::of(dark));
    let listed = popup_listed(s);
    let model = popup_model(s, listed.as_ref());
    #[cfg(feature = "test-endpoints")]
    log_popup_for_tests(&model);
    let actions = view::Actions {
        refresh: || start_round(Trigger::RefreshNow),
        sign_in,
        dashboard: open_dashboard,
        // The Settings window is a separate ticket; until it lands the button closes the popup
        // and says so in the log.
        settings: open_settings,
        add_account: open_add_account,
        credit: CREDIT,
        escape: reset_spend::escape,
        flip: flip_display,
        account: account_action,
        provider: provider_action,
        tab: show_tab,
        copy_priority: share_priority,
        fix: |id| {
            let id = id.to_owned();
            ctx().app.update(move |s, _| at_account(s, id));
        },
        limit: limit_action,
        update: crate::updates::ACTIONS,
    };
    // The top line (sign-in progress, "Codex: added <name>", share outcome) under Privacy Mode: no
    // Account name or e-mail, also when it was written before the switch went on.
    let names: Vec<&str> = s
        .snapshot
        .iter()
        .flat_map(|snap| snap.accounts.iter().flat_map(|a| [a.label.as_str(), a.id.as_str()]))
        .collect();
    // Sign-in progress wins over a share's outcome (separate lines, one place).
    let top = s
        .sign_in
        .as_deref()
        .or(s.shares.line.as_deref())
        .map(|l| headroom::privacy::top_line(l, &names, model.prefs.privacy_mode));
    view::popup::<Popup>(
        &model,
        top.as_deref(),
        &hairline::Ink::of(dark),
        vibrancy,
        view::list_cap(),
        &actions,
        crate::updates::view().as_ref(),
    )
    .children(menu_layer(s, false, dark, cx.window_size()))
}

/// The in-window pop-up menu (Linux) of the popup (`dashboard` false) or the Dashboard.
fn menu_layer(s: &Popup, dashboard: bool, dark: bool, window: (f32, f32)) -> Option<El> {
    let (from_dashboard, req) = s.menu.as_ref()?;
    (*from_dashboard == dashboard)
        .then(|| hairline::fallback_menu(req, window, &hairline::Ink::of(dark), |s: &mut Popup| s.menu = None))
}

/// The popup's listed Snapshot: no hidden Account, in the user's order, a clicked notification's
/// Account first.
pub(super) fn popup_listed(s: &Popup) -> Option<Snapshot> {
    s.snapshot.as_ref().map(|snap| {
        let shown = in_user_order(view::without_hidden(snap, &s.hidden));
        match &s.focus {
            Some(id) => view::focused_first(shown, id),
            None => shown,
        }
    })
}

/// A notification click, after `open_popup` reset the tab: the popup shows All usage (the Account
/// need not be on Priority) with that Account first (spec: "opens the popup ... at the relevant
/// Account").
pub(super) fn at_account(s: &mut Popup, id: String) {
    s.focus = Some(id);
    s.tab = Some(headroom_core::display::DefaultTab::AllUsage);
}

/// Test builds: one log line whenever what the popup shows changes (tab, first Account, cards per
/// Provider, Needs attention count), for e2e scripts (Rune exposes no Accessibility tree here).
#[cfg(feature = "test-endpoints")]
fn log_popup_for_tests(m: &view::Model) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let first = m
        .sections
        .first()
        .and_then(|s| s.accounts.first())
        .map_or("-", |a| a.id.as_str());
    let cards: Vec<String> = m
        .sections
        .iter()
        .map(|s| format!("{}:{}", s.provider.key(), s.accounts.len()))
        .collect();
    let line = format!(
        "headroom: test popup tab={} first={first} cards={} notices={}",
        m.tab.key(),
        cards.join(","),
        m.priority.notices.len()
    );
    let mut last = lock(&LAST);
    if *last != line {
        eprintln!("{line}");
        *last = line;
    }
}

/// The Reset Credit panel's actions, in the popup and in the Dashboard drawer.
pub(super) const CREDIT: view::CreditActions = view::CreditActions {
    use_credit: reset_spend::use_credit,
    cancel: reset_spend::cancel,
    confirm: reset_spend::confirm,
    retry: reset_spend::retry,
    select: reset_spend::select,
    collapse: reset_spend::collapse,
};

/// The Dashboard window's view: the same model as the popup (no notification focus), plus metrics.
pub(super) fn dashboard_view(s: &Popup, cx: &mut Cx<Popup>) -> El {
    let (dark, _) = appearance(cx.system_dark());
    hairline::focus_ring(cx, &hairline::Ink::of(dark));
    let prefs = *lock(&PREFS);
    // The popup's model and presentation (Privacy Mode, hidden limits, Unify Accounts, decorated
    // spend panels, each merged card's credit owners), so every part of the window agrees.
    let listed = s
        .snapshot
        .as_ref()
        .map(|snap| in_user_order(view::without_hidden(snap, &s.hidden)));
    let (model, presented) = presented_model(s, listed.as_ref());
    let pinned = presented.as_ref().map_or_else(
        || s.pinned.iter().map(|p| p.as_str().to_owned()).collect(),
        |p| p.pinned.clone(),
    );
    let shown = presented.map(|p| p.shown);
    // A merged row's drawer: one Reset Credit panel per owning Account, under its own id, so Use
    // spends the owner's credit with the popup's spend state and rules.
    let proxies: Vec<(String, Vec<view::AccountView>)> = model
        .sections
        .iter()
        .flat_map(|sec| &sec.accounts)
        .filter(|a| !a.owners.is_empty())
        .map(|a| (a.id.clone(), a.owners.clone()))
        .collect();
    let input = dashboard::Input {
        model: &model,
        shown: shown.as_ref(),
        now: now(),
        today: view::today(),
        h24: headroom::clock::uses_24h(),
        history: &s.history,
        selected: s
            .dash_selected
            .as_ref()
            .and_then(|(a, w)| view::limit_index(&model, a, w).map(|i| (a.as_str(), i))),
        range: s.dash_range,
        prefs,
        pinned: &pinned,
        credit_owners: &proxies,
        width: cx.window_size().0,
        height: cx.window_size().1,
        in_window_menus: !rune::popup_menu_supported(),
        menu: s.dash_menu.as_ref(),
    };
    let actions = dashboard::Actions {
        refresh: || start_round(Trigger::RefreshNow),
        sign_in,
        select: |sel| {
            ctx().app.update(move |s, _| {
                s.dash_selected = sel;
            });
        },
        set_range: |r| ctx().app.update(move |s, _| s.dash_range = r),
        add_account: open_add_account,
        credit: CREDIT,
        escape: reset_spend::escape,
        flip: flip_display,
        account: account_action,
        provider: provider_action,
        limit: limit_action,
        menu: |m| ctx().app.update(move |s, _| s.dash_menu = m),
    };
    dashboard::window::<Popup>(&input, &hairline::Ink::of(dark), &actions).children(menu_layer(
        s,
        true,
        dark,
        cx.window_size(),
    ))
}

/// Test builds: renders the Dashboard offscreen (Rune `--snap`, no window, no tray) with the
/// mockup's Accounts (`dashboard::fixture`); `detail` opens the drawer on ChatGPT Weekly,
/// `flipped` shows exact reset times and amounts used, `privacy` turns Privacy Mode on, `unify`
/// unifies the Claude Accounts. scripts/snap-dashboard.sh runs it light and dark.
#[cfg(feature = "test-endpoints")]
pub(super) fn snap_dashboard(state: &str) {
    use headroom_core::display::{AmountDisplay, DisplayPrefs, ResetDisplay};
    let detail = state == "detail";
    let mut prefs = DisplayPrefs::default();
    match state {
        "flipped" => {
            prefs.reset = ResetDisplay::ExactTime;
            prefs.amount = AmountDisplay::Used;
        }
        "privacy" => prefs.privacy_mode = true,
        "unify" => {
            prefs.unify.set(ProviderId::Claude, true);
        }
        _ => {}
    }
    *lock(&PREFS) = prefs;
    rune::App::new(rune::AppSpec {
        fonts: &hairline::FONTS,
        ..rune::AppSpec::new("Headroom", dashboard::SIZE, init, dashboard_view)
    })
    .init(move || {
        let (snapshot, history) = dashboard::fixture::mockup(now());
        let mut s = init();
        s.broken_since = vec![("zai:work".to_owned(), UnixTime(now().0 - 3 * 3_600))];
        s.snapshot = Some(snapshot);
        s.history = history;
        s.dash_selected = detail.then(|| ("codex:personal".to_owned(), "codex:secondary".to_owned()));
        s
    })
    .tab_visits_controls(true)
    // The snap window is the Dashboard: its in-window menus (Linux, or a headless script) draw here.
    .on_popup_menu(|s: &mut Popup, req, _| s.menu = Some((true, req)))
    .run();
}

/// The open Dashboard window, cleared when it closes.
pub(super) static DASHBOARD: Mutex<Option<rune::WindowHandle>> = Mutex::new(None);

/// The popup's model: Unify Accounts merged (`dashboard::displayed`, as the Dashboard), each unified
/// card's credits per owning Account, and every spend panel decorated (owners under their own ids).
pub(super) fn popup_model(s: &Popup, listed: Option<&Snapshot>) -> view::Model {
    presented_model(s, listed).0
}

/// The popup's model (the Dashboard draws the same one) and what it presents of `listed`.
pub(super) fn presented_model(s: &Popup, listed: Option<&Snapshot>) -> (view::Model, Option<Presented>) {
    let prefs = *lock(&PREFS);
    let presented = listed.map(|snap| presented(s, snap, &prefs));
    let mut model = match &presented {
        Some(p) => {
            let mut model = model_of(s, Some(&p.shown), &p.pinned, &p.limit_prefs, &p.merged);
            view::attach_owners(&mut model, &p.visible, &prefs, now());
            if let Some(listed) = listed {
                attach_limit_targets(&mut model, listed, &p.shown);
            }
            model
        }
        None => {
            let pinned: Vec<String> = s.pinned.iter().map(|p| p.as_str().to_owned()).collect();
            model_of(s, None, &pinned, &lock(&LIMIT_PREFS).clone(), &[])
        }
    };
    reset_spend::decorate(&mut model);
    for sec in &mut model.sections {
        for a in sec.accounts.iter_mut().filter(|a| !a.owners.is_empty()) {
            let mut part = model_part(sec.provider, std::mem::take(&mut a.owners));
            reset_spend::decorate(&mut part);
            a.owners = part.sections.remove(0).accounts;
        }
    }
    (model, presented)
}

/// What the popup, the Dashboard and a share card present of the listed Snapshot (hidden Accounts
/// already left out): `visible` drops hidden limits, `shown` merges it under Unify Accounts, and
/// `pinned` / `limit_prefs` carry the members' pins onto their merged cards.
pub(super) struct Presented {
    /// The merged cards' ids in `shown` (`dashboard::merged_ids`).
    pub merged: Vec<String>,
    pub visible: Snapshot,
    pub shown: Snapshot,
    pub pinned: Vec<String>,
    pub limit_prefs: Vec<headroom_core::LimitPref>,
}

pub(super) fn presented(s: &Popup, listed: &Snapshot, prefs: &headroom_core::display::DisplayPrefs) -> Presented {
    let stored = lock(&LIMIT_PREFS).clone();
    let pinned: Vec<String> = s.pinned.iter().map(|p| p.as_str().to_owned()).collect();
    let visible = view::without_hidden_limits(listed, &stored);
    let shown = dashboard::displayed(&visible, prefs, &pinned, now());
    let (pinned, limit_prefs) = view::unified_prefs(&visible, &shown, &pinned, &stored);
    let merged = dashboard::merged_ids(&visible, &shown);
    Presented {
        merged,
        visible,
        shown,
        pinned,
        limit_prefs,
    }
}

/// A model holding only `accounts` (to decorate owner credit views with their spend state).
fn model_part(provider: ProviderId, accounts: Vec<view::AccountView>) -> view::Model {
    view::Model {
        header: view::Header::FirstFetch,
        sections: vec![view::Section { provider, accounts }],
        footer: String::new(),
        refreshing: false,
        interval_secs: 0,
        thresholds: headroom_core::AlertThresholds::DEFAULT,
        prefs: headroom_core::display::DisplayPrefs::default(),
        tab: headroom_core::display::DefaultTab::AllUsage,
        priority: view::Priority::default(),
    }
}

/// Opens the Dashboard (popup button, tray menu), or brings the open one to the front.
pub(super) fn open_dashboard() {
    let mut open = lock(&DASHBOARD);
    if let Some(h) = open.as_ref() {
        h.focus();
        return;
    }
    let spec = rune::SharedWindowSpec::new("dashboard", "Headroom", dashboard::SIZE, dashboard_view)
        .min_size(dashboard::MIN_SIZE)
        // A standard titled window (the app's popup uses none).
        .chrome(rune::Chrome {
            full_size_content: false,
            ..Default::default()
        })
        .on_close(|_, _| *lock(&DASHBOARD) = None);
    let h = ctx().app.open_shared_window(spec);
    h.focus();
    eprintln!("headroom: Dashboard opened");
    *open = Some(h);
    drop(open);
    start_round(Trigger::PopupOpen);
}

/// The popup's model for the shown Snapshot; the Dashboard draws the same one.
/// Pins or unpins an Account from the popup's account header menu, then redraws the tray title.
/// A 4th pin is refused with a line at the top of the popup.
pub(super) fn pin_account(id: &str, on: bool) {
    let result = lock(&ctx().store)
        .as_ref()
        .map(|store| store.set_pinned(&AccountId::new(id), on));
    match result {
        Some(Ok(Ok(()))) => settings_changed(),
        Some(Ok(Err(headroom_core::PinRefused::Full))) => ctx().app.update(|s, _| {
            s.sign_in = Some(format!(
                "Unpin one first: {} accounts are pinned.",
                headroom_core::MAX_PINNED
            ))
        }),
        Some(Err(e)) => eprintln!("headroom: pin {id}: {e}"),
        None => eprintln!("headroom: pin {id}: no state store"),
    }
}

pub(super) fn model_of(
    s: &Popup,
    shown: Option<&Snapshot>,
    pinned: &[String],
    limit_prefs: &[headroom_core::LimitPref],
    merged: &[String],
) -> view::Model {
    let retry_at = |id: &str| s.retry_at.iter().find(|(a, _)| a == id).map(|(_, t)| *t);
    let broken_since = |id: &str| s.broken_since.iter().find(|(a, _)| a == id).map(|(_, t)| *t);
    // Provider sections in the order of their first Account in the user's order, then the rest.
    let mut order: Vec<ProviderId> = Vec::new();
    for p in shown
        .iter()
        .flat_map(|snap| snap.accounts.iter().map(|a| a.provider))
        .chain(PROVIDERS)
    {
        if !order.contains(&p) {
            order.push(p);
        }
    }
    // A failed Account shows its last reading: under Privacy Mode its provider text is cleared of
    // every raw name too (the shown Snapshot already is; review C view/model.rs:336).
    let prefs = *lock(&PREFS);
    let last_ok: Vec<view::LastOk> = match (&s.snapshot, prefs.privacy_mode) {
        (Some(raw), true) => {
            let names = dashboard::private_names(raw);
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            s.last_ok
                .iter()
                .map(|l| view::LastOk {
                    report: dashboard::scrub_report(&l.report, &names),
                    ..l.clone()
                })
                .collect()
        }
        _ => s.last_ok.clone(),
    };
    let mut model = view::model(&view::Input {
        snapshot: shown,
        last_ok: &last_ok,
        retry_at: &retry_at,
        broken_since: &broken_since,
        reading: s.reading > 0,
        interval_secs: s.interval.as_secs(),
        order: &order,
        now: now(),
        h24: headroom::clock::uses_24h(),
        sign_in: &SIGN_IN,
        thresholds: *lock(&THRESHOLDS),
        prefs,
        pinned,
        limit_prefs,
        use_it_or_lose_it: USE_IT_OR_LOSE_IT.load(std::sync::atomic::Ordering::Relaxed),
        merged,
    });
    if let Some(tab) = s.tab {
        model.tab = tab;
    }
    for a in model.sections.iter_mut().flat_map(|sec| sec.accounts.iter_mut()) {
        a.pinned = pinned.contains(&a.id);
    }
    model
}

/// Settings > Alerts > Use it or lose it: also turns on Priority's section of that name (spec: "off
/// unless its setting is on"). Read at launch and after each change.
pub(super) static USE_IT_OR_LOSE_IT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The user's Account order (Settings drag; state store), read at launch and after each change.
pub(super) static ACCOUNT_ORDER: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The user's warn and critical thresholds (Settings → Alerts), read at launch and after each change.
pub(super) static THRESHOLDS: Mutex<headroom_core::AlertThresholds> =
    Mutex::new(headroom_core::AlertThresholds::DEFAULT);

/// The display preferences (reset/amount formats, Privacy Mode, Default Tab, Unify), read at
/// launch and after each change.
pub(crate) static PREFS: Mutex<headroom_core::display::DisplayPrefs> =
    Mutex::new(headroom_core::display::DisplayPrefs {
        reset: headroom_core::display::ResetDisplay::Countdown,
        amount: headroom_core::display::AmountDisplay::Left,
        default_tab: headroom_core::display::DefaultTab::Priority,
        privacy_mode: false,
        unify: headroom_core::display::Unify {
            claude: false,
            codex: false,
        },
    });

/// A click on a reset time or an amount (popup, Dashboard), the Privacy Mode switch: saves the
/// toggled preference, then redraws every row on both tabs.
pub(crate) fn flip_display(t: headroom::interact::Toggle) {
    let saved = lock(&ctx().store)
        .as_ref()
        .map(|store| headroom::interact::toggle_saved(store, t));
    match saved {
        Some(Ok(p)) => {
            *lock(&PREFS) = p;
            eprintln!(
                "headroom: display {t:?} -> reset {} amount {} privacy {}",
                p.reset.key(),
                p.amount.key(),
                p.privacy_mode
            );
            ctx().app.update(|_, _| {});
            // Settings is a window of its own: a switch flipped in the popup (Privacy Mode above
            // all) repaints it too and empties an open Rename (review chunk B closure P1
            // windows.rs:441).
            settings::redraw();
        }
        Some(Err(e)) => eprintln!("headroom: display {t:?}: {e}"),
        None => eprintln!("headroom: display {t:?}: no state store"),
    }
}

/// An account header menu pick (popup and Dashboard). Rename, Replace key and Remove (with its
/// confirm) open Settings > Accounts on that Account's row with the editor open; Sign in again
/// starts the Provider's sign-in at once.
pub(crate) fn account_action(id: &str, action: headroom::interact::AccountAction) {
    use headroom::interact::AccountAction as A;
    // No Account id in the log: a legacy id can be derived from the login e-mail.
    eprintln!("headroom: account menu: {action:?}");
    match action {
        A::Refresh => start_round(Trigger::RefreshNow),
        A::Pin(on) => pin_account(id, on),
        A::Hide => {
            let hidden = lock(&ctx().store)
                .as_ref()
                .map(|store| store.set_hidden(&AccountId::new(id), true));
            match hidden {
                Some(Ok(())) => settings_changed(),
                Some(Err(e)) => eprintln!("headroom: hide {id}: {e}"),
                None => eprintln!("headroom: hide {id}: no state store"),
            }
        }
        A::Rename => open_account_edit(id, settings::AccountEdit::Rename),
        A::Remove => open_account_edit(id, settings::AccountEdit::Remove),
        A::ReplaceKey => open_account_edit(id, settings::AccountEdit::ReplaceKey),
        A::SignInAgain => match id.split_once(':').and_then(|(key, _)| ProviderId::from_key(key)) {
            Some(p) => sign_in(p),
            None => eprintln!("headroom: account menu: sign in again: no Provider in the Account id"),
        },
        A::ShareScreenshot => share_account(id),
    }
}

/// The popup's segmented control: shows the tab until the popup closes (the Default Tab setting
/// picks the tab it opens on).
pub(crate) fn show_tab(tab: headroom_core::display::DefaultTab) {
    eprintln!("headroom: tab {}", tab.key());
    ctx().app.update(move |s, _| s.tab = Some(tab));
}

/// Limits pinned to Priority or hidden (state store), read at launch and after each change.
pub(crate) static LIMIT_PREFS: Mutex<Vec<headroom_core::LimitPref>> = Mutex::new(Vec::new());

/// A limit menu pick (popup, Dashboard): stores the choice, then redraws. On a merged card (Unify
/// Accounts) it acts on every member Account's copy of the limit (OpenUsage "Pin and Hide on a
/// unified row act on every account's copy"): the merged card is no stored Account.
pub(crate) fn limit_action(accounts: &[String], window: &str, action: headroom::interact::LimitAction) {
    eprintln!("headroom: limit menu {window} {action:?}");
    // The targets were fixed when the row was drawn (a merged card's members then).
    if accounts.is_empty() {
        return eprintln!("headroom: limit menu: no stored Account to change");
    }
    save_limit_action(accounts, window, action);
    ctx().app.update(|_, _| {});
}

/// Fixes on each limit row of a merged card (All usage and Priority) the member Accounts of
/// `listed` reporting that window: a pick writes to exactly these, whatever reads land before it
/// (review C windows.rs:503).
/// Merged cards are told by the presentation (`dashboard::merged_ids`), never by an id's text.
pub(super) fn attach_limit_targets(model: &mut view::Model, listed: &Snapshot, shown: &Snapshot) {
    let merged = dashboard::merged_ids(listed, shown);
    let merged_provider = |id: &str| {
        merged
            .iter()
            .any(|m| m == id)
            .then(|| shown.accounts.iter().find(|a| a.id == id).map(|a| a.provider))
            .flatten()
    };
    let targets = |provider: ProviderId, window: &str| -> Vec<String> {
        view::unified_members(listed, shown, provider)
            .into_iter()
            .filter(|m| {
                listed.accounts.iter().any(|a| {
                    a.id == *m
                        && matches!(&a.status, headroom_core::AccountStatus::Ok(r) if r.windows.iter().any(|w| w.id == window))
                })
            })
            .collect()
    };
    for sec in &mut model.sections {
        for a in &mut sec.accounts {
            if let Some(p) = merged_provider(&a.id) {
                for l in &mut a.limits {
                    l.targets = Some(targets(p, &l.window_id));
                }
            }
        }
    }
    let pri = &mut model.priority;
    for r in pri
        .sections
        .iter_mut()
        .flat_map(|s| s.rows.iter_mut())
        .chain(pri.used_up.iter_mut())
    {
        if let Some(p) = merged_provider(&r.account_id) {
            r.limit.targets = Some(targets(p, &r.limit.window_id));
        }
    }
}

/// Stores `action` on the limit `window` of each Account in `accounts` (no redraw).
fn save_limit_action(accounts: &[String], window: &str, action: headroom::interact::LimitAction) {
    let saved = lock(&ctx().store).as_ref().map(|store| {
        for account in accounts {
            let (_, hidden) = view::limit_pref(&lock(&LIMIT_PREFS), account, window);
            let (pinned, hidden) = headroom::interact::limit_after(hidden, action);
            store.set_limit_pref(&AccountId::new(account.as_str()), window, pinned, hidden)?;
        }
        store.limit_prefs()
    });
    match saved {
        Some(Ok(p)) => *lock(&LIMIT_PREFS) = p,
        Some(Err(e)) => eprintln!("headroom: limit {window}: {e}"),
        None => eprintln!("headroom: limit {window}: no state store"),
    }
}

/// Share screenshot: renders the Account's card (popup model, e-mails stripped) offscreen on a
/// worker and copies the PNG to the clipboard; the outcome shows at the top of the popup.
pub(crate) fn share_account(id: &str) {
    let id = id.to_owned();
    ctx().app.update(move |s, _| {
        let shown = s
            .snapshot
            .as_ref()
            .map(|snap| in_user_order(view::without_hidden(snap, &s.hidden)));
        let model = popup_model(s, shown.as_ref());
        let found = model.sections.iter().find_map(|sec| {
            sec.accounts
                .iter()
                .find(|a| a.id == id)
                .map(|a| (sec.provider, a.clone()))
        });
        let Some((provider, account)) = found else {
            eprintln!("headroom: share {id}: not shown");
            return;
        };
        let card = crate::share::Card {
            body: crate::share::Body::Account {
                provider,
                account: crate::share::card_account(&account),
            },
            dark: false,
        };
        copy_card(
            card,
            s.shares.begin(crate::share::Moment::now(lock(&PREFS).privacy_mode)),
        );
    });
}

/// The Priority footer's copy button: the Priority tab as a PNG on the clipboard (e-mails left out).
pub(crate) fn share_priority() {
    ctx().app.update(|s, _| {
        let shown = s
            .snapshot
            .as_ref()
            .map(|snap| in_user_order(view::without_hidden(snap, &s.hidden)));
        let model = popup_model(s, shown.as_ref());
        let generation = s.shares.begin(crate::share::Moment::now(lock(&PREFS).privacy_mode));
        copy_card(
            crate::share::Card {
                body: crate::share::Body::Priority(crate::share::card_priority(&model.priority)),
                dark: false,
            },
            generation,
        );
    });
}

/// Renders share request `generation` on a worker; the UI thread copies it unless a newer request
/// came (share::deliver) and shows the outcome at the top of the popup.
fn copy_card(card: crate::share::Card, generation: u64) {
    std::thread::spawn(move || {
        let rendered = crate::share::render(card);
        ctx().app.update(move |s, tx| {
            crate::share::deliver(
                s,
                tx,
                |s: &mut Popup| &mut s.shares,
                generation,
                rendered,
                crate::share::Moment::now(lock(&PREFS).privacy_mode),
            )
        });
    });
}

/// Test builds: renders the snap fixture's first card through the share path to a PNG file.
#[cfg(feature = "test-endpoints")]
pub(crate) fn snap_share(path: &std::path::Path) {
    let t = now().0;
    let w = |id: &str, label: &str, pct: f64, ahead: i64| headroom_core::UsageWindow {
        id: id.into(),
        label: label.into(),
        percent_used: headroom_core::Percent::clamped(pct).expect("finite"),
        resets_at: Some(UnixTime(t + ahead)),
        duration_secs: Some(604_800),
    };
    let snap = Snapshot {
        taken_at: UnixTime(t),
        accounts: vec![headroom_core::AccountSnapshot {
            id: "claude:work".into(),
            provider: ProviderId::Claude,
            source: headroom_core::AccountSource::Detected,
            label: "Work work@example.com".into(),
            status: headroom_core::AccountStatus::Ok(headroom_core::UsageReport {
                reset_credits: None,
                subscription: Some("Max 5x".into()),
                balances: Vec::new(),
                windows: vec![
                    w("five_hour", "Session", 91.0, 1_320),
                    w("seven_day", "Weekly", 58.0, 432_000),
                ],
            }),
        }],
    };
    let model = view::model(&view::Input {
        snapshot: Some(&snap),
        last_ok: &[],
        retry_at: &|_| None,
        broken_since: &|_| None,
        reading: false,
        interval_secs: 300,
        order: &[ProviderId::Claude],
        now: UnixTime(t),
        h24: true,
        sign_in: &SIGN_IN,
        thresholds: headroom_core::AlertThresholds::DEFAULT,
        prefs: headroom_core::display::DisplayPrefs::default(),
        pinned: &[],
        limit_prefs: &[],
        use_it_or_lose_it: false,
        merged: &[],
    });
    let account = model.sections[0].accounts[0].clone();
    let body = if std::env::var("HEADROOM_SNAP_SHARE_PRIORITY").is_ok() {
        crate::share::Body::Priority(crate::share::card_priority(&model.priority))
    } else {
        crate::share::Body::Account {
            provider: ProviderId::Claude,
            account: crate::share::card_account(&account),
        }
    };
    let card = crate::share::Card { body, dark: false };
    match crate::share::render(card) {
        Ok((w, h, rgba)) => match rune::render::write_png(path, w, h, &rgba) {
            Ok(()) => println!("share card {w}x{h} -> {}", path.display()),
            Err(e) => eprintln!("headroom: write {}: {e}", path.display()),
        },
        Err(e) => eprintln!("headroom: {e}"),
    }
}

/// A Provider header menu pick.
pub(crate) fn provider_action(provider: ProviderId, action: headroom::interact::ProviderAction) {
    use headroom::interact::ProviderAction as P;
    eprintln!("headroom: provider menu {} {action:?}", provider.key());
    match action {
        P::Refresh => start_round(Trigger::RefreshNow),
        P::ManageAccounts => open_settings(),
        P::Unify(on) => flip_display(headroom::interact::Toggle::Unify(provider, on)),
    }
}

/// The chosen appearance (settings): 0 System, 1 Light, 2 Dark.
pub(super) static APPEARANCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Reads the Account order and the appearance from the store into the statics the views read.
pub(super) fn load_view_settings(store: &Store) {
    match store.accounts() {
        Ok(a) => *lock(&ACCOUNT_ORDER) = a.into_iter().map(|a| a.id.to_string()).collect(),
        Err(e) => eprintln!("headroom: {e}"),
    }
    match store.display_prefs() {
        Ok(p) => *lock(&PREFS) = p,
        Err(e) => eprintln!("headroom: {e}"),
    }
    match store.limit_prefs() {
        Ok(p) => *lock(&LIMIT_PREFS) = p,
        Err(e) => eprintln!("headroom: {e}"),
    }
    match store.settings() {
        Ok(s) => {
            USE_IT_OR_LOSE_IT.store(s.notify_use_it_or_lose_it, std::sync::atomic::Ordering::Relaxed);
            *lock(&THRESHOLDS) = headroom_core::AlertThresholds::from_percents(&s.thresholds)
                .unwrap_or(headroom_core::AlertThresholds::DEFAULT);
            let v = match s.appearance {
                headroom_core::Appearance::System => 0,
                headroom_core::Appearance::Light => 1,
                headroom_core::Appearance::Dark => 2,
            };
            APPEARANCE.store(v, std::sync::atomic::Ordering::Relaxed);
            headroom::clock::set_format(s.time_format);
        }
        Err(e) => eprintln!("headroom: {e}"),
    }
}

/// The Snapshot's Accounts in the user's order; Accounts the order does not name keep theirs, last.
pub(super) fn in_user_order(mut snap: Snapshot) -> Snapshot {
    let order = lock(&ACCOUNT_ORDER);
    snap.accounts
        .sort_by_key(|a| order.iter().position(|id| *id == a.id).unwrap_or(usize::MAX));
    snap
}

/// Light or dark, and whether the popup sits over macOS vibrancy. Test-endpoint builds take
/// HEADROOM_APPEARANCE=light|dark (opaque, for screenshots of both modes on one machine).
pub(super) fn appearance(system_dark: bool) -> (bool, bool) {
    #[cfg(feature = "test-endpoints")]
    match std::env::var("HEADROOM_APPEARANCE").as_deref() {
        Ok("dark") => return (true, false),
        Ok("light") => return (false, false),
        _ => {}
    }
    let chosen = match APPEARANCE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => headroom_core::Appearance::Light,
        2 => headroom_core::Appearance::Dark,
        _ => headroom_core::Appearance::System,
    };
    let dark = chosen.is_dark(system_dark);
    // The popover material follows the system appearance: a forced other one draws opaque.
    (dark, cfg!(target_os = "macos") && dark == system_dark)
}

/// Test-endpoints builds: HEADROOM_TEST_KEEP_POPUP=1 keeps the popup open when it loses focus, so
/// an e2e run that clicks inside it survives other windows (or a locked screen) taking focus.
pub(super) fn keep_popup_open() -> bool {
    #[cfg(feature = "test-endpoints")]
    if std::env::var("HEADROOM_TEST_KEEP_POPUP").is_ok_and(|v| v == "1") {
        return true;
    }
    false
}

/// Opens the popup. `token`: the activation token the tray host forwarded with the click
/// (`ProvideXdgActivationToken`), so the window manager lets the popup take focus.
pub(super) fn open_popup(app: &AppHandle<Popup>, rect: Option<[i32; 4]>, scale: f32, token: Option<String>) {
    app.update(|s, _| {
        s.popup_focus = PopupFocus::Opened;
        s.tab = None;
    });
    match rect {
        Some(rect) => {
            let icon = place::Rect::from_xywh(rect);
            let displays: Vec<(place::Rect, f32)> = rune::displays()
                .iter()
                .map(|d| {
                    let r = place::Rect {
                        x: d.position.0,
                        y: d.position.1,
                        w: i32::try_from(d.size.0).unwrap_or(i32::MAX),
                        h: i32::try_from(d.size.1).unwrap_or(i32::MAX),
                    };
                    (r, d.scale as f32)
                })
                .collect();
            let bounds: Vec<place::Rect> = displays.iter().map(|(r, _)| *r).collect();
            let px = |points: f32, scale: f32| (points * scale).round() as i32;
            match place::display_of(icon, &bounds) {
                Some(display) => {
                    let scale = displays.iter().find(|(r, _)| *r == display).map_or(scale, |(_, s)| *s);
                    let p = place::near_icon(
                        icon,
                        display,
                        (px(POPUP_WIDTH, scale), px(POPUP_HEIGHT, scale)),
                        px(4.0, scale),
                    );
                    // Content-fit resizes keep the edge next to the icon fixed.
                    let anchor = match p.side {
                        place::Side::Below => ResizeAnchor::Top,
                        place::Side::Above => ResizeAnchor::Bottom,
                    };
                    app.update(move |_, tx| tx.set_resize_anchor(anchor));
                    eprintln!("headroom: popup {:?} of the tray icon on display {display:?}", p.side);
                    app.set_position(p.origin);
                }
                None => {
                    eprintln!(
                        "headroom: no display holds the tray icon ({} displays known)",
                        bounds.len()
                    );
                    app.set_position(place::below_icon(icon, px(POPUP_WIDTH, scale), px(4.0, scale)));
                }
            }
        }
        None => app.place(
            DisplayTarget::Primary,
            OverlayPlacement::Edge {
                edge: ScreenEdge::Top,
                margin: 8.0,
                align: Align::End,
                inset: 8.0,
            },
        ),
    }
    eprintln!(
        "headroom: popup opened, tray rect {rect:?}, activation token {}",
        if token.is_some() { "forwarded" } else { "none" }
    );
    match token {
        Some(token) => app.activate(token),
        None => {
            app.open();
            // No token: ask for focus too (X11 _NET_ACTIVE_WINDOW); a blur before focus keeps it open.
            app.focus();
        }
    }
    start_round(Trigger::PopupOpen);
}

/// Opens the Settings window (tray menu Settings…, the popup's Settings button).
pub(super) fn open_settings() {
    ctx().app.update(|_, tx| settings::open(tx, settings::Tab::Accounts));
}

/// Opens Settings > Accounts at Account `id` with `edit` open (account menu).
fn open_account_edit(id: &str, edit: settings::AccountEdit) {
    let id = id.to_owned();
    ctx().app.update(move |_, tx| settings::open_account(tx, id, edit));
}

/// Opens Settings with the Add account sheet (the no-accounts state's button).
pub(super) fn open_add_account() {
    ctx()
        .app
        .update(|_, tx| settings::open_with(tx, settings::Tab::Accounts, true));
}

/// Test builds: the popup offscreen (Rune `--snap <png>`) from a fixed Snapshot under display
/// preferences named by `state`: `default` (countdown, left), `flipped` (exact time, used),
/// `privacy` (Privacy Mode on). scripts/snap-popup.sh renders each beside the mockup.
#[cfg(feature = "test-endpoints")]
pub(crate) fn snap_popup(state: &str) {
    use headroom_core::display::{AmountDisplay, DisplayPrefs, ResetDisplay};
    let mut prefs = DisplayPrefs {
        default_tab: headroom_core::display::DefaultTab::AllUsage,
        ..DisplayPrefs::default()
    };
    match state {
        "priority" => prefs.default_tab = headroom_core::display::DefaultTab::Priority,
        "flipped" => {
            prefs.reset = ResetDisplay::ExactTime;
            prefs.amount = AmountDisplay::Used;
        }
        "privacy" => prefs.privacy_mode = true,
        "unify" => prefs.unify.claude = true,
        _ => {}
    }
    *lock(&PREFS) = prefs;
    fn snap_view(_: &(), cx: &mut Cx<()>) -> El {
        let (dark, _) = appearance(cx.system_dark());
        let ink = hairline::Ink::of(dark);
        hairline::focus_ring(cx, &ink);
        let t = now().0;
        let w = |id: &str, label: &str, pct: f64, ahead: i64, len: u64| headroom_core::UsageWindow {
            id: id.into(),
            label: label.into(),
            percent_used: headroom_core::Percent::clamped(pct).expect("finite"),
            resets_at: Some(UnixTime(t + ahead)),
            duration_secs: Some(len),
        };
        let acct = |id: &str, provider, label: &str, plan: &str, credits: Option<u32>, windows| {
            headroom_core::AccountSnapshot {
                id: id.into(),
                provider,
                source: headroom_core::AccountSource::Detected,
                label: label.into(),
                status: headroom_core::AccountStatus::Ok(headroom_core::UsageReport {
                    reset_credits: credits,
                    subscription: Some(plan.into()),
                    balances: Vec::new(),
                    windows,
                }),
            }
        };
        let snap = Snapshot {
            taken_at: UnixTime(t - 30),
            // The mockup's data (docs/design/mockups.html key 1), for a same-scale comparison.
            accounts: vec![
                acct(
                    "claude:personal",
                    ProviderId::Claude,
                    "Personal",
                    "Max 20x",
                    None,
                    vec![
                        w("five_hour", "Session", 62.0, 6_480, 18_000),
                        w("seven_day", "Weekly", 41.0, 259_200, 604_800),
                        w("seven_day_opus", "Fable weekly", 73.0, 259_200, 604_800),
                    ],
                ),
                acct(
                    "claude:work",
                    ProviderId::Claude,
                    "work@example.com",
                    "Max 5x",
                    Some(1),
                    vec![
                        w("five_hour", "Session", 91.0, 1_320, 18_000),
                        w("seven_day", "Weekly", 58.0, 432_000, 604_800),
                    ],
                ),
                acct(
                    "codex:me",
                    ProviderId::Codex,
                    "Personal",
                    "Plus",
                    Some(2),
                    vec![
                        w("primary", "5-hour", 34.0, 11_100, 18_000),
                        w("secondary", "Weekly", 88.0, 200_000, 604_800),
                        w("tertiary", "Monthly", 100.0, 900_000, 2_592_000),
                    ],
                ),
            ],
        };
        let prefs = *lock(&PREFS);
        let shown = dashboard::displayed(&snap, &prefs, &[], UnixTime(t));
        let merged = dashboard::merged_ids(&snap, &shown);
        let mut model = view::model(&view::Input {
            snapshot: Some(&shown),
            last_ok: &[],
            retry_at: &|_| None,
            broken_since: &|_| None,
            reading: false,
            interval_secs: 300,
            order: &[ProviderId::Claude, ProviderId::Codex],
            now: UnixTime(t),
            // "flipped" also shows the 12-hour clock: the widest reset text ("Thu 11:54am").
            h24: !matches!(std::env::var("HEADROOM_SNAP_POPUP").as_deref(), Ok("flipped")),
            sign_in: &SIGN_IN,
            thresholds: headroom_core::AlertThresholds::DEFAULT,
            prefs: *lock(&PREFS),
            pinned: &["claude:work".to_owned()],
            limit_prefs: &[],
            use_it_or_lose_it: false,
            merged: &merged,
        });
        view::attach_owners(&mut model, &snap, &prefs, UnixTime(t));
        let actions = view::Actions {
            refresh: || {},
            sign_in: |_| {},
            dashboard: || {},
            settings: || {},
            add_account: || {},
            credit: CREDIT,
            escape: |_| false,
            flip: |_| {},
            account: |_, _| {},
            provider: |_, _| {},
            tab: |_| {},
            copy_priority: || {},
            fix: |_| {},
            limit: |_, _, _| {},
            update: crate::updates::ACTIONS,
        };
        view::popup::<()>(&model, None, &ink, false, 700.0, &actions, None)
    }
    App::new(AppSpec {
        fonts: &hairline::FONTS,
        ..AppSpec::new("Headroom", (360.0, 900.0), || (), snap_view)
    })
    .run();
}

#[cfg(test)]
mod limit_target_tests {
    use super::*;
    use headroom_core::{
        AccountSnapshot, AccountSource, AccountStatus, Percent, ProviderError, UsageReport, UsageWindow,
    };

    const NOW: i64 = 1_800_000_000;

    fn acct(id: &str, ok: bool) -> AccountSnapshot {
        AccountSnapshot {
            id: id.into(),
            provider: ProviderId::Claude,
            source: AccountSource::Detected,
            label: id.into(),
            status: if ok {
                AccountStatus::Ok(UsageReport {
                    subscription: None,
                    balances: Vec::new(),
                    reset_credits: None,
                    windows: vec![UsageWindow {
                        id: "week".into(),
                        label: "Weekly".into(),
                        percent_used: Percent::clamped(40.0).expect("finite"),
                        resets_at: Some(UnixTime(NOW + 3600)),
                        duration_secs: Some(7 * 86_400),
                    }],
                })
            } else {
                AccountStatus::Failed(ProviderError::LoginBroken {
                    provider: ProviderId::Claude,
                    reason: "expired".into(),
                })
            },
        }
    }

    fn merged_week_targets(listed: &Snapshot) -> Vec<String> {
        let mut prefs = headroom_core::display::DisplayPrefs::default();
        prefs.unify.claude = true;
        let shown = dashboard::displayed(listed, &prefs, &[], UnixTime(NOW));
        let merged = dashboard::merged_ids(listed, &shown);
        let mut model = view::model(&view::Input {
            merged: &merged,
            snapshot: Some(&shown),
            last_ok: &[],
            retry_at: &|_| None,
            broken_since: &|_| None,
            reading: false,
            interval_secs: 300,
            order: &[ProviderId::Claude],
            now: UnixTime(NOW),
            h24: true,
            sign_in: &[],
            thresholds: headroom_core::AlertThresholds::DEFAULT,
            prefs,
            pinned: &[],
            limit_prefs: &[],
            use_it_or_lose_it: false,
        });
        attach_limit_targets(&mut model, listed, &shown);
        let card = model
            .sections
            .iter()
            .flat_map(|s| &s.accounts)
            .find(|a| a.id == "claude:unified")
            .expect("merged card");
        card.limits[0].pick_targets(&card.id)
    }

    // Requirement (review C windows.rs:503; upstream "Pin and Hide on a unified row act on every
    // account's copy"): a merged row's menu writes to the members it was drawn for: A+B while B
    // reads, A+C after a read swaps them, and never the merged card's own id.
    #[test]
    fn merged_rows_carry_the_members_they_were_drawn_for() {
        let snap = |b: bool, c: bool| Snapshot {
            taken_at: UnixTime(NOW),
            accounts: vec![acct("claude:a", true), acct("claude:b", b), acct("claude:c", c)],
        };
        assert_eq!(merged_week_targets(&snap(true, false)), ["claude:a", "claude:b"]);
        assert_eq!(merged_week_targets(&snap(false, true)), ["claude:a", "claude:c"]);
    }
}

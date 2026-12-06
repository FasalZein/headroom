//! The Dashboard's All limits table: one row per Usage Window with bar, pace, sparkline and refill.

use super::*;

pub(super) fn pace_color(pace: &str, ink: &Ink) -> rune::Color {
    if pace.ends_with("ahead") { ink.warn_t } else { ink.muted }
}

/// The shown Usage Window behind a table row, if its Account read.
pub(super) fn window_of<'a>(input: &'a Input, account: &str, window: &str) -> Option<&'a UsageWindow> {
    let a = input.shown?.accounts.iter().find(|a| a.id == account)?;
    match &a.status {
        AccountStatus::Ok(r) => r.windows.iter().find(|w| w.id == window),
        _ => None,
    }
}

/// A clickable figure: a click flips `t` for every row (popup and Dashboard), the tooltip shows
/// the other format after 400 ms.
pub(super) fn flips<S: 'static>(e: El, tip: Option<String>, t: Toggle, flip: fn(Toggle)) -> El {
    let e = match tip {
        Some(tip) => e.help(tip).help_delay(kit::TOOLTIP_DELAY_SECS),
        None => e,
    };
    e.role("button").on_press_tx(move |_: &mut S, _: &mut Tx| flip(t))
}

/// Attaches a right-click menu of `entries`; `run` gets the picked action. Without native
/// popup menus (Linux) the menu is drawn in the window (hairline::fallback_menu).
pub(super) fn with_menu<S: 'static, A: Copy + Send + Sync + 'static>(
    e: El,
    input: &Input,
    actions: &Actions,
    entries: Vec<Entry<A>>,
    run: impl Fn(A) + Clone + Send + Sync + 'static,
) -> El {
    let (in_window, open) = (input.in_window_menus, actions.menu);
    e.on_secondary_press(move |_: &mut S, at, tx| {
        eprintln!("headroom: dashboard menu open");
        let (entries, run) = (entries.clone(), run.clone());
        if in_window {
            // The Dashboard's shared window has no on_popup_menu hook: it draws the menu from its
            // own state, with the action captured now (review C windows.rs:318).
            let acts: Vec<(String, A)> = entries
                .iter()
                .filter_map(|e| match e {
                    Entry::Item { title, action } => Some((title.clone(), *action)),
                    Entry::Separator => None,
                })
                .collect();
            let items: Vec<String> = acts.iter().map(|(t, _)| t.clone()).collect();
            // Item titles are fixed words (no Account names): e2e-menus-linux reads them.
            eprintln!(
                "headroom: in-window menu open (dashboard true, {} entries: {})",
                acts.len(),
                items.join(" | ")
            );
            let pick = move |i: usize| {
                if let Some((_, a)) = acts.get(i) {
                    run(*a);
                }
            };
            open(Some(super::Menu {
                at: (at.x, at.y),
                items,
                pick: std::sync::Arc::new(pick),
            }));
            return;
        }
        let menu = interact::popup_menu(&entries);
        tx.popup_menu(menu, at, move |_: &mut S, picked, _| {
            if let Some(a) = interact::picked(&entries, picked) {
                run(a);
            }
        });
    })
}

/// The right-click menu of an Account's header and its limit rows (`limit`: the limit menu).
/// Every Account, merged or not, gets the popup's Account menu from the view model (a merged one:
/// Refresh and Share screenshot, docs/spec.md), or its limit menu on a limit row.
pub(super) fn attach_menu<S: 'static>(
    e: El,
    input: &Input,
    id: &str,
    _provider: ProviderId,
    limit: Option<&hairline::Limit>,
    actions: &Actions,
) -> El {
    let pinned = input.pinned.iter().any(|p| p == id);
    let (f, id_s) = (actions.account, id.to_owned());
    if let Some(l) = limit {
        // The popup's limit menu: pin the limit to Priority or hide it (state store limit_prefs);
        // on a merged row it acts on every member's copy (windows::limit_action).
        let (g, window, targets) = (actions.limit, l.window_id.clone(), l.pick_targets(id));
        return with_menu::<S, _>(e, input, actions, interact::limit_menu(l.pinned), move |a| {
            g(&targets, &window, a)
        });
    }
    // The popup's Account menu, from the same view model (one capability rule for both windows).
    let Some(menu) = input
        .model
        .sections
        .iter()
        .flat_map(|s| &s.accounts)
        .find(|a| a.id == id)
        .map(|a| interact::AccountMenu { pinned, ..a.menu })
    else {
        return e;
    };
    with_menu::<S, _>(e, input, actions, interact::account_menu(menu), move |a| f(&id_s, a))
}

pub(super) fn samples<'a>(input: &'a Input, account: &str, window: &str) -> &'a [history::Sample] {
    input
        .history
        .get(&(account.to_owned(), window.to_owned()))
        .map_or(&[], Vec::as_slice)
}

pub(super) fn sparkline(key: &str, peaks: &[Option<f64>], resets: &[usize], t: AlertThresholds, ink: &Ink) -> El {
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

pub(super) fn limit_el<S: 'static>(
    input: &Input,
    account: &str,
    i: usize,
    l: &hairline::Limit,
    ink: &Ink,
    actions: &Actions,
) -> El {
    let key = &row_key(account, i);
    let series = window_of(input, account, &l.window_id).map(|w| {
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
    // The model's texts (view::limit_of, display::row_text): also there for a failed read's last
    // values, which have no current window in `input.shown`.
    let pct = l.amount.clone().unwrap_or_else(|| "–".into());
    let (amount_tip, reset, reset_tip) = (l.amount_tip.clone(), l.reset.clone(), l.reset_tip.clone());
    let flip = actions.flip;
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
        .child({
            // The popup's bar tooltip: pace and where it lands at reset, after 400 ms.
            let bar = row().w(COL_BAR).child(hairline::usage_bar(key, l, ink));
            match l.pace_tip() {
                Some(t) => bar.help(t).help_delay(kit::TOOLTIP_DELAY_SECS),
                None => bar,
            }
        })
        .child(flips::<S>(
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
            amount_tip,
            Toggle::Amount,
            flip,
        ))
        .children((!input.narrow()).then(|| {
            label(
                l.pace.clone().unwrap_or_default(),
                ty::BODY,
                pace_color(l.pace.as_deref().unwrap_or(""), ink),
            )
            .key(format!("{key}-pace-words"))
            .w(COL_PACE)
            .pl(space::ROW_GAP)
            .single_line()
        }))
        .children((!input.narrow()).then_some(hist))
        .child(flips::<S>(
            label(reset.unwrap_or_default(), ty::FIGURE, ink.muted)
                .key(format!("{key}-reset"))
                .w(COL_REFILL)
                .align(Align::End)
                .single_line(),
            reset_tip,
            Toggle::Reset,
            flip,
        ));
    let r = if l.stale { r.opacity(hairline::STALE) } else { r };
    let r = if selected { r.fill(ink.sel) } else { r };
    // The press carries the row's window id, not its index: a read landing between the click and
    // the queued update can reorder rows (review P1 windows.rs:168).
    let (f, id, wid) = (actions.select, account.to_owned(), l.window_id.clone());
    let provider = input
        .shown
        .and_then(|s| s.accounts.iter().find(|a| a.id == account))
        .map(|a| a.provider);
    let r = match provider {
        Some(p) => attach_menu::<S>(r, input, account, p, Some(l), actions),
        None => r,
    };
    // Focusable: Tab and Enter reach it, and the drawer hands focus back to it on close.
    r.role("button")
        .focusable(true)
        .label(l.a11y_label())
        .on_press_tx(move |_: &mut S, _: &mut Tx| {
            f(if selected {
                None
            } else {
                Some((id.clone(), wid.clone()))
            })
        })
}

pub(super) fn account_el<S: 'static>(
    input: &Input,
    provider: ProviderId,
    a: &AccountView,
    ink: &Ink,
    actions: &Actions,
) -> El {
    let k = &a.id;
    let mut head = row()
        .key(format!("dash-acct-{k}"))
        .w_full()
        .h(34.0)
        .items_center()
        .gap(space::ITEM)
        .child({
            // The Provider's logo and name: the Provider menu (Refresh, Manage accounts…, Unify),
            // as on the popup's section header; the rest of the header is the Account's.
            let f = actions.provider;
            with_menu::<S, _>(
                row()
                    .key(format!("dash-acct-{k}-provider"))
                    .gap(space::ITEM)
                    .items_center()
                    .child(headroom::kit::provider_badge(provider, 14.0, ink.ink))
                    .child(label(provider.name(), ty::PROVIDER, ink.ink).single_line())
                    // Tab reaches it; Shift+F10 / the Menu key opens its menu (review C table.rs:35).
                    .focusable(true)
                    .label(format!("{} provider", provider.name())),
                input,
                actions,
                interact::provider_menu(provider, &input.prefs),
                move |a| f(provider, a),
            )
        })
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
                Some(ago) => format!("Login expired {ago}"),
                None => "Login expired".to_owned(),
            };
            head = head.child(
                row()
                    .key(format!("dash-acct-{k}-login"))
                    .pl(space::ITEM)
                    .gap(4.0)
                    .items_center()
                    .child(kit::glyph(UiIcon::Warning, 13.0, ink.crit_t))
                    .child(label(line, ty::BODY, ink.crit_t).single_line()),
            );
            if let Some(p) = *sign_in {
                let f = actions.sign_in;
                head = head.child(
                    kit::button(
                        &format!("dash-acct-{k}-sign-in"),
                        "Sign in",
                        ButtonKind::Default,
                        ButtonSize::Small,
                        Look::Rest,
                        ink,
                    )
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
    // A named keyboard target of its own (the shown, Privacy-masked name).
    let head = head
        .focusable(true)
        .label(format!("{} account {}", provider.name(), a.label));
    let head = attach_menu::<S>(head, input, k, provider, None, actions);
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
            label(view::NO_WINDOWS, ty::BODY, ink.muted)
                .key(format!("dash-acct-{k}-none"))
                .pl(22.0)
                .h(30.0),
        );
    }
    c
}

pub(super) fn column_head(range: Range, amount: headroom_core::display::AmountDisplay, narrow: bool, ink: &Ink) -> El {
    let h = |s: &str| label(s.to_owned(), ty::SMALL, ink.muted).single_line();
    row()
        .key("dash-cols")
        .w_full()
        .h(28.0)
        .items_center()
        .gap(space::ROW_GAP)
        .child(h("Limit").grow(1.0))
        .child(
            h(match amount {
                headroom_core::display::AmountDisplay::Used => "Used",
                headroom_core::display::AmountDisplay::Left => "Left",
            })
            .w(COL_BAR + COL_PCT + space::ROW_GAP),
        )
        .children((!narrow).then(|| h("Pace").w(COL_PACE).pl(space::ROW_GAP)))
        .children((!narrow).then(|| h(&format!("Last {}", range.name())).w(COL_HIST + 20.0).mr(-20.0)))
        .child(h("Refills").w(COL_REFILL).align(Align::End))
}

pub(super) fn skeleton_rows(ink: &Ink) -> El {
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
                ))),
        );
    }
    c
}

pub(super) fn table<S: 'static>(input: &Input, ink: &Ink, actions: &Actions) -> El {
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
            row()
                .w_full()
                .items_center()
                .pb(6.0)
                .child(
                    label("All limits", ty::PROVIDER, ink.ink)
                        .key("dash-all-limits")
                        .grow(1.0),
                )
                .child(row().w(1.0).h(10.0).fill(ink.ink.alpha(0.55)))
                .child(label("Even pace", ty::SMALL, ink.muted).pl(6.0).single_line()),
        )
        .child(column_head(input.range, input.prefs.amount, input.narrow(), ink))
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
                    .child(label(view::NO_ACCOUNTS, ty::SUMMARY, ink.ink))
                    .child(label(view::NO_ACCOUNTS_SUB, ty::BODY, ink.muted))
                    .child(row().pt(8.0).child(press::<S>(
                        view::add_account_button("dash-add-account", ink),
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

/// A Failed read keeps its last values (docs/design.md: "Rows below show the last values at 45%"):
/// the table row and the open drawer show them in the user's Amount Display (Left by default),
/// with the other format as the tooltip (review chunk C, dashboard/table.rs:162).
#[cfg(test)]
mod stale_tests {
    use headroom_core::{
        AccountSnapshot, AccountSource, AccountStatus, Percent, ProviderError, Snapshot, UnixTime, UsageReport,
        UsageWindow,
    };

    use super::*;

    struct S {
        model: crate::view::Model,
        snapshot: Snapshot,
        history: history::Index,
        selected: bool,
        width: f32,
        menu: Option<super::super::Menu>,
    }

    const NOW: i64 = 1_800_000_000;
    static SELECTED: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);
    static PICKS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    /// The menu tests share PICKS and OPENED: one at a time.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static OPENED: std::sync::Mutex<Option<Option<super::super::Menu>>> = std::sync::Mutex::new(None);

    /// Applies what the window asked of its menu state (the app's queued update).
    fn settle(rt: &mut rune::Runtime<S>) {
        rt.frame(0.0);
        if let Some(m) = OPENED.lock().expect("menu").take() {
            rt.update(move |s, _| s.menu = m);
        }
        rt.frame(0.0);
        rt.frame(0.0);
    }

    // Requirement (review C dashboard/table.rs:35; design.md "Focus … on every control"; spec "its
    // header menu offers Refresh and Share screenshot"): Tab reaches the Provider header and the
    // Account header, and the menu key on each opens a different menu: the Provider menu and the
    // Account menu.
    #[test]
    fn tab_reaches_both_headers_and_each_opens_its_own_menu() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        OPENED.lock().expect("menu").take();
        let mut rt = rune::Runtime::new(stale_state(false), view, (1180.0, 760.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        let tab = rune::KeyEvent {
            key: rune::Key::Tab,
            mods: Default::default(),
        };
        let mut menus = std::collections::BTreeMap::new();
        for _ in 0..40 {
            rt.key(tab.clone());
            rt.frame(0.0);
            let Some(k) = rt.presented_focus_key().map(str::to_owned) else {
                continue;
            };
            if (k == "dash-acct-codex:a-provider" || k == "dash-acct-codex:a") && !menus.contains_key(&k) {
                let (x, y) = rt.find(&k).expect("focused");
                rt.secondary_down(x, y);
                rt.secondary_up(x, y);
                rt.frame(0.0);
                let m = OPENED.lock().expect("menu").take().flatten().expect("a menu");
                menus.insert(k, m.items);
            }
        }
        let provider = menus
            .get("dash-acct-codex:a-provider")
            .expect("Tab reaches the Provider header");
        let account = menus.get("dash-acct-codex:a").expect("Tab reaches the Account header");
        assert_ne!(provider, account);
        assert!(account.iter().any(|t| t == "Rename…"), "{account:?}");
    }

    // Requirement (review C windows.rs:318; docs/spec.md "its header menu offers…"): without native
    // menus the Dashboard draws a limit row's menu in its own window; Tab + Return or a click picks
    // an item and the limit action gets that row's Account and window; Escape closes it with no
    // pick. (One test: the statics are shared.)
    #[test]
    fn the_dashboard_draws_and_resolves_its_own_menu() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        PICKS.lock().expect("picks").clear();
        let mut rt = rune::Runtime::new(stale_state(false), view, (1180.0, 760.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        let (x, y) = rt.find("dash-acct-codex:a-w0").expect("row");
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        settle(&mut rt);
        assert!(rt.find("dash-menu").is_some(), "menu drawn in the Dashboard");
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        settle(&mut rt);
        assert!(rt.find("dash-menu").is_none(), "Escape closes it");
        assert!(PICKS.lock().expect("picks").is_empty());
        // Keyboard: Tab into the menu, Return picks the first item (Pin to Priority).
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        settle(&mut rt);
        rt.key(rune::KeyEvent {
            key: rune::Key::Tab,
            mods: Default::default(),
        });
        rt.frame(0.0);
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: Default::default(),
        });
        settle(&mut rt);
        assert!(rt.find("dash-menu").is_none(), "a pick closes it");
        // Pointer: the second item (Hide).
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        settle(&mut rt);
        rt.click("dash-menu-1");
        settle(&mut rt);
        assert_eq!(
            *PICKS.lock().expect("picks"),
            ["codex:a weekly Pin(true)", "codex:a weekly Hide"]
        );
    }

    // Requirement (review P1 windows.rs:168, stale selection): pressing a row hands the app its
    // Account and window id, so the queued update selects that limit whatever reads land first.
    #[test]
    fn pressing_a_row_selects_it_by_window_id() {
        let st = stale_state(false);
        let want = st.model.sections[0].accounts[0].limits[0].window_id.clone();
        let mut rt = rune::Runtime::new(st, view, (1180.0, 760.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        rt.click("dash-acct-codex:a-w0");
        assert_eq!(*SELECTED.lock().expect("select"), Some(("codex:a".to_owned(), want)));
    }

    fn view(s: &S, cx: &mut rune::Cx<S>) -> El {
        // As windows::dashboard_view: focus ring and Return presses the focused control.
        crate::hairline::focus_ring(cx, &Ink::of(false));
        let input = Input {
            model: &s.model,
            shown: Some(&s.snapshot),
            now: UnixTime(NOW),
            today: chrono::NaiveDate::from_ymd_opt(2027, 1, 15).expect("date"),
            h24: true,
            history: &s.history,
            selected: s.selected.then_some(("codex:a", 0)),
            range: Range::default(),
            prefs: DisplayPrefs::default(),
            pinned: &[],
            credit_owners: &[],
            width: s.width,
            height: 760.0,
            in_window_menus: true,
            menu: s.menu.as_ref(),
        };
        let actions = Actions {
            refresh: || {},
            sign_in: |_| {},
            select: |sel| *SELECTED.lock().expect("select") = sel,
            set_range: |_| {},
            add_account: || {},
            credit: crate::windows::CREDIT,
            escape: |_| false,
            flip: |_| {},
            account: |_, _| {},
            provider: |_, _| {},
            limit: |a, w, act| {
                PICKS
                    .lock()
                    .expect("picks")
                    .push(format!("{} {w} {act:?}", a.join("+")))
            },
            menu: |m| *OPENED.lock().expect("menu") = Some(m),
        };
        window::<S>(&input, &Ink::of(false), &actions)
    }

    fn stale_state(selected: bool) -> S {
        let report = UsageReport {
            reset_credits: None,
            subscription: None,
            balances: Vec::new(),
            windows: vec![UsageWindow {
                id: "weekly".into(),
                label: "Weekly".into(),
                percent_used: Percent::clamped(88.0).expect("finite"),
                resets_at: Some(UnixTime(NOW + 3 * 86_400)),
                duration_secs: Some(7 * 86_400),
            }],
        };
        let snapshot = Snapshot {
            taken_at: UnixTime(NOW),
            accounts: vec![AccountSnapshot {
                id: "codex:a".into(),
                provider: ProviderId::Codex,
                source: AccountSource::Detected,
                label: "a".into(),
                status: AccountStatus::Failed(ProviderError::LoginBroken {
                    provider: ProviderId::Codex,
                    reason: "expired".into(),
                }),
            }],
        };
        let last_ok = [crate::view::LastOk {
            id: "codex:a".into(),
            report,
            taken_at: UnixTime(NOW - 600),
        }];
        let model = crate::view::model(&crate::view::Input {
            snapshot: Some(&snapshot),
            last_ok: &last_ok,
            retry_at: &|_| None,
            reading: false,
            interval_secs: 300,
            order: &[ProviderId::Codex],
            now: UnixTime(NOW),
            broken_since: &|_| None,
            h24: true,
            sign_in: &[],
            thresholds: headroom_core::AlertThresholds::DEFAULT,
            prefs: DisplayPrefs::default(),
            pinned: &[],
            limit_prefs: &[],
            use_it_or_lose_it: false,
            merged: &[],
        });
        S {
            model,
            snapshot,
            history: history::Index::default(),
            selected,
            width: 1180.0,
            menu: None,
        }
    }

    fn shown(rt: &rune::Runtime<S>, key: &str) -> (Option<String>, Option<String>) {
        let e = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} not mounted"));
        let text = rt
            .elements()
            .into_iter()
            .filter(|c| c.path.starts_with(&e.path) && c.text.is_some())
            .find_map(|c| c.text);
        (text, e.help.clone())
    }

    /// docs/design.md: minimum 960 × 600. With the drawer open below the default width the table
    /// keeps Limit, Left and Refills and drops Pace and history (review chunk C, table.rs:172).
    #[test]
    fn an_open_drawer_below_the_default_width_drops_pace_and_history() {
        for (width, selected, narrow) in [(960.0, true, true), (960.0, false, false), (1180.0, true, false)] {
            let mut st = stale_state(selected);
            st.width = width;
            let mut rt = rune::Runtime::new(st, view, (width, 600.0), rune::Env::new(false, 1.0));
            rt.frame(0.0);
            let has = |k: &str| rt.elements().iter().any(|e| e.key.as_deref() == Some(k) && !e.exiting);
            assert_eq!(
                has("dash-acct-codex:a-w0-pace-words"),
                !narrow,
                "{width} drawer {selected}"
            );
            assert!(has("dash-acct-codex:a-w0-reset") && has("dash-acct-codex:a-w0-label"));
        }
    }

    #[test]
    fn a_failed_read_shows_its_last_values_in_the_amount_display() {
        for selected in [false, true] {
            let mut rt = rune::Runtime::new(stale_state(selected), view, (1180.0, 760.0), rune::Env::new(false, 1.0));
            rt.frame(0.0);
            let (row, tip) = shown(&rt, "dash-acct-codex:a-w0-pct");
            assert_eq!(
                row.as_deref(),
                Some("12%"),
                "88% used shows 12% left (drawer open: {selected})"
            );
            assert!(tip.is_some_and(|t| t.contains("88%")), "the used figure is the tooltip");
            if selected {
                assert_eq!(shown(&rt, "dash-drawer-pct").0.as_deref(), Some("12%"));
            }
        }
    }
}

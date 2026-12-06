//! The popup's elements: header, notices, Account sections, first-fetch skeleton and the whole popup.

use super::*;

pub(super) fn header_el<S: 'static>(m: &Model, sign_in: Option<&str>, ink: &Ink, actions: &Actions) -> El {
    let (title, sub) = match &m.header {
        Header::FirstFetch => (FIRST_FETCH.to_owned(), FIRST_FETCH_SUB.to_owned()),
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
                0 => all_under(m.thresholds),
                1 => format!("1 limit over {}%", m.thresholds.warn()),
                n => format!("{n} limits over {}%", m.thresholds.warn()),
            },
            next_refill.clone().unwrap_or_default(),
        ),
    };
    let refresh = if matches!(m.header, Header::Offline { .. }) {
        hairline::button_sm("refresh", "Retry now", ink)
    } else if m.refreshing {
        // docs/design.md, Refreshing: the refresh glyph spins (one turn a second; held still under
        // Reduce Motion, Rune's loop rule) while a read runs.
        refreshing_button(ink)
    } else {
        hairline::icon_button("refresh", headroom::kit::UiIcon::Refresh, "Refresh now", ink)
    };
    let mut text_col = col()
        .key("summary")
        .grow(1.0)
        .shrink()
        .gap(2.0)
        .child(label(title, ty::SUMMARY, ink.ink).key("summary-title"));
    if !sub.is_empty() {
        let sub = label(sub, ty::BODY, ink.muted).key("summary-sub");
        // The next-refill line stays on one line (ellipsis); the other states' sentences wrap.
        text_col = text_col.child(if matches!(m.header, Header::Limits { .. }) {
            sub.single_line().truncate()
        } else {
            sub.wrap()
        });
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

pub(super) fn notice_el<S: 'static>(key: &str, n: &Notice, ink: &Ink, actions: &Actions) -> El {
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

pub(crate) fn account_el<S: 'static>(a: &AccountView, ink: &Ink, actions: &Actions) -> El {
    let k = &a.id;
    let mut name = row()
        .grow(1.0)
        .shrink()
        .gap(6.0)
        .items_center()
        .child(label(a.label.clone(), ty::NAME, ink.ink).single_line().truncate());
    // docs/design.md, popup account header: name and plan only (the source would truncate the
    // name; Settings shows it as a badge).
    if let Some(plan) = &a.plan {
        name = name.child(
            label(plan.clone(), ty::SMALL, ink.muted)
                .key(format!("acct-{k}-detail"))
                .single_line(),
        );
    }
    let (id, pinned, on_account) = (a.id.clone(), a.pinned, actions.account);
    let menu = headroom::interact::AccountMenu { pinned, ..a.menu };
    let mut c = col().key(format!("acct-{k}")).w_full().gap(0.0).child(
        row()
            .key(format!("acct-{k}-head"))
            .w_full()
            .h(22.0)
            .items_center()
            .gap(space::ITEM)
            .child(name)
            .children(pinned.then(|| {
                label("Pinned", ty::SMALL, ink.muted)
                    .key(format!("acct-{k}-pinned"))
                    .single_line()
            }))
            // Secondary click, or the Menu key / Shift+F10 while the header has focus (a Tab stop):
            // the account menu (interact::account_menu); in-window on Linux (hairline::fallback_menu).
            .focusable(true)
            .role("group")
            .label(format!("{}, actions: Shift+F10", a.label))
            .on_secondary_press(move |_: &mut S, at, tx| {
                eprintln!("headroom: account menu open");
                let entries = headroom::interact::account_menu(menu);
                let id = id.clone();
                tx.popup_menu(
                    headroom::interact::popup_menu(&entries),
                    at,
                    move |_: &mut S, picked, _| {
                        if let Some(action) = headroom::interact::picked(&entries, picked) {
                            on_account(&id, action);
                        }
                    },
                );
            }),
    );
    if let Some(n) = &a.notice {
        c = c.child(notice_el::<S>(&format!("acct-{k}-notice"), n, ink, actions));
    }
    for (i, l) in a.limits.iter().enumerate() {
        c = c.child(limit_menu_el::<S>(
            hairline::limit_row_with::<S>(&format!("acct-{k}-w{i}"), l, ink, Some(actions.flip)),
            &a.id,
            l,
            actions.limit,
        ));
    }
    if a.notice.is_none() && a.limits.is_empty() && a.balances.is_empty() {
        c = c.child(label(NO_WINDOWS, ty::SMALL, ink.muted).key(format!("acct-{k}-none")));
    }
    for (i, b) in a.balances.iter().enumerate() {
        c = c.child(
            label(b.clone(), ty::SMALL, ink.muted)
                .key(format!("acct-{k}-b{i}"))
                .h(22.0)
                .opacity(if a.notice.is_some() { hairline::STALE } else { 1.0 }),
        );
    }
    if !a.owners.is_empty() {
        // A unified card: each owning Account's credits under its name; Use spends that Account's.
        for o in &a.owners {
            c = c
                .child(
                    label(o.label.clone(), ty::SMALL, ink.muted)
                        .key(format!("acct-{}-owner", o.id))
                        .single_line()
                        .truncate()
                        .pt(4.0),
                )
                .child(credit_el::<S>(o, o.reset_credits, ink, &actions.credit));
        }
    } else if a.reset_credits.is_some() || a.spend.is_some() {
        c = c.child(credit_el::<S>(a, a.reset_credits, ink, &actions.credit));
    }
    c
}

pub(super) fn first_fetch_el(ink: &Ink) -> El {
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
    update: Option<&UpdateView>,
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
                .flat_map(|a| std::iter::once(a).chain(&a.owners))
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
    let has_rows = !m.sections.is_empty();
    if has_rows {
        root = root.child(tabs_el::<S>(m.tab, ink, actions.tab));
    }
    let mut list = col()
        .key("providers")
        .w_full()
        .max_h(max_list_h)
        .scroll(ScrollSpec::default());
    if has_rows && m.tab == headroom_core::display::DefaultTab::Priority {
        list = list.child(priority_el::<S>(&m.priority, ink, actions, true));
    }
    for s in m
        .sections
        .iter()
        .filter(|_| m.tab == headroom_core::display::DefaultTab::AllUsage)
    {
        let (provider, prefs, on_provider) = (s.provider, m.prefs, actions.provider);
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
                    .key(format!("prov-{}-head", s.provider.key()))
                    .gap(6.0)
                    .items_center()
                    // A Tab stop: the Menu key / Shift+F10 opens the provider menu.
                    .focusable(true)
                    .role("group")
                    .label(format!("{}, actions: Shift+F10", s.provider.name()))
                    .on_secondary_press(move |_: &mut S, at, tx| {
                        eprintln!("headroom: provider menu open {}", provider.key());
                        let entries = headroom::interact::provider_menu(provider, &prefs);
                        tx.popup_menu(
                            headroom::interact::popup_menu(&entries),
                            at,
                            move |_: &mut S, picked, _| {
                                if let Some(action) = headroom::interact::picked(&entries, picked) {
                                    on_provider(provider, action);
                                }
                            },
                        );
                    })
                    .child(headroom::kit::provider_badge(s.provider, 14.0, ink.ink))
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
    root = root.child(list).child(hairline::hairline("hair-foot", ink));
    if let Some(u) = update {
        root = root
            .child(
                row()
                    .w_full()
                    .px(space::INSET)
                    .py(10.0)
                    .child(update_el::<S>(u, ink, &actions.update)),
            )
            .child(hairline::hairline("hair-update", ink));
    }
    root.child(
        row()
            .key("footer")
            .w_full()
            .pl(space::INSET)
            .pr(10.0)
            .py(8.0)
            .items_center()
            .gap(2.0)
            .child(
                label(m.footer.clone(), ty::SMALL, ink.muted)
                    .key("footer-updated")
                    .grow(1.0),
            )
            .child(close_after::<S>(
                headroom::kit::icon_button(
                    "dashboard",
                    headroom::kit::UiIcon::Dashboard,
                    "Open Dashboard",
                    headroom::kit::Look::Rest,
                    ink,
                ),
                actions.dashboard,
            ))
            .child(close_after::<S>(
                headroom::kit::icon_button(
                    "settings",
                    headroom::kit::UiIcon::Settings,
                    "Open Settings",
                    headroom::kit::Look::Rest,
                    ink,
                ),
                actions.settings,
            ))
            .children(
                (m.tab == headroom_core::display::DefaultTab::Priority && !m.sections.is_empty()).then(|| {
                    headroom::kit::icon_button(
                        "copy-priority",
                        headroom::kit::UiIcon::Copy,
                        "Copy as picture",
                        headroom::kit::Look::Rest,
                        ink,
                    )
                    .on_press_tx({
                        let copy = actions.copy_priority;
                        move |_: &mut S, _: &mut Tx| copy()
                    })
                }),
            )
            .child(footer_menu::<S>(m.prefs.privacy_mode, ink, actions.flip)),
    )
}

/// The refresh button while a read runs: the same 26 pt button with its glyph turning.
fn refreshing_button(ink: &Ink) -> El {
    row()
        .key("refresh")
        .size(26.0, 26.0)
        .radius(space::RADIUS_CONTROL)
        .center()
        .role("button")
        .label("Refreshing")
        .child(
            headroom::kit::glyph(headroom::kit::UiIcon::Refresh, 15.0, ink.muted)
                .key("refresh-spin")
                .looping(rune::LoopSpec::rotation(1.0)),
        )
}

/// The footer's More menu: the manual Privacy Mode switch (checked while on); in-window on Linux.
fn footer_menu<S: 'static>(privacy: bool, ink: &Ink, flip: fn(headroom::interact::Toggle)) -> El {
    use headroom::interact::Toggle;
    headroom::kit::icon_button(
        "footer-more",
        headroom::kit::UiIcon::More,
        "More",
        headroom::kit::Look::Rest,
        ink,
    )
    .on_press_tx(move |_: &mut S, tx: &mut Tx| {
        let menu = rune::PopupMenu::new().item(rune::PopupItem::new("privacy", "Privacy Mode").checked(privacy));
        tx.popup_menu(menu, "footer-more", move |_: &mut S, picked, _| {
            if picked == Some("privacy") {
                flip(Toggle::Privacy);
            }
        });
    })
}

/// The Priority | All usage segmented control under the header (OpenUsage tabs, Hairline look).
fn tabs_el<S: 'static>(
    tab: headroom_core::display::DefaultTab,
    ink: &Ink,
    show: fn(headroom_core::display::DefaultTab),
) -> El {
    use headroom_core::display::DefaultTab;
    let current = usize::from(tab == DefaultTab::AllUsage);
    row()
        .key("tabs")
        .w_full()
        .px(space::INSET)
        .pb(10.0)
        .child(headroom::kit::segmented(
            "tab",
            &["Priority", "All usage"],
            current,
            headroom::kit::Look::Rest,
            ink,
            move |i, seg| {
                let t = if i == 0 {
                    DefaultTab::Priority
                } else {
                    DefaultTab::AllUsage
                };
                seg.on_press_tx(move |_: &mut S, _: &mut Tx| show(t))
            },
        ))
}

/// The Priority tab: one titled block per section, each row "Provider Account" over its limit row.
/// The Priority tab. `fix`: Needs attention offers "Fix in All usage" (the popup; a shared
/// picture leaves the button out).
pub(crate) fn priority_el<S: 'static>(p: &Priority, ink: &Ink, actions: &Actions, fix: bool) -> El {
    let mut c = col().key("priority").w_full().px(space::INSET).pb(8.0);
    let rows = |mut c: El, rows: &[PriorityRow]| {
        for r in rows {
            c = c
                .child(
                    label(r.who.clone(), ty::SMALL, ink.muted)
                        .key(format!("{}-who", r.key))
                        .single_line()
                        .truncate()
                        .pt(4.0),
                )
                .child(limit_menu_el::<S>(
                    hairline::limit_row_with::<S>(&r.key, &r.limit, ink, Some(actions.flip)),
                    &r.account_id,
                    &r.limit,
                    actions.limit,
                ));
        }
        c
    };
    c = c.child(hairline::hairline("hair-pri", ink));
    // The placeholder never hides what follows: pinned rows and the Needs attention notices (with
    // their way to recovery) still show when no account could be read.
    if let Some(e) = p.empty {
        c = c.child(label(e, ty::SMALL, ink.muted).key("pri-empty").pt(12.0));
    }
    for s in &p.sections {
        c = rows(c.child(headroom::kit::section_header(s.title, ink)), &s.rows);
    }
    if p.all_clear {
        c = c
            .child(headroom::kit::section_header("All clear", ink))
            .child(label("Nothing is running out.", ty::SMALL, ink.muted).key("pri-clear"));
    }
    if !p.notices.is_empty() {
        c = c.child(headroom::kit::section_header("Needs attention", ink));
        // All usage holds each Account's notice with its Sign in / Try again action: each notice's
        // Fix opens it at that Account (names can be masked alike under Privacy Mode).
        let go = actions.fix;
        for (i, (id, who, why)) in p.notices.iter().enumerate() {
            c = c.child(label(format!("{who}: {why}"), ty::SMALL, ink.muted).key(format!("pri-note-{i}")));
            if fix {
                let key = if i == 0 {
                    "pri-note-fix".to_owned()
                } else {
                    format!("pri-note-fix-{i}")
                };
                let id = id.clone();
                c = c.child(
                    row()
                        .pt(4.0)
                        .pb(4.0)
                        .child(hairline::button_sm(&key, "Fix in All usage", ink).on_press(move |_: &mut S| go(&id))),
                );
            }
        }
    }
    if !p.used_up.is_empty() {
        c = rows(c.child(headroom::kit::section_header("Used up", ink)), &p.used_up);
    }
    c
}

/// A limit row's right-click menu: Pin to / Unpin from Priority, Hide (interact::limit_menu).
fn limit_menu_el<S: 'static>(
    row: El,
    account: &str,
    l: &hairline::Limit,
    on_pick: fn(&[String], &str, headroom::interact::LimitAction),
) -> El {
    // The Accounts the pick writes to are the ones this row was built for (review C windows.rs:503).
    let (account, window, pinned) = (l.pick_targets(account), l.window_id.clone(), l.pinned);
    row.on_secondary_press(move |_: &mut S, at, tx| {
        eprintln!("headroom: limit menu open");
        let entries = headroom::interact::limit_menu(pinned);
        let (account, window) = (account.clone(), window.clone());
        tx.popup_menu(
            headroom::interact::popup_menu(&entries),
            at,
            move |_: &mut S, picked, _| {
                if let Some(action) = headroom::interact::picked(&entries, picked) {
                    on_pick(&account, &window, action);
                }
            },
        );
    })
}

/// docs/design.md, Refreshing: "the refresh glyph spins" while a read runs (review chunk C,
/// popup.rs:25); at rest the button shows the still glyph.
#[cfg(test)]
mod refresh_tests {
    use super::*;

    struct S(bool);

    fn view(s: &S, _: &mut rune::Cx<S>) -> El {
        let refreshing = s.0;
        {
            let mut m = crate::view::model(&crate::view::Input {
                snapshot: None,
                last_ok: &[],
                retry_at: &|_| None,
                reading: refreshing,
                interval_secs: 300,
                order: &[],
                now: headroom_core::UnixTime(1_800_000_000),
                broken_since: &|_| None,
                h24: true,
                sign_in: &[],
                thresholds: headroom_core::AlertThresholds::DEFAULT,
                prefs: headroom_core::display::DisplayPrefs::default(),
                pinned: &[],
                limit_prefs: &[],
                use_it_or_lose_it: false,
                merged: &[],
            });
            m.refreshing = refreshing;
            popup::<S>(&m, None, &Ink::of(false), false, 600.0, &crate::share::NOOP, None)
        }
    }

    #[test]
    fn the_refresh_glyph_spins_only_while_reading() {
        for refreshing in [false, true] {
            let mut rt = rune::Runtime::new(S(refreshing), view, (360.0, 400.0), rune::Env::new(false, 1.0));
            rt.frame(0.0);
            assert_eq!(rt.find("refresh-spin").is_some(), refreshing, "reading {refreshing}");
            assert!(rt.find("refresh").is_some());
        }
    }
}

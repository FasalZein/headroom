//! Settings → Accounts: the Account list, its rows (hide, rename, remove, reorder) and the Renewal Date editor.

use super::*;

pub(super) fn source_badge(source: AccountSource) -> &'static str {
    match source {
        AccountSource::SignedIn => "Signed in",
        AccountSource::ProxyHub => "Proxy Hub",
        _ => "Detected",
    }
}

pub(super) fn accounts_tab(s: &State, ink: &Ink) -> El {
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

pub(super) fn account_row(s: &State, r: &Row, i: usize, ink: &Ink) -> El {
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

pub(super) fn fmt_date(d: CivilDate) -> String {
    const M: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{} {}, {}", M[usize::from(d.month() - 1)], d.day(), d.year())
}

pub(super) fn editor(s: &State, i: usize, ink: &Ink) -> El {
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
pub(super) fn remove(s: &mut State, id: &str) {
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

/// Moves Account row `from` to `to` and saves the order (the popup, Dashboard and tray order).
pub(super) fn move_row(s: &mut State, from: usize, to: usize) {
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
pub(super) fn grip(i: usize, ink: &Ink) -> El {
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

/// A Renewal Date's civil date as Rune's calendar value.
pub(super) fn date_value(c: CivilDate) -> Option<rune_headless::DateValue> {
    rune_headless::DateValue::new(c.year(), c.month(), c.day())
}

/// Rune's DatePicker (rune-headless) drawn with the Hairline tokens: 7 columns, today in `sel`,
/// the picked day in `pri`. Picking a day writes it into the typed field.
pub(super) fn calendar(picker: &rune_headless::DatePickerState, ink: &Ink) -> El {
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

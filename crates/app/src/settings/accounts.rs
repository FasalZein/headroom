//! Settings → Accounts: the Account list, its rows (hide, rename, remove, reorder).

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

/// Privacy Mode (Settings > General): Settings shows no Account names or e-mails either.
pub(super) fn privacy_on() -> bool {
    crate::windows::PREFS.lock().is_ok_and(|p| p.privacy_mode)
}

/// An Account's name as Settings shows it ("Provider · name", masked under Privacy Mode).
pub(super) fn shown_label(record: &AccountRecord) -> String {
    format!(
        "{} · {}",
        record.provider.name(),
        headroom::privacy::redact(&record.label, privacy_on(), false)
    )
}

/// Free text about `record` (a status or error line) under Privacy Mode: no name, id or e-mail.
fn shown_detail(text: &str, record: &AccountRecord) -> String {
    headroom::privacy::redact_text(text, &[record.label.as_str(), record.id.as_str()], privacy_on())
}

/// The Account's hidden limits (limit menu > Hide), shown again by More > Show hidden limits.
fn hidden_limits(id: &str) -> Vec<String> {
    crate::windows::LIMIT_PREFS.lock().map_or_else(
        |_| Vec::new(),
        |prefs| {
            prefs
                .iter()
                .filter(|p| p.hidden && p.account.as_str() == id)
                .map(|p| p.window.clone())
                .collect()
        },
    )
}

pub(super) fn account_row(s: &State, r: &Row, i: usize, ink: &Ink) -> El {
    let id = r.record.id.as_str().to_owned();
    let name = shown_label(&r.record);
    let mut text_col = col().grow(1.0).shrink().justify_center().child(
        hairline::label(name.clone(), ty::NAME, ink.ink)
            .single_line()
            .truncate(),
    );
    match (&r.detail, r.login_broken) {
        (Some(e), true) => {
            text_col = text_col.child(hairline::label(shown_detail(e, &r.record), ty::SMALL, ink.crit_t));
        }
        (Some(p), false) => {
            text_col = text_col.child(hairline::label(shown_detail(p, &r.record), ty::SMALL, ink.muted));
        }
        (None, _) => {}
    }
    let mut line = row()
        .key(format!("acct-{i}"))
        .w_full()
        .min_h(48.0)
        .px(12.0)
        .gap(10.0)
        .items_center()
        .child(grip(i, ink))
        .child(headroom::kit::provider_badge(r.record.provider, 16.0, ink.ink))
        .child(text_col);
    if r.login_broken {
        let (p, id) = (r.record.provider, r.record.id.clone());
        line = line.child(
            hairline::button_sm(&format!("acct-{i}-signin"), "Sign in", ink).on_press(move |s: &mut State| {
                if API_KEY.contains(&p) {
                    s.sheet = true;
                    s.api_key = Some((p, TextEdit::new(""), Some(id.clone())));
                } else {
                    crate::sign_in(p)
                }
            }),
        );
    } else {
        line = line.child(headroom::kit::badge(source_badge(r.record.source), ink));
    }
    let editing_this = match &s.editing {
        Some(Editing::Rename(e, _)) | Some(Editing::Remove(e)) => *e == id,
        None => false,
    };
    // More menu: Rename, Hide or Show (every Account: the popup's Hide is undone here), Show hidden
    // limits (when the limit menu hid any), Remove (in-app Accounts only).
    let (mid, signed, hidden) = (id.clone(), r.record.source == AccountSource::SignedIn, r.record.hidden);
    let limits_hidden = !hidden_limits(&id).is_empty();
    let more_key = format!("acct-{i}-more");
    let anchor = more_key.clone();
    line = line.child(
        hairline::icon_button(&more_key, headroom::kit::UiIcon::More, "More", ink).on_press_tx(
            move |_: &mut State, tx: &mut Tx| {
                let mut menu = rune::PopupMenu::new()
                    .item(rune::PopupItem::new("rename", "Rename…"))
                    .item(rune::PopupItem::new("hide", if hidden { "Show" } else { "Hide" }));
                if limits_hidden {
                    menu = menu.item(rune::PopupItem::new("show-limits", "Show hidden limits"));
                }
                if signed {
                    menu = menu.separator().item(rune::PopupItem::new("remove", "Remove…"));
                }
                let id = mid.clone();
                tx.popup_menu(menu, anchor.clone(), move |s: &mut State, picked, _| match picked {
                    Some("rename") => {
                        // Under Privacy Mode the field starts empty: the old name is not shown.
                        let label = s
                            .rows
                            .iter()
                            .find(|r| r.record.id.as_str() == id)
                            .filter(|_| !privacy_on())
                            .map(|r| r.record.label.clone())
                            .unwrap_or_default();
                        s.editing = Some(Editing::Rename(id, Box::new(TextEdit::new(label))));
                    }
                    Some("remove") => s.editing = Some(Editing::Remove(id)),
                    Some("show-limits") => {
                        let aid = headroom_core::AccountId::new(id.clone());
                        let windows = hidden_limits(&id);
                        with_store(s, |st| {
                            for w in &windows {
                                st.set_limit_pref(&aid, w, false, false).map_err(|e| e.to_string())?;
                            }
                            let prefs = st.limit_prefs().map_err(|e| e.to_string())?;
                            if let Ok(mut l) = crate::windows::LIMIT_PREFS.lock() {
                                *l = prefs;
                            }
                            Ok(None)
                        });
                        crate::settings_changed();
                    }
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
        ),
    );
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
                    Some(Editing::Rename(_, e)) => &mut **e,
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
        Some(Editing::Remove(id)) => {
            let name = s
                .rows
                .iter()
                .find(|r| r.record.id.as_str() == id)
                .map(|r| shown_label(&r.record))
                .unwrap_or_else(|| "this account".to_owned());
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

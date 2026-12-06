//! Settings → General: refresh interval, launch at login, Pinned Accounts (menu bar), appearance and updates.

use headroom_core::update::Channel;

use super::*;
use headroom::login_item;
use headroom_core::PopupShortcut;

pub(super) fn general_tab(s: &State, ink: &Ink) -> El {
    let secs = s.settings.refresh_interval.secs();
    let launch = login_item::switch_on(s.login_item);
    let launch_line = login_item::status_line(s.login_item);
    col()
        .w_full()
        .child(setting_row(
            "interval",
            "Refresh every",
            None,
            select_menu(
                "refresh",
                &[
                    (60u32, "1 minute"),
                    (120, "2 minutes"),
                    (300, "5 minutes"),
                    (900, "15 minutes"),
                    (1800, "30 minutes"),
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
            launch_line.as_deref(),
            switch("launch-switch", launch, ink).on_press(|s: &mut State| {
                let on = !login_item::switch_on(s.login_item);
                match rune::set_login_item(on) {
                    Ok(status) => {
                        s.login_item = status;
                        save_settings(s, |st| st.launch_at_login = login_item::switch_on(status));
                    }
                    Err(e) => {
                        s.login_item = rune::login_item_status();
                        s.message = Some(login_item::error_line(&e));
                    }
                }
            }),
            ink,
        ))
        .child(pinned_row(s, ink))
        .child(shortcut_row(s, ink))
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
        .child(setting_row(
            "time-format",
            "Time format",
            Some("Auto follows the system."),
            segmented(
                "time-format",
                &[
                    (TimeFormat::Auto, "Auto"),
                    (TimeFormat::H12, "12-hour"),
                    (TimeFormat::H24, "24-hour"),
                ],
                s.settings.time_format,
                ink,
                |s, v| save_settings(s, |st| st.time_format = v),
            ),
            ink,
        ))
        .child(setting_row(
            "default-tab",
            "Default tab",
            Some("The popup opens on this tab."),
            segmented(
                "default-tab",
                &[
                    (headroom_core::display::DefaultTab::Priority, "Priority"),
                    (headroom_core::display::DefaultTab::AllUsage, "All usage"),
                ],
                crate::windows::PREFS
                    .lock()
                    .map_or(headroom_core::display::DefaultTab::Priority, |p| p.default_tab),
                ink,
                |_, v| crate::windows::flip_display(headroom::interact::Toggle::Tab(v)),
            ),
            ink,
        ))
        .child(setting_row(
            "privacy",
            "Privacy Mode",
            Some("Hides account names and e-mails in every Headroom window."),
            switch(
                "privacy-switch",
                crate::windows::PREFS.lock().is_ok_and(|p| p.privacy_mode),
                ink,
            )
            .on_press(|s: &mut State| {
                crate::windows::flip_display(headroom::interact::Toggle::Privacy);
                super::hide_open_names(s, super::accounts::privacy_on());
            }),
            ink,
        ))
        .child(updates_row(ink))
}

/// "Updates": channel (Stable / Beta) and Check now, the last check's outcome, and the update row when one is
/// offered (ADR 0005).
pub(super) fn updates_row(ink: &Ink) -> El {
    let status = crate::updates::status_line();
    let controls = row()
        .gap(6.0)
        .items_center()
        .child(segmented(
            "update-channel",
            &[(Channel::Stable, "Stable"), (Channel::Beta, "Beta")],
            crate::updates::channel(),
            ink,
            |_, v| crate::updates::set_channel(v),
        ))
        .child(crate::view::press::<State>(
            hairline::button_sm("update-check", "Check now", ink),
            crate::updates::check_now,
        ));
    let mut out = col()
        .w_full()
        .child(setting_row("updates", "Updates", status.as_deref(), controls, ink));
    if let Some(u) = crate::updates::view() {
        out = out.child(row().w_full().py(8.0).child(crate::view::update_el::<State>(
            &u,
            ink,
            &crate::updates::ACTIONS,
        )));
    }
    out
}

/// "Menu bar": a chip per shown Account, pinned ones first in pin order, in `sel` with a `fill`
/// edge. The menu bar shows the Pinned Accounts' percentages; with none pinned, the tightest limit.
pub(super) fn pinned_row(s: &State, ink: &Ink) -> El {
    let shown = s.rows.iter().filter(|r| !r.record.hidden);
    // At most 400 wide, so the chips wrap onto more lines instead of running past the window.
    let mut chips = row().w_full().gap(6.0).wrap();
    let pinned_first = s
        .pinned
        .iter()
        .filter_map(|id| s.rows.iter().find(|r| &r.record.id == id))
        .chain(shown.filter(|r| !s.pinned.contains(&r.record.id)));
    for r in pinned_first {
        let on = s.pinned.contains(&r.record.id);
        let id = r.record.id.clone();
        // The monogram names the Provider; the chip text is the Account label.
        let name = headroom::privacy::redact(&r.record.label, super::accounts::privacy_on(), false);
        let chip = headroom::kit::chip(
            &format!("pin-{id}"),
            Some(headroom::kit::provider_badge(r.record.provider, 12.0, ink.ink)),
            &name,
            on,
            headroom::kit::Look::Rest,
            ink,
        )
        .label(format!("{} · {name}", r.record.provider.name()))
        .on_press(move |s: &mut State| toggle_pin(s, &id));
        chips = chips.child(chip);
    }
    setting_row_below(
        "pinned",
        "Menu bar",
        Some("Pinned accounts show their % (up to 3). None: the tightest."),
        chips,
        ink,
    )
}

/// A tap on an Account chip: pins it after the pinned ones or unpins it; a 4th is refused.
pub(super) fn toggle_pin(s: &mut State, id: &AccountId) {
    let on = !s.pinned.contains(id);
    with_store(s, |store| match store.set_pinned(id, on) {
        Ok(Ok(())) => Ok(None),
        Ok(Err(PinRefused::Full)) => Ok(Some("Unpin one first.".into())),
        Err(e) => Err(e.to_string()),
    });
    crate::settings_changed();
}

/// "Open Headroom": the global shortcut that toggles the popup. Click the field, press the keys;
/// Escape cancels, Backspace or Clear removes it.
pub(super) fn shortcut_row(s: &State, ink: &Ink) -> El {
    let r = &s.shortcut;
    let caps = r.keycaps();
    let shown = if !caps.is_empty() {
        caps.join("")
    } else if r.is_recording() {
        "Press shortcut".into()
    } else {
        "None".into()
    };
    let visual = row()
        .h(26.0)
        .min_w(120.0)
        .px(10.0)
        .radius(space::RADIUS_CONTROL)
        .items_center()
        .fill(if r.is_recording() { ink.sel } else { ink.btn })
        .child(hairline::label(shown, ty::SMALL, ink.ink).single_line());
    let recorder = rune_headless::ShortcutRecorder::new("shortcut", r, visual, |s: &mut State| &mut s.shortcut)
        .label("Open Headroom")
        .on_change(|s: &mut State, next, _| change_shortcut(s, next))
        .build();
    let clear = row()
        .key("shortcut-clear")
        .h(26.0)
        .px(10.0)
        .radius(space::RADIUS_CONTROL)
        .items_center()
        .fill(ink.btn)
        .role("button")
        .label("Clear shortcut")
        .child(hairline::label("Clear", ty::SMALL, ink.ink))
        .on_press(|s: &mut State| {
            let result = change_shortcut(s, None);
            s.shortcut.finish_change(None, result);
        });
    // A stored chord the OS refused at launch stays stored: say so until a change succeeds.
    let sub = match (r.error(), crate::hotkey::startup_failure()) {
        (Some(e), _) => rune_headless::shortcut_error_message(e, r.refused()),
        (None, Some(refused)) => refused,
        (None, None) => "Opens and closes the popup from any app.".into(),
    };
    setting_row(
        "shortcut",
        "Open Headroom",
        Some(&sub),
        row().gap(6.0).items_center().child(recorder).child(clear),
        ink,
    )
}

/// Registers the recorded shortcut (None: clears it) and saves it once the OS took it.
fn change_shortcut(s: &mut State, next: Option<&rune::Shortcut>) -> Result<(), rune::ShortcutError> {
    let previous = crate::hotkey::current();
    let setting = match next {
        None => PopupShortcut::Off,
        Some(n) if n.to_string() == crate::hotkey::default_accelerator() => PopupShortcut::Default,
        Some(n) => PopupShortcut::Custom(n.to_string()),
    };
    commit_shortcut(next, previous.as_ref(), crate::hotkey::apply, || {
        try_save_settings(s, |st| st.popup_shortcut = setting)
    })
}

/// Registers `next`, then saves it. A failed save is an error, and the registration goes back to
/// `previous`, so the active shortcut is always the stored one.
fn commit_shortcut(
    next: Option<&rune::Shortcut>,
    previous: Option<&rune::Shortcut>,
    mut apply: impl FnMut(Option<&rune::Shortcut>) -> Result<(), rune::ShortcutError>,
    save: impl FnOnce() -> Result<(), String>,
) -> Result<(), rune::ShortcutError> {
    apply(next)?;
    if let Err(e) = save() {
        let name = |s: Option<&rune::Shortcut>| s.map_or("none".to_owned(), |s| s.to_string());
        if let Err(back) = apply(previous) {
            // Both failed: the registration stays at `next` (see hotkey::swap), the store at
            // `previous`. Say so, so Settings shows what is active and what is saved.
            eprintln!("headroom: global shortcut: going back to the stored one failed: {back}");
            return Err(rune::ShortcutError::Backend(format!(
                "the shortcut could not be saved ({e}) and going back failed ({back}): {} is active, {} is saved",
                name(next),
                name(previous)
            )));
        }
        return Err(rune::ShortcutError::Backend(format!(
            "the shortcut could not be saved ({e})"
        )));
    }
    Ok(())
}

/// The kit's 34 × 20 switch.
pub(super) fn switch(key: &str, on: bool, ink: &Ink) -> El {
    headroom::kit::switch(key, if on { "On" } else { "Off" }, on, headroom::kit::Look::Rest, ink)
}

#[cfg(test)]
mod tests {
    use super::commit_shortcut;
    use rune::{Shortcut, ShortcutError};

    // Requirement (review chunk B closure P2 settings/general.rs:280): when the save fails and going
    // back to the stored shortcut fails too, the error names both outcomes: which shortcut is
    // active now and which one is saved.
    #[test]
    fn a_failed_save_and_failed_rollback_report_the_active_and_saved_shortcuts() {
        let old: Shortcut = "ctrl+alt+u".parse().expect("chord");
        let new: Shortcut = "ctrl+alt+k".parse().expect("chord");
        let mut calls = 0;
        let result = commit_shortcut(
            Some(&new),
            Some(&old),
            |_| {
                calls += 1;
                if calls == 1 {
                    Ok(())
                } else {
                    Err(ShortcutError::Backend("refused by the OS".into()))
                }
            },
            || Err("disk full".to_owned()),
        );
        let Err(ShortcutError::Backend(m)) = result else {
            panic!("{result:?}")
        };
        for part in [
            "disk full",
            "refused by the OS",
            "active",
            &new.to_string(),
            "saved",
            &old.to_string(),
        ] {
            assert!(m.contains(part), "{m:?} lacks {part:?}");
        }
    }

    // Requirement (review chunk B P2 settings/general.rs:263): a shortcut whose save fails is not
    // reported as changed, and the registration goes back to the stored (previous) one.
    #[test]
    fn a_failed_save_fails_the_change_and_restores_the_previous_shortcut() {
        let old: Shortcut = "ctrl+alt+u".parse().expect("chord");
        let new: Shortcut = "ctrl+alt+k".parse().expect("chord");
        for next in [Some(&new), None] {
            let mut active = Some(old.clone());
            let result = commit_shortcut(
                next,
                Some(&old),
                |s| {
                    active = s.cloned();
                    Ok(())
                },
                || Err("disk full".to_owned()),
            );
            assert!(
                matches!(result, Err(ShortcutError::Backend(ref m)) if m.contains("disk full")),
                "{result:?}"
            );
            assert_eq!(active, Some(old.clone()), "the unsaved shortcut stayed registered");
        }
        let mut active = Some(old.clone());
        let ok = commit_shortcut(
            Some(&new),
            Some(&old),
            |s| {
                active = s.cloned();
                Ok(())
            },
            || Ok(()),
        );
        assert_eq!((ok, active), (Ok(()), Some(new)));
    }
}

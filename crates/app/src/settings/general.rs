//! Settings → General: refresh interval, launch at login, Pinned Accounts (menu bar) and appearance.

use super::*;
use headroom::login_item;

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

/// "Menu bar": a chip per shown Account, pinned ones first in pin order, in `sel` with a `fill`
/// edge. The menu bar shows the Pinned Accounts' percentages; with none pinned, the tightest limit.
pub(super) fn pinned_row(s: &State, ink: &Ink) -> El {
    let shown = s.rows.iter().filter(|r| !r.record.hidden);
    // At most 400 wide, so the chips wrap onto more lines instead of running past the window.
    let mut chips = row().gap(6.0).wrap().max_w(400.0).justify_end();
    let pinned_first = s
        .pinned
        .iter()
        .filter_map(|id| s.rows.iter().find(|r| &r.record.id == id))
        .chain(shown.filter(|r| !s.pinned.contains(&r.record.id)));
    for r in pinned_first {
        let on = s.pinned.contains(&r.record.id);
        let id = r.record.id.clone();
        // The monogram names the Provider; the chip text is the Account label.
        let name = r.record.label.clone();
        let chip = row()
            .key(format!("pin-{id}"))
            .h(26.0)
            .px(10.0)
            .gap(6.0)
            .radius(13.0)
            .items_center()
            .fill(if on { ink.sel } else { ink.btn })
            .role("checkbox")
            .checked(on)
            .label(format!("{} · {name}", r.record.provider.name()))
            .child(hairline::monogram(r.record.provider.name(), ink))
            .child(hairline::label(&name, ty::SMALL, ink.ink))
            .on_press(move |s: &mut State| toggle_pin(s, &id));
        chips = chips.child(if on { chip.border(1.0, ink.fill) } else { chip });
    }
    setting_row(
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

/// A 34 × 20 switch.
pub(super) fn switch(key: &str, on: bool, ink: &Ink) -> El {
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

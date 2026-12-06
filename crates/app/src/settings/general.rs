//! Settings → General: refresh interval, launch at login, appearance, menu bar mode and pinned providers.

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
pub(super) fn pinned_now(s: &State) -> Vec<ProviderId> {
    s.settings.pinned.resolve(&s.added)
}

/// "Pinned": a chip per Provider with an Account; pinned chips in `sel` with a `fill` edge.
pub(super) fn pinned_row(s: &State, ink: &Ink) -> El {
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

pub(super) fn toggle_pin(s: &mut State, p: ProviderId) {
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

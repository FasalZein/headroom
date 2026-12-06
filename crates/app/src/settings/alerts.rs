//! Settings → Alerts: warn and critical thresholds, the renewal lead days, and the Burning fast
//! and Use it or lose it notification switches.

use super::*;

pub(super) fn stepper(key: &str, value: u8, ink: &Ink, step: fn(&mut State, i64)) -> El {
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

pub(super) fn thresholds(s: &State) -> AlertThresholds {
    AlertThresholds::from_percents(&s.settings.thresholds).unwrap_or(AlertThresholds::DEFAULT)
}

pub(super) fn set_thresholds(s: &mut State, warn: i64, critical: i64) {
    match AlertThresholds::new(warn, critical) {
        Some(t) => save_settings(s, |st| st.thresholds = t.percents()),
        None => s.message = Some("Warn at stays below Critical at, both between 1% and 100%.".into()),
    }
}

pub(super) fn alerts_tab(s: &State, ink: &Ink) -> El {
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
        .child(setting_row(
            "burning-fast",
            "Burning fast",
            Some("Notify when a limit would run out before it resets at the current pace."),
            switch("burning-fast-switch", s.settings.notify_burning_fast, ink).on_press(|s: &mut State| {
                let on = !s.settings.notify_burning_fast;
                save_settings(s, |st| st.notify_burning_fast = on);
            }),
            ink,
        ))
        .child(setting_row(
            "use-it",
            "Use it or lose it",
            Some("Notify when a limit longer than a day resets within 24 hours with over 50% left."),
            switch("use-it-switch", s.settings.notify_use_it_or_lose_it, ink).on_press(|s: &mut State| {
                let on = !s.settings.notify_use_it_or_lose_it;
                save_settings(s, |st| st.notify_use_it_or_lose_it = on);
            }),
            ink,
        ))
}

// ---------------------------------------------------------------- General

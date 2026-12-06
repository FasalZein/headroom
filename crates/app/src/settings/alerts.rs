//! Settings → Alerts: warn and critical thresholds, and the Burning fast and Use it or lose it
//! notification switches.

use super::*;

/// The kit stepper: − value + in 5-point steps.
pub(super) fn stepper(key: &str, value: u8, ink: &Ink, step: fn(&mut State, i64)) -> El {
    headroom::kit::stepper(
        key,
        &format!("{value}%"),
        headroom::kit::Look::Rest,
        ink,
        move |dir, e| e.on_press(move |s: &mut State| step(s, 5 * i64::from(dir))),
    )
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
    // The scale under the steppers shows the bands.
    // Mockup: a 4 pt rounded bar in fill / warn / crit, the two thresholds labelled under it.
    let w = WIDTH - 64.0;
    let (warn_x, crit_x) = (w * f32::from(t.warn()) / 100.0, w * f32::from(t.critical()) / 100.0);
    let bar = row()
        .key("bands")
        .w(w)
        .h(4.0)
        .child(row().w(warn_x).h(4.0).fill(ink.fill).radius(2.0))
        .child(row().w(crit_x - warn_x).h(4.0).fill(ink.warn))
        .child(row().grow(1.0).h(4.0).fill(ink.crit).radius(2.0));
    let mark = |key: &str, x: f32, v: u8| {
        hairline::label(v.to_string(), ty::MICRO, ink.muted)
            .key(key.to_owned())
            .absolute(x - 12.0, 0.0)
            .w(24.0)
            .align(rune::Align::Center)
    };
    let scale = col().gap(4.0).child(bar).child(
        row()
            .w(w)
            .h(14.0)
            .child(mark("band-warn", warn_x, t.warn()))
            .child(mark("band-crit", crit_x, t.critical())),
    );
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

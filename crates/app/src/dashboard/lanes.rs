//! The Dashboard's reset lanes: one lane per Account over the next days.

use super::*;

/// The 8 local midnights from 6 days ago to tomorrow.
pub(super) fn day_starts(d0: NaiveDate) -> Option<[i64; 8]> {
    let mut out = [0i64; 8];
    for (k, slot) in out.iter_mut().enumerate() {
        let d = d0 + chrono::Duration::days(k as i64 - 6);
        *slot = Local
            .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
            .earliest()?
            .timestamp();
    }
    Some(out)
}

/// Midnight of `today` and 7 days later (the refill lanes' range).
pub(super) fn lane_range(d0: NaiveDate) -> Option<(i64, i64)> {
    let at = |d: NaiveDate| {
        Some(
            Local
                .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
                .earliest()?
                .timestamp(),
        )
    };
    Some((at(d0)?, at(d0 + chrono::Duration::days(7))?))
}

/// Absolutely placed block at (x, y) inside a fixed-size container.
pub(super) fn at(el: El, x: f32, y: f32) -> El {
    el.absolute(x, y)
}

/// "Refills, next 7 days" (#25): one lane per shown Account, Today plus 6 days.
pub(super) fn lanes_el(input: &Input, ink: &Ink) -> Option<El> {
    let s = input.shown.filter(|_| input.model.header != Header::FirstFetch)?;
    let (from, to) = lane_range(input.today)?;
    let span = (to - from) as f32;
    let mut c = col()
        .key("dash-lanes")
        .w_full()
        .px(SECTION)
        .pt(space::INSET)
        .pb(space::INSET)
        .child(
            row()
                .w_full()
                .items_center()
                .pb(8.0)
                .child(label("Refills, next 7 days", ty::PROVIDER, ink.ink).grow(1.0))
                .child(row().size(8.0, 8.0).radius(4.0).fill(ink.fill))
                .child(label("Limit refills", ty::SMALL, ink.muted).pl(4.0)),
        );
    let mut axis = row().grow(1.0).h(18.0);
    let d0 = input.today;
    for k in 0..7 {
        let name = if k == 0 {
            "Today".to_owned()
        } else {
            (d0 + chrono::Duration::days(k)).format("%a %-d").to_string()
        };
        axis = axis.child(
            label(name, ty::MICRO, ink.muted)
                .w_frac(1.0 / 7.0)
                .pl(4.0)
                .single_line(),
        );
    }
    c = c.child(row().w_full().child(row().w(LANE_NAME_W)).child(axis));
    let now_x = ((input.now.0 - from) as f32 / span).clamp(0.0, 1.0);
    for a in &s.accounts {
        let refills: Vec<(String, i64, Level)> = match &a.status {
            AccountStatus::Ok(r) => r
                .current_windows(input.now)
                .filter_map(|w| {
                    w.resets_at.map(|t| {
                        (
                            w.label.clone(),
                            t.0,
                            Level::of(w.percent_used.value(), input.model.thresholds),
                        )
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        let events = history::lane(&refills, from, to);
        let stale = !matches!(a.status, AccountStatus::Ok(_));
        let mut days = row().w_full().h(24.0);
        for _ in 0..7 {
            days = days.child(
                col()
                    .w_frac(1.0 / 7.0)
                    .h(24.0)
                    .child(row().w(1.0).h(24.0).fill(ink.hair)),
            );
        }
        let mut track = col().key(format!("dash-lane-{}", a.id)).grow(1.0).h(24.0).child(days);
        track = track.child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h(24.0)
                .child(row().w_frac(now_x).h(24.0))
                .child(row().w(2.0).h(24.0).ml(-1.0).fill(ink.ink)),
        );
        for (j, e) in events.iter().enumerate() {
            let x = ((e.at - from) as f32 / span).clamp(0.0, 1.0);
            let marker = row()
                .size(10.0, 10.0)
                .radius(5.0)
                .border(2.0, ink.bg)
                .fill(ink.bar(e.level));
            let text = e.labels.join(" · ");
            track = track.child(
                row()
                    .key(format!("dash-lane-{}-e{j}", a.id))
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h(24.0)
                    .items_center()
                    .child(row().w_frac(x).h(24.0))
                    .child(marker.ml(-5.0))
                    .child(label(text, ty::MICRO, ink.ink).pl(4.0).single_line()),
            );
        }
        let lane = row()
            .w_full()
            .h(24.0)
            .items_center()
            .child(
                row()
                    .w(LANE_NAME_W)
                    .gap(6.0)
                    .items_center()
                    // The full name (Grok Build (Cursor), a truncated Account label) after 400 ms.
                    .help(format!("{} · {}", a.provider.name(), a.label))
                    .help_delay(headroom::kit::TOOLTIP_DELAY_SECS)
                    .child(headroom::kit::provider_badge(a.provider, 14.0, ink.ink))
                    .child(label(a.provider.short_name(), ty::BUTTON, ink.ink).single_line())
                    .child(
                        label(a.label.clone(), ty::SMALL, ink.muted)
                            .shrink()
                            .single_line()
                            .truncate(),
                    ),
            )
            .child(track);
        c = c
            .child(if stale { lane.opacity(0.4) } else { lane })
            .child(row().w_full().h(1.0).fill(ink.hair));
    }
    Some(c)
}

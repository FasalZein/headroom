//! The Dashboard's drawer for one Usage Window: burn chart, projection and Use reset credit.

use super::*;

pub(super) fn window_length(secs: u64) -> String {
    match secs {
        s if s % 86_400 == 0 => format!("{} days", s / 86_400),
        s if s % 3_600 == 0 => format!("{} hours", s / 3_600),
        s => limits::countdown(s as i64),
    }
}

pub(super) fn clock_at(t: i64, h24: bool) -> String {
    Local.timestamp_opt(t, 0).single().map_or_else(String::new, |d| {
        d.format(if h24 { "%a %H:%M" } else { "%a %-I:%M%P" }).to_string()
    })
}

/// "Thu Dec 3" for the chart's x axis.
pub(super) fn day_at(t: i64) -> String {
    Local
        .timestamp_opt(t, 0)
        .single()
        .map_or_else(String::new, |d| d.format("%a %b %-d").to_string())
}

/// The burn chart's day ticks (docs/design.md: x labelled by weekday): the local midnights strictly
/// inside (start, end), thinned to at most 7 evenly stepped ones, each with its weekday ("Mon").
/// A window shorter than a day gets none (its start and refill labels say enough).
pub(super) fn day_ticks<Tz: TimeZone>(start: i64, end: i64, tz: &Tz) -> Vec<(i64, String)>
where
    Tz::Offset: std::fmt::Display,
{
    let Some(first) = tz.timestamp_opt(start, 0).single() else {
        return Vec::new();
    };
    let mut days = Vec::new();
    let mut day = first.date_naive();
    while let Some(next) = day.succ_opt() {
        day = next;
        let Some(t) = day
            .and_hms_opt(0, 0, 0)
            .and_then(|m| tz.from_local_datetime(&m).earliest())
        else {
            continue;
        };
        if t.timestamp() >= end {
            break;
        }
        days.push((t.timestamp(), t.format("%a").to_string()));
        if days.len() > 400 {
            break;
        }
    }
    let step = days.len().div_ceil(7).max(1);
    days.into_iter().step_by(step).collect()
}

/// "At this pace it runs out Sun 22:12, 2d 20h before it refills." / "… lasts until it refills."
pub fn projection_sentence(p: Projection, resets_at: i64, h24: bool) -> String {
    match p {
        Projection::RunsOut { at } => format!(
            "At this pace it runs out {}, {} before it refills.",
            clock_at(at, h24),
            limits::countdown(resets_at - at)
        ),
        Projection::Lasts => "At this pace it lasts until it refills.".into(),
    }
}

pub(super) fn dots(key: &str, from: (f32, f32), to: (f32, f32), step: f32, size: f32, color: rune::Color) -> Vec<El> {
    let len = ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt();
    let n = (len / step).floor() as usize;
    (0..=n)
        .map(|k| {
            let f = if n == 0 { 0.0 } else { k as f32 / n as f32 };
            at(
                row()
                    .key(format!("{key}-{k}"))
                    .size(size, size)
                    .radius(size / 2.0)
                    .fill(color),
                from.0 + (to.0 - from.0) * f - size / 2.0,
                from.1 + (to.1 - from.1) * f - size / 2.0,
            )
        })
        .collect()
}

/// The burn chart: the current window from start to refill, 0–100%, threshold lines at warn and
/// critical, the even-pace diagonal, the used line from history to now and the projection.
pub(super) fn burn_chart(input: &Input, account: &str, w: &UsageWindow, ink: &Ink) -> El {
    let (Some(reset), Some(dur)) = (w.resets_at, w.duration_secs) else {
        return label(
            "This window reports no length, so it has no chart.",
            ty::SMALL,
            ink.muted,
        );
    };
    let start = reset.0 - dur as i64;
    // The plot sits right of a gutter for the y-axis labels (mockup: 100% · 80% · 50% · 0%).
    const PW: f32 = CHART_W - Y_GUTTER;
    let x = |t: i64| ((t - start) as f32 / dur as f32).clamp(0.0, 1.0) * PW;
    let y = |p: f64| CHART_H - (p.clamp(0.0, 100.0) as f32 / 100.0) * CHART_H;
    let t = input.model.thresholds;
    let level = Level::of(w.percent_used.value(), t);
    let color = ink.bar(level);
    let mut c = row().key("dash-burn").w(PW).h(CHART_H);
    for p in [0.0, 50.0, 100.0] {
        c = c.child(at(row().w(PW).h(1.0).fill(ink.hair), 0.0, y(p)));
    }
    let mut axis = col().key("dash-burn-y").w(Y_GUTTER).h(CHART_H);
    let mut ticks = vec![0.0, 50.0, 100.0, f64::from(t.warn())];
    ticks.dedup();
    for p in ticks {
        axis = axis.child(at(
            label(format!("{}%", p.round()), ty::MICRO, ink.muted)
                .w(Y_GUTTER - 6.0)
                .align(Align::End)
                .single_line(),
            0.0,
            (y(p) - 6.0).clamp(-6.0, CHART_H - 8.0),
        ));
    }
    for (k, p) in [f64::from(t.warn()), f64::from(t.critical())].into_iter().enumerate() {
        let mut xs = 0.0;
        while xs < PW {
            c = c.child(at(
                row()
                    .key(format!("dash-burn-th{k}-{xs}"))
                    .w(4.0)
                    .h(1.0)
                    .fill(ink.bar(Level::of(p, t))),
                xs,
                y(p),
            ));
            xs += 8.0;
        }
    }
    c = c.children(dots("dash-burn-even", (0.0, CHART_H), (PW, 0.0), 6.0, 1.5, ink.muted));
    let mut pts: Vec<(f32, f32)> = samples(input, account, &w.id)
        .iter()
        .filter(|s| s.0 >= start && s.0 <= input.now.0)
        .map(|s| (x(s.0), y(s.1)))
        .collect();
    let now = (x(input.now.0), y(w.percent_used.value()));
    pts.push(now);
    if pts.len() == 1 {
        c = c.child(at(
            label(
                "History starts now. Charts fill as Headroom records usage.",
                ty::SMALL,
                ink.muted,
            ),
            8.0,
            8.0,
        ));
    }
    // The shaded area under the used line: 2 pt columns from the line down to 0%.
    let mut xs = 0.0f32;
    while xs <= now.0 {
        let top = pts.windows(2).find(|p| p[0].0 <= xs && xs <= p[1].0).map(|p| {
            let f = if p[1].0 > p[0].0 {
                (xs - p[0].0) / (p[1].0 - p[0].0)
            } else {
                1.0
            };
            p[0].1 + (p[1].1 - p[0].1) * f
        });
        if let Some(top) = top.filter(|t| *t < CHART_H) {
            c = c.child(at(
                row()
                    .key(format!("dash-burn-area-{xs}"))
                    .w(2.0)
                    .h(CHART_H - top)
                    .fill(color.alpha(0.12)),
                xs,
                top,
            ));
        }
        xs += 2.0;
    }
    for (k, pair) in pts.windows(2).enumerate() {
        c = c.children(dots(&format!("dash-burn-used{k}"), pair[0], pair[1], 1.5, 2.0, color));
    }
    if let Some(p) = history::project(w.percent_used.value(), input.now.0, reset.0, dur) {
        let end = match p {
            Projection::RunsOut { at } => (x(at), y(100.0)),
            Projection::Lasts => {
                let elapsed = (input.now.0 - start).max(1) as f64;
                (PW, y(w.percent_used.value() * dur as f64 / elapsed))
            }
        };
        c = c.children(dots("dash-burn-proj", now, end, 5.0, 2.0, color));
    }
    c = c.child(at(row().w(1.0).h(CHART_H).fill(ink.muted), now.0, 0.0));
    // "Now" sits above the plot, centred on the now line, so no line crosses it.
    let now_label = row().key("dash-burn-now").w(PW).h(14.0).child(at(
        label("Now", ty::MICRO, ink.ink).single_line(),
        (now.0 - 10.0).clamp(0.0, PW - 22.0),
        0.0,
    ));
    col()
        .w(CHART_W)
        .gap(4.0)
        .child(row().w(CHART_W).child(row().w(Y_GUTTER)).child(now_label))
        .child(row().w(CHART_W).child(axis).child(c))
        .child({
            // Weekday ticks across the plot, under it.
            let mut ticks = row().key("dash-burn-days").w(PW).h(14.0);
            for (t, day) in day_ticks(start, reset.0, &Local) {
                ticks = ticks.child(at(
                    col()
                        .items_center()
                        .w(28.0)
                        .child(row().w(1.0).h(4.0).fill(ink.muted))
                        .child(label(day, ty::MICRO, ink.muted).single_line()),
                    (x(t) - 14.0).clamp(0.0, PW - 28.0),
                    -4.0,
                ));
            }
            row().w(CHART_W).child(row().w(Y_GUTTER)).child(ticks)
        })
        .child(
            row()
                .w(CHART_W)
                .pl(Y_GUTTER)
                .child(label(day_at(start), ty::MICRO, ink.muted).grow(1.0))
                .child(label(format!("Refills {}", day_at(reset.0)), ty::MICRO, ink.muted)),
        )
        .child(
            row()
                .key("dash-burn-legend")
                .pt(4.0)
                .gap(6.0)
                .items_center()
                .child(row().size(8.0, 8.0).radius(4.0).fill(color))
                .child(label("Used", ty::SMALL, ink.muted).pr(8.0))
                .child(row().w(1.0).h(10.0).fill(ink.muted))
                .child(label("Even pace", ty::SMALL, ink.muted).pr(8.0))
                .child(label("Dashed: projection", ty::SMALL, ink.muted)),
        )
}

/// The row detail drawer (#25) for the selected limit row, over the rail.
pub(super) fn drawer<S: 'static>(input: &Input, account: &str, i: usize, ink: &Ink, actions: &Actions) -> Option<El> {
    let (provider, a) = input
        .model
        .sections
        .iter()
        .flat_map(|s| s.accounts.iter().map(move |a| (s.provider, a)))
        .find(|(_, a)| a.id == account)?;
    let l = a.limits.get(i)?;
    let level = l.level();
    let mut head = format!("{} · {}", provider.name(), a.label);
    if let Some(plan) = &a.plan {
        head.push_str(&format!(" · {plan}"));
    }
    let f = actions.select;
    let back = row_key(account, i);
    let mut c = col()
        .key("dash-drawer")
        .w(DRAWER_W)
        .h_full()
        .fill(ink.raised)
        .px(SECTION)
        .pt(SECTION)
        .gap(space::INSET)
        .scroll(ScrollSpec::default())
        .child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(kit::provider_badge(provider, 13.0, ink.muted))
                .child(
                    label(head, ty::SMALL, ink.muted)
                        .grow(1.0)
                        .shrink()
                        .single_line()
                        .truncate(),
                )
                .child(
                    kit::icon_button("dash-drawer-close", UiIcon::Close, "Close", Look::Rest, ink).on_press_tx(
                        move |_: &mut S, tx: &mut Tx| {
                            f(None);
                            tx.focus(back.clone(), true);
                        },
                    ),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_end()
                .child(flips::<S>(
                    label(
                        l.amount.clone().unwrap_or_else(|| "–".into()),
                        rune::TextStyle::new(32.0, 500.0).lh(36.0).family(ty::FIGURES_FACE),
                        ink.figure(level),
                    )
                    .key("dash-drawer-pct"),
                    l.amount_tip.clone(),
                    Toggle::Amount,
                    actions.flip,
                ))
                .child(
                    label(l.label.clone(), ty::PROVIDER, ink.ink)
                        .key("dash-drawer-label")
                        .pb(5.0)
                        .shrink()
                        .single_line()
                        .truncate(),
                ),
        );
    // Reset Credit panels (docs/design.md, Row detail): the popup's panel, the same stored spend
    // and confirm rules (crates/app/src/reset_spend.rs); a merged row shows one per owning
    // Account, named. While a panel is open (credit list, confirm step, sending, an answer) it
    // sits right under the figure, so the confirm step is in view at any drawer height; closed,
    // its collapsed row sits after the facts as in the mockup.
    let owners = credit_accounts(input, a);
    let named = owners.len() > 1 || owners.first().is_some_and(|o| o.id != a.id);
    let panels: Vec<El> = owners
        .iter()
        .filter(|o| o.can_spend && (o.reset_credits.is_some() || o.spend.is_some()))
        .map(|o| {
            let p = crate::view::credit_el::<S>(o, o.reset_credits, ink, &actions.credit);
            if named {
                col()
                    .w_full()
                    .gap(4.0)
                    .child(label(o.label.clone(), ty::SMALL, ink.muted).single_line())
                    .child(p)
            } else {
                p
            }
        })
        .collect();
    let open = owners.iter().any(|o| o.spend.is_some());
    let mut panels = Some(panels);
    if open {
        c = c.children(panels.take().unwrap_or_default());
    }
    let w = window_of(input, account, &l.window_id);
    if let Some(w) = w {
        if let (Some(r), Some(d)) = (w.resets_at, w.duration_secs)
            && let Some(p) = history::project(w.percent_used.value(), input.now.0, r.0, d)
        {
            c = c.child(
                label(projection_sentence(p, r.0, input.h24), ty::BODY, ink.ink)
                    .key("dash-drawer-projection")
                    .wrap(),
            );
        }
        c = c.child(burn_chart(input, account, w, ink));
    }
    let fact = |k: &str, v: String| {
        row()
            .w_full()
            .h(30.0)
            .items_center()
            .child(label(k.to_owned(), ty::BODY, ink.muted).grow(1.0))
            .child(label(v, ty::FIGURE, ink.ink))
    };
    let mut facts = col().w_full().child(hairline::hairline("dash-drawer-hair", ink));
    facts = facts.child(fact("Pace", l.pace.clone().unwrap_or_else(|| "–".into())));
    facts = facts.child(flips::<S>(
        fact("Refills", l.reset.clone().unwrap_or_else(|| "–".into())).key("dash-drawer-refills"),
        l.reset_tip.clone(),
        Toggle::Reset,
        actions.flip,
    ));
    facts = facts.child(fact(
        "Window",
        w.and_then(|w| w.duration_secs)
            .map_or_else(|| "–".into(), window_length),
    ));
    facts = facts.child(fact(
        "Reset credits",
        a.reset_credits.map_or_else(|| "0".into(), |n| n.to_string()),
    ));
    c = c.child(facts);
    if let Some(p) = panels {
        c = c.children(p);
    }
    Some(c)
}

#[cfg(test)]
mod day_tick_tests {
    use super::*;
    use hegel::TestCase;
    use hegel::generators as gs;

    // Requirement (docs/design.md, burn chart: x labelled by weekday): ticks are UTC midnights
    // strictly inside the window, increasing, evenly stepped, at most 7, each named by its weekday;
    // every day of a window up to 7 days long gets one.
    #[hegel::test(test_cases = 500)]
    fn day_ticks_are_midnights_inside_the_window(tc: TestCase) {
        let start = tc.draw(gs::integers::<i64>().min_value(0).max_value(4_000_000_000));
        let len = tc.draw(gs::integers::<i64>().min_value(1).max_value(60 * 86_400));
        let end = start + len;
        let ticks = day_ticks(start, end, &chrono::Utc);
        let days: Vec<i64> = (start / 86_400 + 1..)
            .map(|d| d * 86_400)
            .take_while(|t| *t < end)
            .collect();
        assert!(ticks.len() <= 7, "{}", ticks.len());
        assert_eq!(ticks.is_empty(), days.is_empty());
        if days.len() <= 7 {
            assert_eq!(ticks.iter().map(|t| t.0).collect::<Vec<_>>(), days);
        }
        for (t, name) in &ticks {
            assert!(days.contains(t), "{t} not a midnight inside ({start}, {end})");
            let want = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][(t / 86_400 % 7) as usize];
            assert_eq!(name, want);
        }
        let gaps: Vec<i64> = ticks.windows(2).map(|w| w[1].0 - w[0].0).collect();
        assert!(gaps.windows(2).all(|g| g[0] == g[1]), "uneven {gaps:?}");
    }
}

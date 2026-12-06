//! The Dashboard's right rail: next resets, next renewals and the calendar.

use super::*;

pub(super) fn rail_list(key: &str, title: &str, rows: &[RailRow], empty: &str, ink: &Ink) -> El {
    let mut c = col()
        .key(key.to_owned())
        .w_full()
        .gap(0.0)
        .child(
            label(title.to_owned(), ty::PROVIDER, ink.ink)
                .key(format!("{key}-title"))
                .pb(6.0),
        )
        .child(hairline::hairline(&format!("{key}-hair"), ink));
    if rows.is_empty() {
        c = c.child(
            label(empty.to_owned(), ty::BODY, ink.muted)
                .key(format!("{key}-empty"))
                .h(32.0)
                .items_center(),
        );
    }
    for (i, r) in rows.iter().enumerate() {
        c = c.child(
            row()
                .key(format!("{key}-{i}"))
                .w_full()
                .h(32.0)
                .items_center()
                .gap(space::ITEM)
                .child(
                    label(r.name.clone(), ty::BODY, ink.ink)
                        .key(format!("{key}-{i}-name"))
                        .grow(1.0)
                        .shrink()
                        .single_line()
                        .truncate(),
                )
                .child(
                    label(
                        r.figure.clone(),
                        if r.level == Level::Critical {
                            ty::FIGURE_CRIT
                        } else {
                            ty::FIGURE
                        },
                        ink.figure(r.level),
                    )
                    .key(format!("{key}-{i}-fig"))
                    .single_line(),
                ),
        );
    }
    c
}

/// The local calendar day of a unix time.
pub(super) fn local_day(t: UnixTime) -> Option<CivilDate> {
    let d = Local.timestamp_opt(t.0, 0).single()?.date_naive();
    CivilDate::new(d.year(), d.month() as u8, d.day() as u8).ok()
}

/// Refill and renewal marks of the shown Accounts between `from` and `to`: each current Window
/// Reset in its window's state (local day), and every occurrence of each Renewal Date schedule.
pub fn calendar_marks(input: &Input, from: CivilDate, to: CivilDate) -> Vec<(CivilDate, Mark)> {
    let Some(s) = input.shown else { return Vec::new() };
    let mut out = Vec::new();
    for a in &s.accounts {
        if let AccountStatus::Ok(r) = &a.status {
            for w in r.current_windows(input.now) {
                if let Some(d) = w.resets_at.and_then(local_day) {
                    out.push((
                        d,
                        Mark::Refill(Level::of(w.percent_used.value(), input.model.thresholds)),
                    ));
                }
            }
        }
    }
    for (id, sched) in input.schedules {
        if s.accounts.iter().any(|a| a.id == *id) {
            out.extend(
                calendar::occurrences(*sched, from, to)
                    .into_iter()
                    .map(|d| (d, Mark::Renewal)),
            );
        }
    }
    out
}

pub(super) fn mark_el(m: Mark, ink: &Ink) -> El {
    match m {
        Mark::Refill(level) => row().size(5.0, 5.0).radius(2.5).fill(ink.bar(level)),
        // The renewal diamond: an outlined square turned 45°.
        Mark::Renewal => row()
            .size(5.0, 5.0)
            .border(1.2, ink.ink)
            .rotate(std::f32::consts::FRAC_PI_4),
    }
}

/// The month calendar (#26): today's month, Monday first, up to 3 marks a day, today in `sel`.
pub(super) fn calendar_el(input: &Input, ink: &Ink) -> El {
    let (y, m) = calendar::month_of(input.today);
    let grid = calendar::month_grid(y, m);
    let marks = match (grid.first(), grid.last()) {
        (Some(f), Some(l)) => calendar_marks(input, f.date, l.date),
        _ => Vec::new(),
    };
    let placed = calendar::place(&grid, &marks);
    let title = NaiveDate::from_ymd_opt(y, u32::from(m), 1).map_or_else(String::new, |d| d.format("%B %Y").to_string());
    let mut c = col()
        .key("dash-calendar")
        .w_full()
        .child(label(title, ty::PROVIDER, ink.ink).key("dash-cal-title").pb(8.0));
    let mut head = row().w_full();
    for d in ["M", "T", "W", "T", "F", "S", "S"] {
        head = head.child(label(d, ty::MICRO, ink.muted).w(DAY_W).align(Align::Center));
    }
    c = c.child(head.pb(4.0));
    for (wk, week) in grid.chunks(7).enumerate() {
        let mut r = row().key(format!("dash-cal-w{wk}")).w_full();
        for (i, cell) in week.iter().enumerate() {
            let idx = wk * 7 + i;
            let today = cell.date == input.today;
            let color = if today {
                ink.fill_t
            } else if cell.in_month {
                ink.ink
            } else {
                ink.faint
            };
            let style = if today { TODAY } else { ty::BODY };
            let mut dots = row().h(5.0).gap(2.0).justify_center();
            for mk in &placed[idx] {
                dots = dots.child(mark_el(*mk, ink));
            }
            let mut day = col()
                .key(format!("dash-cal-d{idx}"))
                .w(DAY_W)
                .h(34.0)
                .radius(6.0)
                .items_center()
                .justify_center()
                .gap(3.0)
                .child(label(cell.date.day().to_string(), style, color))
                .child(dots);
            if today {
                day = day.fill(ink.sel);
            }
            r = r.child(day);
        }
        c = c.child(r);
    }
    c
}

pub(super) fn rail_el(input: &Input, rail: Option<&Rail>, ink: &Ink) -> El {
    let mut c = col()
        .key("dash-rail")
        .w(RAIL_W)
        .h_full()
        .px(SECTION)
        .pt(SECTION)
        .pb(SECTION)
        .gap(SECTION)
        .scroll(ScrollSpec::default());
    match rail {
        None => {
            for i in 0..3 {
                c = c.child(hairline::skeleton(
                    &format!("dash-rail-skel-{i}"),
                    RAIL_W - 2.0 * SECTION,
                    80.0,
                    ink,
                ));
            }
        }
        Some(r) => {
            c = c
                .child(calendar_el(input, ink))
                .child(
                    col()
                        .key("dash-status")
                        .w_full()
                        .child(label("Accounts", ty::PROVIDER, ink.ink).pb(6.0))
                        .child(hairline::hairline("dash-status-hair", ink))
                        .child(
                            label(status_line(&r.status), ty::BODY, ink.muted)
                                .key("dash-status-line")
                                .pt(8.0)
                                .wrap(),
                        ),
                )
                .child(rail_list(
                    "dash-tightest",
                    "Tightest limits",
                    &r.tightest,
                    "No current limits",
                    ink,
                ))
                .child(rail_list(
                    "dash-refills",
                    "Next refills",
                    &r.refills,
                    "No refill times reported",
                    ink,
                ))
                .child(rail_list(
                    "dash-renewals",
                    "Renewals",
                    &r.renewals,
                    "No Renewal Dates set",
                    ink,
                ));
        }
    }
    c
}

//! The Dashboard's right rail: Accounts by status, tightest limits and next refills.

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

pub(super) fn rail_el(rail: Option<&Rail>, ink: &Ink) -> El {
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
                ));
        }
    }
    c
}

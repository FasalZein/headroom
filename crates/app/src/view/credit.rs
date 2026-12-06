//! The Reset Credit row and its inline confirm panel, shared by the popup and the Dashboard drawer.

use super::*;

/// The Reset Credit row (docs/design.md, Reset credit): collapsed "N reset credits ▸"; expanded,
/// one row per credit (kind, expiry, Use), Use opening that credit's inline confirm step.
pub fn credit_el<S: 'static>(a: &AccountView, n: Option<u32>, ink: &Ink, actions: &CreditActions) -> El {
    let k = &a.id;
    let count_of = |n: u32| match n {
        1 => "1 reset credit".to_owned(),
        n => format!("{n} reset credits"),
    };
    let count = match n {
        Some(n) => count_of(n),
        None => "No reset credits left".to_owned(),
    };
    // The collapsed "N reset credits ▸" row (and its expanded "▾" form): a press toggles the
    // one-row-per-credit list.
    let toggle = |text_: String, open: bool| {
        row()
            .key(format!("acct-{k}-credits"))
            .w_full()
            .mt(6.0)
            .h(24.0)
            .radius(space::RADIUS_CONTROL)
            .hover_fill(ink.btn_h)
            .items_center()
            .role("button")
            .label(format!("{text_}, {}", if open { "collapse" } else { "expand" }))
            .child(
                label(
                    format!("{text_} {}", if open { "▾" } else { "▸" }),
                    ty::SMALL,
                    ink.muted,
                )
                .single_line(),
            )
    };
    let panel = |q: &str| {
        col()
            .key(format!("acct-{k}-confirm"))
            .w_full()
            .mt(6.0)
            .px(12.0)
            .py(12.0)
            .gap(space::ITEM)
            .radius(8.0)
            .fill(ink.btn)
            .role("alertdialog")
            .label("Confirm reset".to_owned())
            .child(label(q.to_owned(), ty::BODY, ink.ink).wrap())
    };
    let actions_row = || {
        row()
            .key(format!("acct-{k}-confirm-acts"))
            .w_full()
            .gap(space::ITEM)
            .items_center()
    };
    match &a.spend {
        None if a.can_spend && n.is_some() => press_id::<S>(toggle(count, false), actions.use_credit, k),
        None => row()
            .key(format!("acct-{k}-credits"))
            .w_full()
            .pt(6.0)
            .items_center()
            .child(label(count, ty::SMALL, ink.muted).grow(1.0).single_line()),
        Some(SpendView::Listing) => row()
            .key(format!("acct-{k}-credits"))
            .w_full()
            .pt(6.0)
            .h(30.0)
            .items_center()
            .child(label("Checking reset credits…", ty::SMALL, ink.muted).single_line()),
        Some(SpendView::Held { text }) => col()
            .key(format!("acct-{k}-confirm"))
            .w_full()
            .mt(6.0)
            .px(12.0)
            .py(12.0)
            .gap(space::ITEM)
            .radius(8.0)
            .fill(ink.btn)
            .role("alertdialog")
            .label("Previous reset".to_owned())
            .child(
                label(text.clone(), ty::BODY, ink.ink)
                    .key(format!("acct-{k}-held"))
                    .wrap(),
            )
            .child(actions_row().child(row().grow(1.0)).child(press_id::<S>(
                button_primary(&format!("acct-{k}-try-again"), "Try again", ink),
                actions.retry,
                k,
            ))),
        Some(SpendView::Credits { rows, confirm }) => {
            let n = u32::try_from(rows.len()).unwrap_or(u32::MAX);
            let mut list = col().key(format!("acct-{k}-credit-list")).w_full().child(press_id::<S>(
                toggle(count_of(n), true),
                actions.collapse,
                k,
            ));
            for (i, r) in rows.iter().enumerate() {
                let select = actions.select;
                let id = k.clone();
                let what = match &r.expires {
                    Some(e) => format!("{} reset, expires {e}", r.kind),
                    None => format!("{} reset, no expiry", r.kind),
                };
                let mut line = row()
                    .key(format!("acct-{k}-credit-{i}"))
                    .w_full()
                    .h(26.0)
                    .pl(12.0)
                    .gap(space::ITEM)
                    .items_center()
                    .child(
                        label(what, ty::SMALL, ink.muted)
                            .grow(1.0)
                            .shrink()
                            .single_line()
                            .truncate(),
                    );
                if confirm.is_none() {
                    line = line.child(
                        hairline::button_sm(&format!("acct-{k}-use-{i}"), "Use", ink)
                            .on_press_tx(move |_: &mut S, _: &mut Tx| select(&id, i)),
                    );
                }
                list = list.child(line);
                if let Some((_, q)) = confirm.as_ref().filter(|(c, _)| *c == i) {
                    list = list.child(
                        panel(q).child(
                            actions_row()
                                .child(row().grow(1.0))
                                .child(press_id::<S>(
                                    hairline::button_sm(&format!("acct-{k}-cancel"), "Cancel", ink),
                                    actions.cancel,
                                    k,
                                ))
                                .child(press_id::<S>(
                                    button_primary(&format!("acct-{k}-reset-now"), "Reset now", ink),
                                    actions.confirm,
                                    k,
                                )),
                        ),
                    );
                }
            }
            list
        }
        Some(SpendView::Resetting { question }) => panel(question).child(
            actions_row()
                .child(row().grow(1.0))
                .child(hairline::button_sm(&format!("acct-{k}-cancel"), "Cancel", ink).opacity(0.45))
                .child(button_primary(&format!("acct-{k}-resetting"), "Resetting…", ink).opacity(0.45)),
        ),
        Some(SpendView::Failed { question, error }) => panel(question)
            .child(
                label(error.clone(), ty::SMALL, ink.crit_t)
                    .key(format!("acct-{k}-spend-error"))
                    .wrap(),
            )
            .child(
                actions_row()
                    .child(row().grow(1.0))
                    .child(press_id::<S>(
                        hairline::button_sm(&format!("acct-{k}-cancel"), "Cancel", ink),
                        actions.cancel,
                        k,
                    ))
                    .child(press_id::<S>(
                        button_primary(&format!("acct-{k}-try-again"), "Try again", ink),
                        actions.retry,
                        k,
                    )),
            ),
        Some(SpendView::Done { text: t }) | Some(SpendView::Refused { text: t }) => {
            let color = if matches!(a.spend, Some(SpendView::Refused { .. })) {
                ink.crit_t
            } else {
                ink.muted
            };
            col()
                .key(format!("acct-{k}-credits"))
                .w_full()
                .pt(6.0)
                .gap(4.0)
                .child(
                    row()
                        .key(format!("acct-{k}-spend-result"))
                        .w_full()
                        .items_center()
                        .gap(space::ITEM)
                        .child(label(t.clone(), ty::SMALL, color).grow(1.0).shrink().wrap())
                        .child(press_id::<S>(
                            hairline::button_sm(&format!("acct-{k}-ok"), "OK", ink),
                            actions.cancel,
                            k,
                        )),
                )
                .child(
                    label(count, ty::SMALL, ink.muted)
                        .key(format!("acct-{k}-credit-count"))
                        .single_line(),
                )
        }
    }
}

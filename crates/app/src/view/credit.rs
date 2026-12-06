//! The Reset Credit row and its inline confirm panel, shared by the popup and the Dashboard drawer.

use super::*;

/// The Reset Credit row and its inline confirm panel (docs/design.md, Reset credit). `use_label`
/// names the button that opens the panel ("Use credit" in the popup, "Use reset credit" in the
/// Dashboard drawer).
pub fn credit_el<S: 'static>(
    a: &AccountView,
    n: Option<u32>,
    use_label: &str,
    ink: &Ink,
    actions: &CreditActions,
) -> El {
    let k = &a.id;
    let count = match n {
        Some(1) => "1 reset credit".to_owned(),
        Some(n) => format!("{n} reset credits"),
        None => "No reset credits left".to_owned(),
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
        None => {
            let r = row()
                .key(format!("acct-{k}-credits"))
                .w_full()
                .pt(6.0)
                .items_center()
                .child(label(count, ty::SMALL, ink.muted).grow(1.0).single_line());
            if a.can_spend && n.is_some() {
                r.child(press_id::<S>(
                    hairline::button_sm(&format!("acct-{k}-use-credit"), use_label, ink),
                    actions.use_credit,
                    k,
                ))
            } else {
                r
            }
        }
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
        Some(SpendView::Armed {
            question,
            kinds,
            selected,
        }) => panel(question).child(
            actions_row()
                .children(kinds.iter().enumerate().map(|(i, name)| {
                    let select = actions.select;
                    let id = k.clone();
                    let chip = hairline::button_sm(&format!("acct-{k}-kind-{i}"), name, ink);
                    let chip = if i == *selected { chip.fill(ink.sel) } else { chip };
                    chip.on_press_tx(move |_: &mut S, _: &mut Tx| select(&id, i))
                }))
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

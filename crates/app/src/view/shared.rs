//! What the popup and the Dashboard share: the press helpers, the primary button, and the copy and
//! button of the header states (first fetch, no accounts, all under the warn threshold).

use super::*;

/// The first-fetch state's title and sub line (docs/design.md, States).
pub(crate) const FIRST_FETCH: &str = "Checking accounts…";
pub(crate) const FIRST_FETCH_SUB: &str = "This takes a few seconds the first time.";
/// An Account that reported neither a Usage Window nor a balance.
pub(crate) const NO_WINDOWS: &str = "No Usage Windows reported";

/// The header title when no limit is at or over the warn threshold.
pub(crate) fn all_under(t: AlertThresholds) -> String {
    format!("All limits under {}%", t.warn())
}

pub(crate) fn press_id<S: 'static>(el: El, f: fn(&str), id: &str) -> El {
    let id = id.to_owned();
    el.on_press_tx(move |_: &mut S, _: &mut Tx| f(&id))
}

/// The no-accounts state's copy, shared by the popup and the Dashboard (docs/design.md, States).
pub const NO_ACCOUNTS: &str = "No accounts yet";
pub const NO_ACCOUNTS_SUB: &str = "Headroom found no logins on this Mac. Add an account to see its limits.";

/// The no-accounts state's one primary button: opens Settings with the Add account sheet.
pub fn add_account_button(key: &str, ink: &Ink) -> El {
    button_primary(key, "Add account", ink)
}

/// The one primary button (confirm panel, no-accounts state): `pri` fill, `pri-ink` label.
pub(crate) fn button_primary(key: &str, text_: &str, ink: &Ink) -> El {
    row()
        .key(key.to_owned())
        .h(24.0)
        .px(10.0)
        .radius(space::RADIUS_CONTROL)
        .fill(ink.pri)
        .items_center()
        .role("button")
        .label(text_.to_owned())
        .child(label(text_.to_owned(), ty::BUTTON, ink.pri_ink).single_line())
}

pub(crate) fn press<S: 'static>(el: El, f: fn()) -> El {
    el.on_press_tx(move |_: &mut S, _: &mut Tx| f())
}

pub(crate) fn close_after<S: 'static>(el: El, f: fn()) -> El {
    el.on_press_tx(move |_: &mut S, tx: &mut Tx| {
        tx.close_window();
        f();
    })
}

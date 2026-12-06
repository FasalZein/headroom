//! Interactions the popup and the Dashboard share (OpenUsage parity, docs/spec.md): the display
//! toggles (click a reset time, click an amount, Privacy Mode, Default Tab, Unify Accounts), the
//! right-click menus of a Provider, an Account and a limit, and the Privacy Mode redaction of the
//! shared view model. Pure apart from `toggle_saved` (one store read and write) and `popup_menu`
//! (a Rune menu value; nothing is shown until a view hands it to `Tx::popup_menu`).

use crate::privacy;
use headroom_core::display::{DefaultTab, DisplayPrefs};
use headroom_core::{ProviderId, Store, StoreError};

/// One user action that changes the display preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    /// Click any reset time: every row on both tabs flips countdown <-> exact time.
    Reset,
    /// Click any amount: every row flips used <-> left.
    Amount,
    /// The manual Privacy Mode switch (popup footer menu, Settings > General).
    Privacy,
    /// The popup's segmented control remembers the chosen tab (Default Tab).
    Tab(DefaultTab),
    /// Unify accounts on or off for a Provider (Claude, Codex only).
    Unify(ProviderId, bool),
}

/// The preferences after `t`; a Unify toggle for a Provider that cannot be unified changes nothing.
pub fn apply(p: DisplayPrefs, t: Toggle) -> DisplayPrefs {
    let mut p = p;
    match t {
        Toggle::Reset => p.reset = p.reset.toggled(),
        Toggle::Amount => p.amount = p.amount.toggled(),
        Toggle::Privacy => p.privacy_mode = !p.privacy_mode,
        Toggle::Tab(tab) => p.default_tab = tab,
        Toggle::Unify(provider, on) => {
            p.unify.set(provider, on);
        }
    }
    p
}

/// Reads the stored preferences, applies `t`, saves and returns them (the toggles persist).
pub fn toggle_saved(store: &Store, t: Toggle) -> Result<DisplayPrefs, StoreError> {
    let p = apply(store.display_prefs()?, t);
    store.save_display_prefs(&p)?;
    Ok(p)
}

/// An Account name as every view model shows it: `privacy::MASK` while Privacy Mode is on
/// (owner decision: a manual switch on all OSes, no screen-share detection), else as stored.
pub fn shown_name(name: &str, prefs: &DisplayPrefs) -> String {
    privacy::redact(name, prefs.privacy_mode, false)
}

/// A name on a shared card: never an e-mail, and masked while Privacy Mode is on.
pub fn card_name(name: &str, prefs: &DisplayPrefs) -> String {
    privacy::redact(name, prefs.privacy_mode, true)
}

/// One row of a right-click menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry<A> {
    Item { action: A, title: String },
    Separator,
}

fn item<A>(action: A, title: impl Into<String>) -> Entry<A> {
    Entry::Item {
        action,
        title: title.into(),
    }
}

/// Provider section header menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderAction {
    Refresh,
    /// Settings > Accounts.
    ManageAccounts,
    /// Unify accounts on (true) or off.
    Unify(bool),
}

/// Refresh, Manage accounts…, and for Claude and Codex the Unify switch.
pub fn provider_menu(provider: ProviderId, prefs: &DisplayPrefs) -> Vec<Entry<ProviderAction>> {
    let mut m = vec![
        item(ProviderAction::Refresh, "Refresh"),
        item(ProviderAction::ManageAccounts, "Manage accounts…"),
    ];
    if headroom_core::display::Unify::PROVIDERS.contains(&provider) {
        let on = prefs.unify.unifies(provider);
        m.push(Entry::Separator);
        m.push(item(
            ProviderAction::Unify(!on),
            if on {
                "Show accounts separately"
            } else {
                "Unify accounts"
            },
        ));
    }
    m
}

/// How an Account signs in again, if Headroom can do it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relogin {
    /// Headroom's own sign-in (browser or device code).
    SignIn,
    /// An API-key Account: enter a new key.
    ReplaceKey,
    /// A Detected or Proxy Hub Account: signed in elsewhere.
    None,
}

/// Account header menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountAction {
    Refresh,
    Rename,
    /// Pin (true) or unpin to the menu bar.
    Pin(bool),
    SignInAgain,
    ReplaceKey,
    /// Copies the Account's card as a PNG (e-mails left out).
    ShareScreenshot,
    Hide,
    /// Asks to confirm before removing.
    Remove,
}

/// What the Account menu needs to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountMenu {
    pub pinned: bool,
    pub relogin: Relogin,
    /// Only Accounts signed in inside Headroom can be removed (a Detected one would come back).
    pub removable: bool,
    /// Share screenshot needs the card renderer (false where it is unavailable).
    pub can_share: bool,
    /// A merged card (Unify Accounts): no stored Account, so no Rename, Pin, Hide or sign-in; the
    /// Provider menu turns Unify off.
    pub merged: bool,
}

pub fn account_menu(a: AccountMenu) -> Vec<Entry<AccountAction>> {
    if a.merged {
        let mut m = vec![item(AccountAction::Refresh, "Refresh")];
        if a.can_share {
            m.push(item(AccountAction::ShareScreenshot, "Share screenshot"));
        }
        return m;
    }
    let mut m = vec![
        item(AccountAction::Refresh, "Refresh"),
        item(AccountAction::Rename, "Rename…"),
        item(
            AccountAction::Pin(!a.pinned),
            if a.pinned {
                "Unpin from menu bar"
            } else {
                "Pin to menu bar"
            },
        ),
    ];
    match a.relogin {
        Relogin::SignIn => m.push(item(AccountAction::SignInAgain, "Sign in again")),
        Relogin::ReplaceKey => m.push(item(AccountAction::ReplaceKey, "Replace key…")),
        Relogin::None => {}
    }
    if a.can_share {
        m.push(item(AccountAction::ShareScreenshot, "Share screenshot"));
    }
    m.push(Entry::Separator);
    m.push(item(AccountAction::Hide, "Hide"));
    if a.removable {
        m.push(item(AccountAction::Remove, "Remove…"));
    }
    m
}

/// Limit row menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitAction {
    /// Pin (true) or unpin the limit to the Priority tab's Pinned section.
    Pin(bool),
    /// Hide the limit from both popup tabs (and unpin it). Settings > Accounts > More > Show hidden
    /// limits brings it back.
    Hide,
}

/// The stored (pinned, hidden) of a limit whose hidden flag is `hidden`, after `action`: hiding a pinned limit unpins it
/// (upstream dashboard.md "Hiding a pinned metric unpins it").
pub fn limit_after(hidden: bool, action: LimitAction) -> (bool, bool) {
    match action {
        LimitAction::Pin(on) => (on, hidden),
        LimitAction::Hide => (false, true),
    }
}

pub fn limit_menu(pinned: bool) -> Vec<Entry<LimitAction>> {
    vec![
        item(
            LimitAction::Pin(!pinned),
            if pinned {
                "Unpin from Priority"
            } else {
                "Pin to Priority"
            },
        ),
        item(LimitAction::Hide, "Hide"),
    ]
}

/// The Rune popup menu of `entries`; item ids are entry indexes, read back with `picked`.
pub fn popup_menu<A>(entries: &[Entry<A>]) -> rune::PopupMenu {
    entries
        .iter()
        .enumerate()
        .fold(rune::PopupMenu::new(), |m, (i, e)| match e {
            Entry::Item { title, .. } => m.item(rune::PopupItem::new(i.to_string(), title.clone())),
            Entry::Separator => m.separator(),
        })
}

/// The action of the item id Rune reported (`popup_menu`'s ids); None for a dismissed menu.
pub fn picked<A: Copy>(entries: &[Entry<A>], id: Option<&str>) -> Option<A> {
    match entries.get(id?.parse::<usize>().ok()?)? {
        Entry::Item { action, .. } => Some(*action),
        Entry::Separator => None,
    }
}

#[cfg(test)]
mod tests;

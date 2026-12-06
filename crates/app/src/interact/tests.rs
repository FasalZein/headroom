use super::*;
use headroom_core::display::{AmountDisplay, ResetDisplay, Unify};
use hegel::TestCase;
use hegel::generators as gs;

fn draw_prefs(tc: &TestCase) -> DisplayPrefs {
    DisplayPrefs {
        reset: tc.draw(gs::sampled_from(vec![ResetDisplay::Countdown, ResetDisplay::ExactTime])),
        amount: tc.draw(gs::sampled_from(vec![AmountDisplay::Used, AmountDisplay::Left])),
        default_tab: tc.draw(gs::sampled_from(vec![DefaultTab::Priority, DefaultTab::AllUsage])),
        privacy_mode: tc.draw(gs::booleans()),
        unify: Unify {
            claude: tc.draw(gs::booleans()),
            codex: tc.draw(gs::booleans()),
        },
    }
}

const PROVIDERS: [ProviderId; 4] = [
    ProviderId::Claude,
    ProviderId::Codex,
    ProviderId::Cursor,
    ProviderId::Zai,
];

// Requirement (docs/spec.md, Display preferences; OpenUsage click-to-flip): a reset or amount
// click flips exactly that preference and a second click restores it; Privacy Mode likewise;
// nothing else changes.
#[hegel::test(test_cases = 500)]
fn a_flip_changes_one_preference_and_twice_restores_it(tc: TestCase) {
    let p = draw_prefs(&tc);
    let t = tc.draw(gs::sampled_from(vec![Toggle::Reset, Toggle::Amount, Toggle::Privacy]));
    let q = apply(p, t);
    assert_ne!(q, p);
    assert_eq!(apply(q, t), p);
    let mut back = q;
    match t {
        Toggle::Reset => back.reset = p.reset,
        Toggle::Amount => back.amount = p.amount,
        _ => back.privacy_mode = p.privacy_mode,
    }
    assert_eq!(back, p, "only the toggled field changed");
}

// Requirement (Unify Accounts: Claude and Codex only): a Unify toggle sets that Provider's
// switch and touches nothing else; other Providers change nothing.
#[hegel::test(test_cases = 300)]
fn unify_sets_only_unifiable_providers(tc: TestCase) {
    let p = draw_prefs(&tc);
    let provider = tc.draw(gs::sampled_from(PROVIDERS.to_vec()));
    let on = tc.draw(gs::booleans());
    let q = apply(p, Toggle::Unify(provider, on));
    let unifiable = Unify::PROVIDERS.contains(&provider);
    assert_eq!(q.unify.unifies(provider), on && unifiable);
    let mut back = q;
    back.unify = p.unify;
    assert_eq!(back, p);
    for other in Unify::PROVIDERS.into_iter().filter(|o| *o != provider) {
        assert_eq!(q.unify.unifies(other), p.unify.unifies(other));
    }
}

// Requirement (toggles persist): a toggle written through the store reads back after reopening.
#[test]
fn toggles_persist_in_the_store() {
    let dir = std::env::temp_dir().join(format!("headroom-interact-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("state.sqlite3");
    let _ = std::fs::remove_file(&path);
    let store = Store::open(&path).expect("open");
    let before = store.display_prefs().expect("prefs");
    toggle_saved(&store, Toggle::Reset).expect("reset");
    toggle_saved(&store, Toggle::Privacy).expect("privacy");
    drop(store);
    let after = Store::open(&path).expect("reopen").display_prefs().expect("prefs");
    assert_eq!(after.reset, before.reset.toggled());
    assert!(after.privacy_mode != before.privacy_mode);
    assert_eq!(after.amount, before.amount);
    std::fs::remove_dir_all(&dir).expect("clean up");
}

// Requirement (Privacy Mode, owner decision: manual switch): while on, no name is shown at all;
// off, names show as stored; a shared card never holds an e-mail.
#[hegel::test(test_cases = 300)]
fn privacy_mode_hides_every_name(tc: TestCase) {
    let mut p = draw_prefs(&tc);
    let name = tc.draw(gs::text().max_size(30));
    p.privacy_mode = true;
    assert_eq!(shown_name(&name, &p), privacy::MASK);
    assert_eq!(card_name(&name, &p), privacy::MASK);
    p.privacy_mode = false;
    assert_eq!(shown_name(&name, &p), name);
    assert!(!card_name(&format!("{name} a@b.io"), &p).contains('@'));
}

// Requirement (right-click menus): every menu item id maps back to its own action, separators and
// dismissal to none.
#[hegel::test(test_cases = 300)]
fn menu_ids_map_back_to_their_actions(tc: TestCase) {
    let p = draw_prefs(&tc);
    let provider = tc.draw(gs::sampled_from(PROVIDERS.to_vec()));
    let entries = provider_menu(provider, &p);
    assert_eq!(picked(&entries, None), None);
    for (i, e) in entries.iter().enumerate() {
        let got = picked(&entries, Some(&i.to_string()));
        match e {
            Entry::Item { action, .. } => assert_eq!(got, Some(*action)),
            Entry::Separator => assert_eq!(got, None),
        }
    }
    let has_unify = entries.iter().any(|e| {
        matches!(
            e,
            Entry::Item {
                action: ProviderAction::Unify(_),
                ..
            }
        )
    });
    assert_eq!(has_unify, Unify::PROVIDERS.contains(&provider));
    let a = AccountMenu {
        pinned: tc.draw(gs::booleans()),
        relogin: tc.draw(gs::sampled_from(vec![
            Relogin::SignIn,
            Relogin::ReplaceKey,
            Relogin::None,
        ])),
        removable: tc.draw(gs::booleans()),
        can_share: tc.draw(gs::booleans()),
        merged: tc.draw(gs::booleans()),
    };
    let entries = account_menu(a);
    let actions: Vec<AccountAction> = (0..entries.len())
        .filter_map(|i| picked(&entries, Some(&i.to_string())))
        .collect();
    assert_eq!(actions.contains(&AccountAction::ShareScreenshot), a.can_share);
    // Requirement (review P1 view/popup.rs:147): a merged card (Unify) is no stored Account, so its
    // menu offers only what acts on the card: Refresh and Share screenshot.
    if a.merged {
        let mut want = vec![AccountAction::Refresh];
        if a.can_share {
            want.push(AccountAction::ShareScreenshot);
        }
        assert_eq!(actions, want);
        return;
    }
    assert!(actions.contains(&AccountAction::Pin(!a.pinned)));
    assert_eq!(actions.contains(&AccountAction::Remove), a.removable);
    assert_eq!(
        actions.contains(&AccountAction::SignInAgain),
        a.relogin == Relogin::SignIn
    );
    assert_eq!(
        actions.contains(&AccountAction::ReplaceKey),
        a.relogin == Relogin::ReplaceKey
    );
    assert_eq!(picked(&entries, Some("x")), None);
}

// Requirement (review P1 interact.rs:171; upstream dashboard.md "Hiding a pinned metric unpins it"):
// Hide always leaves the limit hidden and unpinned; Pin sets only the pin and keeps hidden as it was.
#[hegel::test(test_cases = 100)]
fn hide_unpins_and_pin_keeps_visibility(tc: TestCase) {
    let (hidden, on) = (tc.draw(gs::booleans()), tc.draw(gs::booleans()));
    assert_eq!(limit_after(hidden, LimitAction::Hide), (false, true));
    assert_eq!(limit_after(hidden, LimitAction::Pin(on)), (on, hidden));
}

// Requirement (limit menu: pins go to the Priority tab, not the menu bar; popup and Dashboard
// share this builder): the pin item names Priority.
#[test]
fn limit_menu_pins_to_priority() {
    for pinned in [false, true] {
        let titles: Vec<String> = limit_menu(pinned)
            .into_iter()
            .filter_map(|e| match e {
                Entry::Item { title, .. } => Some(title),
                Entry::Separator => None,
            })
            .collect();
        let want = if pinned {
            "Unpin from Priority"
        } else {
            "Pin to Priority"
        };
        assert_eq!(titles, [want, "Hide"]);
    }
}

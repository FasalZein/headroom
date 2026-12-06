//! Property tests (Hegel) for what the Settings window stores (tickets #22, #23): the Pinned
//! Accounts (at most 3, a 4th refused with "Unpin one first", pin order) and the Account order a
//! drag sets, which survives a reopen.

use std::sync::atomic::{AtomicU64, Ordering};

use headroom_core::{AccountId, AccountRecord, AccountSource, PinRefused, ProviderId, Store};
use hegel::TestCase;
use hegel::generators as gs;

// Requirement (owner 2026-12-06, docs/design.md Tray): Pinned Accounts are pinned and unpinned
// one by one, at most 3; a 4th pin is refused ("Unpin one first"); the pin order is the order
// they were pinned; none pinned is allowed; a removed Account leaves the pins; pins survive a
// reopen. Oracle: a list model of the taps.
#[hegel::test(test_cases = 300)]
fn pins_keep_at_most_three_in_pin_order(tc: TestCase) {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "headroom-pins-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("state.sqlite3");
    let store = Store::open_for_tests(&path).expect("open");
    let ids: Vec<AccountId> = (0..5).map(|i| AccountId::new(format!("codex:a{i}"))).collect();
    for id in &ids {
        store
            .save_account(&AccountRecord {
                id: id.clone(),
                provider: ProviderId::Codex,
                source: AccountSource::SignedIn,
                label: id.to_string(),
                hidden: false,
            })
            .expect("save");
    }
    let mut live = ids.clone();
    let mut model: Vec<AccountId> = Vec::new();
    let steps = tc.draw(
        gs::vecs(gs::tuples3(
            gs::integers::<usize>().max_value(4),
            gs::booleans(),
            gs::integers::<u8>().max_value(9),
        ))
        .max_size(20),
    );
    for (i, on, remove) in steps {
        let id = ids[i].clone();
        if !live.contains(&id) {
            continue;
        }
        if remove == 0 {
            store.remove_account(&id).expect("remove");
            live.retain(|x| *x != id);
            model.retain(|x| *x != id);
        } else {
            let got = store.set_pinned(&id, on).expect("pin");
            match (on, model.contains(&id)) {
                // docs/spec.md: "Up to 3 Accounts are pinned" (the documented cap, not the constant).
                (true, false) if model.len() >= 3 => {
                    assert_eq!(got, Err(PinRefused::Full), "{model:?} + {id}")
                }
                (true, false) => {
                    assert_eq!(got, Ok(()));
                    model.push(id);
                }
                (false, true) => {
                    assert_eq!(got, Ok(()));
                    model.retain(|x| *x != id);
                }
                _ => assert_eq!(got, Ok(())),
            }
        }
        assert_eq!(store.pinned_accounts().expect("pins"), model);
    }
    drop(store);
    let reopened = Store::open_for_tests(&path)
        .expect("reopen")
        .pinned_accounts()
        .expect("pins");
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(reopened, model);
}

// Requirement (#22, design Account row): the order a drag sets is the stored order and survives a
// reopen; Accounts added later come after it.
#[hegel::test(test_cases = 100)]
fn account_order_survives_a_reopen(tc: TestCase) {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "headroom-order-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("state.sqlite3");
    let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
    let ids: Vec<AccountId> = (0..n).map(|i| AccountId::new(format!("codex:a{i}"))).collect();
    let order = tc.draw(gs::permutations(ids.clone()));
    {
        let store = Store::open_for_tests(&path).expect("open");
        for id in &ids {
            store
                .save_account(&AccountRecord {
                    id: id.clone(),
                    provider: ProviderId::Codex,
                    source: AccountSource::SignedIn,
                    label: id.to_string(),
                    hidden: false,
                })
                .expect("save");
        }
        store.set_account_order(&order).expect("order");
        store
            .save_account(&AccountRecord {
                id: AccountId::new("codex:later"),
                provider: ProviderId::Codex,
                source: AccountSource::SignedIn,
                label: "later".into(),
                hidden: false,
            })
            .expect("save later");
    }
    let got: Vec<AccountId> = Store::open_for_tests(&path)
        .expect("reopen")
        .accounts()
        .expect("accounts")
        .into_iter()
        .map(|a| a.id)
        .collect();
    let mut want = order.clone();
    want.push(AccountId::new("codex:later"));
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(got, want);
}

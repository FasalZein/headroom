//! Property tests (Hegel) for what the Settings window stores (tickets #22, #23): the pinned
//! Provider chips (at most 3, a 4th refused with "Unpin one first", never none) and the Account
//! order a drag sets, which survives a reopen.

use std::sync::atomic::{AtomicU64, Ordering};

use headroom_core::{AccountId, AccountRecord, AccountSource, PinRefused, PinnedProviders, ProviderId, Store};
use hegel::TestCase;
use hegel::generators as gs;

const ALL: [ProviderId; 6] = [
    ProviderId::Codex,
    ProviderId::Claude,
    ProviderId::Cursor,
    ProviderId::Copilot,
    ProviderId::Grok,
    ProviderId::Devin,
];

// Requirement (design General: Pinned chips): up to 3; a 4th tap is refused; a pinned chip's tap
// unpins it; the tray never ends up with no pinned Provider.
#[hegel::test(test_cases = 500)]
fn pin_taps_keep_one_to_three_distinct(tc: TestCase) {
    let taps = tc.draw(gs::vecs(gs::sampled_from(ALL.to_vec())).max_size(20));
    let mut pinned = PinnedProviders::new(vec![ProviderId::Codex]).expect("one");
    // Model: a pin appends, an unpin removes and keeps the others' order (the tray item order).
    let mut model = vec![ProviderId::Codex];
    for p in taps {
        let before = pinned.providers().to_vec();
        match pinned.toggle(p) {
            Ok(next) => {
                let now = next.providers();
                if before.contains(&p) {
                    assert!(!now.contains(&p), "{p:?} still pinned after its tap");
                    assert_eq!(now.len(), before.len() - 1);
                } else {
                    assert_eq!(now.last(), Some(&p));
                    assert_eq!(now.len(), before.len() + 1);
                }
                assert!((1..=3).contains(&now.len()), "{now:?}");
                if before.contains(&p) {
                    model.retain(|q| *q != p);
                } else {
                    model.push(p);
                }
                assert_eq!(now, model.as_slice());
                pinned = next;
            }
            Err(PinRefused::Full) => assert!(before.len() == 3 && !before.contains(&p), "{before:?} {p:?}"),
            Err(PinRefused::LastOne) => assert_eq!(before, vec![p]),
        }
    }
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
        let store = Store::open(&path).expect("open");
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
    let got: Vec<AccountId> = Store::open(&path)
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

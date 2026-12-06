//! Property tests (Hegel) for Account identity (ticket #12, spec "Account identity"): an Account
//! signed in inside Headroom and a Detected Account with the same Provider account id show once,
//! as the in-app one; Accounts with different Provider account ids are never merged.

use std::path::PathBuf;

use headroom_core::refresh::account_id;
use headroom_core::{
    AccountSnapshot, AccountSource, AccountStatus, DetectedAccount, ProviderId, Secret, Snapshot, UnixTime, UsageReport,
};
use hegel::TestCase;
use hegel::generators as gs;

fn report(tag: u32) -> AccountStatus {
    AccountStatus::Ok(UsageReport {
        subscription: Some(format!("plan-{tag}")),
        windows: Vec::new(),
        balances: Vec::new(),
        reset_credits: Some(tag),
    })
}

/// A Detected Codex Account's snapshot, with its id made the way the refresh round makes it.
fn detected(provider_account_id: Option<String>, label: String, tag: u32) -> AccountSnapshot {
    let login = DetectedAccount {
        provider: ProviderId::Codex,
        label: label.clone(),
        provider_account_id,
        source: PathBuf::from("/fake/auth.json"),
        access_token: Secret::new("t"),
        expires_at: None,
    };
    AccountSnapshot {
        id: account_id(ProviderId::Codex, &login),
        provider: ProviderId::Codex,
        source: AccountSource::Detected,
        label,
        status: report(tag),
    }
}

/// An in-app Codex Account's snapshot: id `codex:<chatgpt account id>`, as codex_signed_in makes it.
fn signed_in(provider_account_id: &str, tag: u32) -> AccountSnapshot {
    AccountSnapshot {
        id: format!("{}:{provider_account_id}", ProviderId::Codex.key()),
        provider: ProviderId::Codex,
        source: AccountSource::SignedIn,
        label: format!("in-app {provider_account_id}"),
        status: report(tag),
    }
}

/// Provider account ids from a small pool, so equal ids are common.
fn pool_id(tc: &TestCase) -> String {
    tc.draw(gs::sampled_from(vec!["acct-a", "acct-b", "acct-c", "a", "acct-a "]))
        .to_owned()
}

fn draw_detected(tc: &TestCase) -> Vec<AccountSnapshot> {
    let n = tc.draw(gs::integers::<usize>().max_value(5));
    (0..n)
        .map(|i| {
            let id = tc.draw(gs::booleans()).then(|| pool_id(tc));
            let label = tc
                .draw(gs::sampled_from(vec!["me@example.com", "acct-a", "x"]))
                .to_owned();
            detected(id, label, i as u32)
        })
        .collect()
}

#[hegel::test(test_cases = 2000)]
fn equal_provider_account_ids_show_once_as_the_in_app_account(tc: TestCase) {
    let before = draw_detected(&tc);
    let mut snapshot = Snapshot {
        taken_at: UnixTime(0),
        accounts: before.clone(),
    };
    let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let mut last = std::collections::HashMap::new();
    for i in 0..n {
        let a = signed_in(&pool_id(&tc), 100 + i as u32);
        last.insert(a.id.clone(), a.clone());
        snapshot.put_signed_in(a);
    }
    for (id, want) in &last {
        let same: Vec<_> = snapshot.accounts.iter().filter(|a| &a.id == id).collect();
        assert_eq!(same.len(), 1, "{id} shows once: {:?}", snapshot.accounts);
        assert_eq!(same[0], want, "{id} shows as the latest in-app reading");
    }
    // Different ids are never merged: every Detected Account whose id no in-app Account has stays,
    // unchanged and in order.
    let kept: Vec<_> = before.iter().filter(|a| !last.contains_key(&a.id)).collect();
    let detected_after: Vec<_> = snapshot
        .accounts
        .iter()
        .filter(|a| a.source == AccountSource::Detected)
        .collect();
    assert_eq!(detected_after, kept);
    assert_eq!(snapshot.accounts.len(), kept.len() + last.len());
}

#[hegel::test(test_cases = 1000)]
fn different_provider_account_ids_are_never_merged(tc: TestCase) {
    let detected_id = pool_id(&tc);
    let in_app_id = pool_id(&tc);
    tc.assume(detected_id != in_app_id);
    let d = detected(Some(detected_id), "me@example.com".into(), 1);
    let s = signed_in(&in_app_id, 2);
    let mut snapshot = Snapshot {
        taken_at: UnixTime(0),
        accounts: vec![d.clone()],
    };
    snapshot.put_signed_in(s.clone());
    assert_eq!(snapshot.accounts, vec![d, s]);
}

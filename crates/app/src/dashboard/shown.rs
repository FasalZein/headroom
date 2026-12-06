//! What the Dashboard shows of the shown Snapshot under the display preferences, the same way as
//! the popup: Privacy Mode masks every Account name (`interact::shown_name`), and a Provider whose
//! Unify switch is on shows its read Accounts as one merged Account (`unify::cards`). Every part of
//! the window (header, lanes, table, rail, drawer) draws from this one Snapshot.

use headroom::interact;
use headroom::unify::{self, Card, CardAccount};
use headroom_core::display::DisplayPrefs;
use headroom_core::{AccountSnapshot, AccountStatus, Snapshot, UnixTime, UsageReport};

/// The id of a Provider's merged Account (`<provider key>:unified`).
pub fn unified_id(provider: headroom_core::ProviderId) -> String {
    format!("{}:unified", provider.key())
}

/// The Snapshot the Dashboard draws: merged where Unify is on (Accounts whose read failed stay
/// on their own, so a login problem still shows), names masked while Privacy Mode is on.
pub fn displayed(s: &Snapshot, prefs: &DisplayPrefs, pinned: &[String], now: UnixTime) -> Snapshot {
    let read = card_accounts(s, pinned);
    // A merged Account stands where its first member stood; the other members are left out.
    let mut merged: Vec<(String, AccountSnapshot)> = Vec::new();
    let mut absorbed: Vec<String> = Vec::new();
    for card in unify::cards(&read, prefs.unify, now) {
        let Card::Unified(c) = card else { continue };
        let Some(first) = c.members.first() else { continue };
        let source = s
            .accounts
            .iter()
            .find(|a| a.id == first.id)
            .map_or(headroom_core::AccountSource::SignedIn, |a| a.source);
        absorbed.extend(c.members.iter().map(|m| m.id.clone()));
        merged.push((
            first.id.clone(),
            AccountSnapshot {
                id: unified_id(c.provider),
                provider: c.provider,
                source,
                label: c.label,
                status: AccountStatus::Ok(UsageReport {
                    subscription: c.plan,
                    windows: c.windows.into_iter().map(|w| w.window).collect(),
                    balances: Vec::new(),
                    reset_credits: c.reset_credits,
                }),
            },
        ));
    }
    let accounts = s
        .accounts
        .iter()
        .filter_map(|a| match merged.iter().find(|(first, _)| *first == a.id) {
            Some((_, m)) => Some(m.clone()),
            None if absorbed.contains(&a.id) => None,
            None => Some(a.clone()),
        })
        .map(|mut a| {
            a.label = interact::shown_name(&a.label, prefs);
            a
        })
        .collect();
    Snapshot {
        taken_at: s.taken_at,
        accounts,
    }
}

/// For each merged Account: (its id, each member Account with Reset Credits and its count). The
/// drawer offers each owner's credits under the owner's name, so Use spends that Account's credit
/// (`unify::UnifiedCard::credit_owners`).
pub fn credit_owners(s: &Snapshot, prefs: &DisplayPrefs, now: UnixTime) -> Vec<(String, Vec<(String, u32)>)> {
    unify::cards(&card_accounts(s, &[]), prefs.unify, now)
        .into_iter()
        .filter_map(|c| match c {
            Card::Unified(c) => Some((unified_id(c.provider), c.credit_owners)),
            Card::Single(_) => None,
        })
        .collect()
}

/// The read Accounts as `unify::cards` takes them.
fn card_accounts(s: &Snapshot, pinned: &[String]) -> Vec<CardAccount> {
    s.accounts
        .iter()
        .filter_map(|a| match &a.status {
            AccountStatus::Ok(r) => Some(CardAccount {
                id: a.id.clone(),
                provider: a.provider,
                label: a.label.clone(),
                plan: r.subscription.clone(),
                windows: r.windows.clone(),
                reset_credits: r.reset_credits,
                pinned: pinned.contains(&a.id),
            }),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use headroom::privacy::MASK;
    use headroom_core::display::Unify;
    use headroom_core::{AccountSource, Percent, ProviderError, ProviderId, UsageWindow};
    use hegel::TestCase;
    use hegel::generators as gs;

    const NOW: i64 = 1_800_000_000;

    fn account(tc: &TestCase, n: usize) -> AccountSnapshot {
        let provider = tc.draw(gs::sampled_from(vec![
            ProviderId::Claude,
            ProviderId::Codex,
            ProviderId::Cursor,
        ]));
        let ok = tc.draw(gs::booleans());
        let windows = ["5h", "weekly", "opus"]
            .into_iter()
            .filter(|_| tc.draw(gs::booleans()))
            .map(|w| UsageWindow {
                id: w.to_owned(),
                label: w.to_owned(),
                percent_used: Percent::clamped(tc.draw(gs::sampled_from(vec![0.0, 42.0, 88.0, 100.0])))
                    .expect("finite"),
                resets_at: Some(UnixTime(NOW + 3_600)),
                duration_secs: Some(18_000),
            })
            .collect::<Vec<_>>();
        AccountSnapshot {
            id: format!("{}:a{n}", provider.key()),
            provider,
            source: AccountSource::SignedIn,
            label: tc.draw(gs::sampled_from(vec![
                "Work".to_owned(),
                "me@example.com".into(),
                "Personal".into(),
            ])),
            status: if ok {
                AccountStatus::Ok(UsageReport {
                    subscription: None,
                    windows,
                    balances: Vec::new(),
                    reset_credits: tc.draw(gs::optional(gs::sampled_from(vec![1u32, 2]))),
                })
            } else {
                AccountStatus::Failed(ProviderError::LoginBroken {
                    provider,
                    reason: "401".into(),
                })
            },
        }
    }

    // Requirement (docs/spec.md Privacy Mode + Unify Accounts; brief items 3 and 4): while Privacy
    // Mode is on no Account name reaches the Dashboard; with Unify on, a Provider's read Accounts
    // (two or more) become one merged Account holding every window id they report, Accounts whose
    // read failed and other Providers stay as they are, and with Unify off nothing merges.
    #[hegel::test(test_cases = 300)]
    fn dashboard_masks_names_and_merges_unified_providers(tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(6));
        let accounts: Vec<AccountSnapshot> = (0..n).map(|i| account(&tc, i)).collect();
        let s = Snapshot {
            taken_at: UnixTime(NOW),
            accounts,
        };
        let prefs = DisplayPrefs {
            privacy_mode: tc.draw(gs::booleans()),
            unify: Unify {
                claude: tc.draw(gs::booleans()),
                codex: tc.draw(gs::booleans()),
            },
            ..DisplayPrefs::default()
        };
        let out = displayed(&s, &prefs, &[], UnixTime(NOW));
        let owners = credit_owners(&s, &prefs, UnixTime(NOW));
        for a in &out.accounts {
            if prefs.privacy_mode {
                assert_eq!(a.label, MASK, "{a:?}");
            }
        }
        for p in [ProviderId::Claude, ProviderId::Codex, ProviderId::Cursor] {
            let read = |snap: &Snapshot| -> Vec<AccountSnapshot> {
                snap.accounts
                    .iter()
                    .filter(|a| a.provider == p && matches!(a.status, AccountStatus::Ok(_)))
                    .cloned()
                    .collect()
            };
            let failed = |snap: &Snapshot| -> Vec<String> {
                snap.accounts
                    .iter()
                    .filter(|a| a.provider == p && !matches!(a.status, AccountStatus::Ok(_)))
                    .map(|a| a.id.clone())
                    .collect()
            };
            assert_eq!(failed(&out), failed(&s), "{p:?} failed accounts kept");
            let (before, after) = (read(&s), read(&out));
            if prefs.unify.unifies(p) && before.len() >= 2 {
                assert_eq!(after.len(), 1, "{p:?} merged: {after:?}");
                assert_eq!(after[0].id, unified_id(p));
                let ids = |a: &AccountSnapshot| -> Vec<String> {
                    match &a.status {
                        AccountStatus::Ok(r) => r.windows.iter().map(|w| w.id.clone()).collect(),
                        _ => Vec::new(),
                    }
                };
                let mut want: Vec<String> = before.iter().flat_map(ids).collect();
                want.sort();
                want.dedup();
                let mut got = ids(&after[0]);
                got.sort();
                assert_eq!(got, want);
                // Each Account with Reset Credits owns its count; the merged row shows their sum.
                let want_owners: Vec<(String, u32)> = before
                    .iter()
                    .filter_map(|a| match &a.status {
                        AccountStatus::Ok(r) => r.reset_credits.map(|n| (a.id.clone(), n)),
                        _ => None,
                    })
                    .collect();
                let got_owners = owners
                    .iter()
                    .find(|(id, _)| *id == unified_id(p))
                    .map(|(_, o)| o.clone())
                    .unwrap_or_default();
                assert_eq!(got_owners, want_owners, "{p:?} credit owners");
                let merged_credits = match &after[0].status {
                    AccountStatus::Ok(r) => r.reset_credits,
                    _ => None,
                };
                let sum: u32 = want_owners.iter().map(|(_, n)| n).sum();
                assert_eq!(merged_credits, (!want_owners.is_empty()).then_some(sum));
            } else {
                assert_eq!(
                    after.iter().map(|a| &a.id).collect::<Vec<_>>(),
                    before.iter().map(|a| &a.id).collect::<Vec<_>>()
                );
            }
        }
    }
}

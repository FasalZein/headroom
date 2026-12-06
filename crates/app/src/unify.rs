//! Unify Accounts (OpenUsage `UnifiedAccounts`, docs/dashboard.md "Unify Multiple Accounts"):
//! several Accounts of one Provider shown as one card. Each limit shows once at the average of
//! what's left across the Accounts that report it, resetting at the soonest reset; Reset Credits
//! add up, and each Account keeps its own count so Use spends the named Account's credit.

use headroom_core::display::Unify;
use headroom_core::{Percent, ProviderId, UnixTime, UsageWindow};

/// One Account as an All usage card reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct CardAccount {
    pub id: String,
    pub provider: ProviderId,
    pub label: String,
    pub plan: Option<String>,
    pub windows: Vec<UsageWindow>,
    pub reset_credits: Option<u32>,
    pub pinned: bool,
}

/// A unified limit: the pooled window and each Account's own copy (the row's hover list).
#[derive(Clone, Debug, PartialEq)]
pub struct UnifiedWindow {
    pub window: UsageWindow,
    pub members: Vec<(String, UsageWindow)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnifiedCard {
    pub provider: ProviderId,
    /// "2 Accounts".
    pub label: String,
    /// The plan every Account shares, "Multiple" when they differ, None when none reports one.
    pub plan: Option<String>,
    pub windows: Vec<UnifiedWindow>,
    /// The sum of every Account's Reset Credits; None when no Account reports a count.
    pub reset_credits: Option<u32>,
    /// (Account id, its count) for each Account with Reset Credits: Use spends that Account's.
    pub credit_owners: Vec<(String, u32)>,
    /// Any Account is pinned.
    pub pinned: bool,
    pub members: Vec<CardAccount>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Card {
    Single(CardAccount),
    Unified(UnifiedCard),
}

/// Every Account's own window order kept: a window one Account lacks goes just before the next
/// window it shares with the others (OpenUsage `mergedOrder`).
pub fn merged_order(orders: &[Vec<String>]) -> Vec<String> {
    let mut merged: Vec<String> = Vec::new();
    for order in orders {
        for (i, key) in order.iter().enumerate() {
            if merged.contains(key) {
                continue;
            }
            let next = order[i + 1..].iter().find_map(|k| merged.iter().position(|m| m == k));
            merged.insert(next.unwrap_or(merged.len()), key.clone());
        }
    }
    merged
}

/// The pooled window of several Accounts' copies (OpenUsage `WidgetData.pooling` for percent
/// limits): percent used averages over the copies with a current reading; used up only when every
/// copy is (else at most 99%); the soonest reset; no window length, so no pace.
pub fn pool(copies: &[&UsageWindow], now: UnixTime) -> Option<UsageWindow> {
    let first = copies.first()?;
    let current: Vec<&&UsageWindow> = copies.iter().filter(|w| w.is_current(now)).collect();
    if current.is_empty() {
        return Some(UsageWindow {
            duration_secs: None,
            ..(*first).clone()
        });
    }
    let n = current.len() as f64;
    let mut used = current.iter().map(|w| w.percent_used.value().min(100.0)).sum::<f64>() / n;
    let spent = |u: f64| (100.0 - u).round() <= 0.0;
    if spent(used) && !current.iter().all(|w| spent(w.percent_used.value())) {
        used = 99.0;
    }
    Some(UsageWindow {
        id: first.id.clone(),
        label: first.label.clone(),
        percent_used: Percent::clamped(used).ok()?,
        resets_at: current.iter().filter_map(|w| w.resets_at).min(),
        duration_secs: None,
    })
}

/// One card for `accounts` (two or more of one Provider); None for fewer than two.
pub fn unify(accounts: &[CardAccount], now: UnixTime) -> Option<UnifiedCard> {
    let first = accounts.first()?;
    if accounts.len() < 2 {
        return None;
    }
    let order = merged_order(
        &accounts
            .iter()
            .map(|a| a.windows.iter().map(|w| w.id.clone()).collect())
            .collect::<Vec<_>>(),
    );
    let windows = order
        .iter()
        .filter_map(|id| {
            let members: Vec<(String, UsageWindow)> = accounts
                .iter()
                .filter_map(|a| {
                    a.windows
                        .iter()
                        .find(|w| &w.id == id)
                        .map(|w| (a.id.clone(), w.clone()))
                })
                .collect();
            let copies: Vec<&UsageWindow> = members.iter().map(|(_, w)| w).collect();
            Some(UnifiedWindow {
                window: pool(&copies, now)?,
                members,
            })
        })
        .collect();
    let mut plans: Vec<&String> = accounts.iter().filter_map(|a| a.plan.as_ref()).collect();
    plans.dedup();
    plans.sort();
    plans.dedup();
    let credit_owners: Vec<(String, u32)> = accounts
        .iter()
        .filter_map(|a| a.reset_credits.map(|n| (a.id.clone(), n)))
        .collect();
    Some(UnifiedCard {
        provider: first.provider,
        label: format!("{} Accounts", accounts.len()),
        plan: match plans.as_slice() {
            [] => None,
            [one] => Some((*one).clone()),
            _ => Some("Multiple".into()),
        },
        windows,
        reset_credits: (!credit_owners.is_empty()).then(|| credit_owners.iter().map(|(_, n)| *n).sum()),
        credit_owners,
        pinned: accounts.iter().any(|a| a.pinned),
        members: accounts.to_vec(),
    })
}

/// The All usage cards in the user's order: the Accounts of a Provider whose Unify switch is on
/// become one card where the first of them stands; every other Account stays its own card.
pub fn cards(accounts: &[CardAccount], unify_prefs: Unify, now: UnixTime) -> Vec<Card> {
    let mut out = Vec::new();
    let mut done: Vec<ProviderId> = Vec::new();
    for a in accounts {
        if !unify_prefs.unifies(a.provider) {
            out.push(Card::Single(a.clone()));
            continue;
        }
        if done.contains(&a.provider) {
            continue;
        }
        done.push(a.provider);
        let same: Vec<CardAccount> = accounts.iter().filter(|b| b.provider == a.provider).cloned().collect();
        match unify(&same, now) {
            Some(card) => out.push(Card::Unified(card)),
            None => out.push(Card::Single(a.clone())),
        }
    }
    out
}

#[cfg(test)]
mod tests;

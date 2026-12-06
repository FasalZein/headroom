use super::*;
use hegel::TestCase;
use hegel::generators as gs;

const NOW: i64 = 1_800_000_000;

fn draw_account(tc: &TestCase, i: usize, provider: ProviderId) -> CardAccount {
    let ids = tc.draw(gs::vecs(gs::sampled_from(vec!["5h", "weekly", "opus", "sonnet"])).max_size(4));
    let mut seen = Vec::new();
    let windows = ids
        .into_iter()
        .filter(|id| {
            let fresh = !seen.contains(id);
            seen.push(*id);
            fresh
        })
        .map(|id| UsageWindow {
            id: id.to_owned(),
            label: id.to_owned(),
            percent_used: Percent::clamped(tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0)))
                .expect("finite"),
            resets_at: tc
                .draw(gs::optional(
                    gs::integers::<i64>().min_value(-3600).max_value(9 * 86_400),
                ))
                .map(|r| UnixTime(NOW + r)),
            duration_secs: Some(7 * 86_400),
        })
        .collect();
    CardAccount {
        id: format!("acct{i}"),
        provider,
        label: format!("user{i}@example.com"),
        plan: tc.draw(gs::optional(gs::sampled_from(vec!["pro".to_owned(), "max".into()]))),
        windows,
        reset_credits: tc.draw(gs::optional(gs::integers::<u32>().max_value(10))),
        pinned: tc.draw(gs::booleans()),
    }
}

// Requirement (docs/dashboard.md, Unify Multiple Accounts): Reset Credits add up, each Account
// keeps its own count for Use; each limit shows once; its percent used averages the Accounts
// that report it with a current reading (used up only when all are, else at most 99); the reset
// is the soonest; the plan is shared or "Multiple"; the card is pinned when any Account is.
#[hegel::test(test_cases = 500)]
fn unified_card_sums_and_averages(tc: TestCase) {
    let n = tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
    let accounts: Vec<CardAccount> = (0..n).map(|i| draw_account(&tc, i, ProviderId::Claude)).collect();
    let now = UnixTime(NOW);
    let card = unify(&accounts, now).expect("two or more");
    let counts: Vec<u32> = accounts.iter().filter_map(|a| a.reset_credits).collect();
    assert_eq!(
        card.reset_credits,
        (!counts.is_empty()).then(|| counts.iter().sum::<u32>())
    );
    let owners: Vec<(String, u32)> = accounts
        .iter()
        .filter_map(|a| a.reset_credits.map(|c| (a.id.clone(), c)))
        .collect();
    assert_eq!(card.credit_owners, owners);
    assert_eq!(card.pinned, accounts.iter().any(|a| a.pinned));
    assert_eq!(card.label, format!("{n} Accounts"));
    let mut plans: Vec<String> = accounts.iter().filter_map(|a| a.plan.clone()).collect();
    plans.sort();
    plans.dedup();
    let want_plan = match plans.len() {
        0 => None,
        1 => Some(plans[0].clone()),
        _ => Some("Multiple".to_owned()),
    };
    assert_eq!(card.plan, want_plan);

    let mut all_ids: Vec<String> = accounts
        .iter()
        .flat_map(|a| a.windows.iter().map(|w| w.id.clone()))
        .collect();
    all_ids.sort();
    all_ids.dedup();
    let mut got_ids: Vec<String> = card.windows.iter().map(|w| w.window.id.clone()).collect();
    got_ids.sort();
    assert_eq!(got_ids, all_ids, "each limit once");

    for uw in &card.windows {
        let copies: Vec<&UsageWindow> = accounts
            .iter()
            .filter_map(|a| a.windows.iter().find(|w| w.id == uw.window.id))
            .collect();
        assert_eq!(uw.members.len(), copies.len());
        let current: Vec<&&UsageWindow> = copies
            .iter()
            .filter(|w| w.resets_at.is_none_or(|r| r.0 > NOW))
            .collect();
        assert_eq!(uw.window.duration_secs, None, "no pace on a unified limit");
        if current.is_empty() {
            continue;
        }
        let mean = current.iter().map(|w| w.percent_used.value()).sum::<f64>() / current.len() as f64;
        let all_spent = current.iter().all(|w| (100.0 - w.percent_used.value()).round() <= 0.0);
        let want = if (100.0 - mean).round() <= 0.0 && !all_spent {
            99.0
        } else {
            mean
        };
        assert!(
            (uw.window.percent_used.value() - want).abs() < 1e-9,
            "{} vs {want}",
            uw.window.percent_used.value()
        );
        assert_eq!(uw.window.resets_at, current.iter().filter_map(|w| w.resets_at).min());
    }
}

// Requirement (docs/dashboard.md, Unify; OpenUsage mergedOrder): every Account's own order is
// kept: if a comes before b in some Account and both are in the merged order, a precedes b
// unless an earlier Account already put them the other way.
#[hegel::test(test_cases = 300)]
fn merged_order_keeps_the_first_accounts_order(tc: TestCase) {
    let orders: Vec<Vec<String>> = (0..tc.draw(gs::integers::<usize>().min_value(1).max_value(3)))
        .map(|_| {
            let mut v: Vec<String> = tc
                .draw(gs::vecs(gs::sampled_from(vec!["a", "b", "c", "d", "e"])).max_size(5))
                .into_iter()
                .map(str::to_owned)
                .collect();
            let mut seen = Vec::new();
            v.retain(|k| {
                let fresh = !seen.contains(k);
                seen.push(k.clone());
                fresh
            });
            v
        })
        .collect();
    let merged = merged_order(&orders);
    let mut want: Vec<String> = orders.concat();
    want.sort();
    want.dedup();
    let mut got = merged.clone();
    got.sort();
    assert_eq!(got, want, "every key once");
    let pos = |k: &String| merged.iter().position(|m| m == k).expect("present");
    for pair in orders[0].windows(2) {
        assert!(pos(&pair[0]) < pos(&pair[1]), "first Account's order kept: {merged:?}");
    }
}

// Requirement (docs/spec.md, Unify Accounts): only a Provider whose switch is on merges, only
// Claude and Codex can, and every Account appears in exactly one card.
#[hegel::test(test_cases = 300)]
fn cards_merge_only_switched_providers(tc: TestCase) {
    let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(6));
    let accounts: Vec<CardAccount> = (0..n)
        .map(|i| {
            let p = tc.draw(gs::sampled_from(vec![
                ProviderId::Claude,
                ProviderId::Codex,
                ProviderId::Copilot,
            ]));
            draw_account(&tc, i, p)
        })
        .collect();
    let prefs = Unify {
        claude: tc.draw(gs::booleans()),
        codex: tc.draw(gs::booleans()),
    };
    let cards = cards(&accounts, prefs, UnixTime(NOW));
    let mut ids: Vec<String> = cards
        .iter()
        .flat_map(|c| match c {
            Card::Single(a) => vec![a.id.clone()],
            Card::Unified(u) => {
                assert!(prefs.unifies(u.provider));
                assert!(u.members.len() >= 2);
                u.members.iter().map(|m| m.id.clone()).collect()
            }
        })
        .collect();
    ids.sort();
    let mut want: Vec<String> = accounts.iter().map(|a| a.id.clone()).collect();
    want.sort();
    assert_eq!(ids, want);
    for c in &cards {
        if let Card::Single(a) = c {
            let same = accounts.iter().filter(|b| b.provider == a.provider).count();
            assert!(!prefs.unifies(a.provider) || same < 2, "{a:?} should be unified");
        }
    }
}

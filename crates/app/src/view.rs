//! The tray popup (docs/design.md, Tray popup): a pure model built from the Snapshot, then drawn
//! with the shared Hairline components.

use chrono::{DateTime, Local, NaiveDate};
use headroom::hairline::{self, Ink, Limit, label, space, ty};
use headroom::limits::{self, Pace};
use headroom_core::{
    AccountId, AccountRecord, AccountSnapshot, AccountSource, AccountStatus, AlertThresholds, Balance, ProviderError,
    ProviderId, Snapshot, UnixTime, UsageReport,
};
use rune::{El, ScrollSpec, SystemMaterial, Transition, Tx, col, row};

mod credit;
mod model;
mod popup;
#[cfg(test)]
mod prefs_tests;
mod shared;
mod update;
pub(crate) use self::credit::*;
pub(crate) use self::model::*;
pub(crate) use self::popup::*;
pub(crate) use self::shared::*;
pub(crate) use self::update::*;

/// The last successful reading of an Account, kept so a failed read shows the last values dimmed.
#[derive(Clone, Debug, PartialEq)]
pub struct LastOk {
    pub id: String,
    pub report: UsageReport,
    pub taken_at: UnixTime,
}

/// What the popup needs to know, beside the clock.
pub struct Input<'a> {
    /// The shown Snapshot (hidden Accounts already left out); None before the first read.
    pub snapshot: Option<&'a Snapshot>,
    pub last_ok: &'a [LastOk],
    pub retry_at: &'a dyn Fn(&str) -> Option<UnixTime>,
    /// When a login-broken Account's login stopped working.
    pub broken_since: &'a dyn Fn(&str) -> Option<UnixTime>,
    pub reading: bool,
    pub interval_secs: u64,
    /// Provider order for the sections.
    pub order: &'a [ProviderId],
    pub now: UnixTime,
    /// 24-hour clock (system setting).
    pub h24: bool,
    /// Providers whose sign-in Headroom can start (Settings → Add account).
    pub sign_in: &'a [ProviderId],
    /// The user's warn and critical thresholds (Settings → Alerts).
    pub thresholds: AlertThresholds,
    /// Reset and amount formats, Privacy Mode (`headroom::interact`).
    pub prefs: headroom_core::display::DisplayPrefs,
    /// Pinned Account ids (Priority's Pinned section).
    pub pinned: &'a [String],
    /// Limits pinned to Priority or hidden (limit menu; state store).
    pub limit_prefs: &'a [headroom_core::LimitPref],
    /// Priority's Use it or lose it section (off unless the Alerts setting of that name is on).
    pub use_it_or_lose_it: bool,
    /// The ids of the merged cards (Unify Accounts) in `snapshot`: `dashboard::merged_ids`.
    pub merged: &'a [String],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Header {
    /// No saved data yet: skeleton rows.
    FirstFetch,
    NoAccounts,
    /// Every Account's last read got no answer; `since`: the newest values shown.
    Offline {
        since: Option<String>,
    },
    Limits {
        over: usize,
        next_refill: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// The login no longer works: "Login expired 3h ago", `fix` says what to do, `sign_in` offers
    /// Headroom's own sign-in for the Provider.
    LoginExpired {
        ago: Option<String>,
        fix: String,
        sign_in: Option<ProviderId>,
    },
    /// The read failed; `try_again` offers Refresh now.
    Error { text: String, try_again: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountView {
    pub id: String,
    pub label: String,
    pub plan: Option<String>,
    pub notice: Option<Notice>,
    pub limits: Vec<Limit>,
    pub balances: Vec<String>,
    pub reset_credits: Option<u32>,
    /// Claude and Codex Reset Credits can be spent from the popup.
    pub can_spend: bool,
    /// The inline confirm panel or the last spend's result (reset_spend::decorate).
    pub spend: Option<SpendView>,
    /// A Pinned Account: its percent shows in the menu bar (set from the store after `model`).
    pub pinned: bool,
    /// What the account header's right-click menu offers (`interact::account_menu`).
    pub menu: headroom::interact::AccountMenu,
    /// A unified card (Unify Accounts): each member Account with Reset Credits, under its own id,
    /// so Use spends that Account's credit (`unify::UnifiedCard::credit_owners`). Empty otherwise.
    pub owners: Vec<AccountView>,
}

/// The Reset Credit panel of one Account (docs/design.md, Reset credit).
#[derive(Clone, Debug, PartialEq)]
pub enum SpendView {
    /// Reading the Account's Reset Credits.
    Listing,
    /// The expanded list: one row per Reset Credit, each with Use. `confirm` is the row whose Use
    /// opened the confirm step and its question.
    Credits {
        rows: Vec<CreditRow>,
        confirm: Option<(usize, String)>,
    },
    Resetting {
        question: String,
    },
    Failed {
        question: String,
        error: String,
    },
    /// A stored spend that may have gone through: Try again only.
    Held {
        text: String,
    },
    Done {
        text: String,
    },
    Refused {
        text: String,
    },
}

/// One Reset Credit in the expanded list: its kind ("weekly") and expiry ("Mar 5, 14:00").
#[derive(Clone, Debug, PartialEq)]
pub struct CreditRow {
    pub kind: String,
    pub expires: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub provider: ProviderId,
    pub accounts: Vec<AccountView>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub header: Header,
    pub sections: Vec<Section>,
    pub footer: String,
    /// A refresh round is running (the refresh glyph spins).
    pub refreshing: bool,
    /// The refresh interval, for "Retrying every minute".
    pub interval_secs: u64,
    /// The user's warn and critical thresholds (Settings → Alerts).
    pub thresholds: AlertThresholds,
    /// The display preferences: the footer menu shows Privacy Mode checked, the Provider menu the
    /// Unify switch.
    pub prefs: headroom_core::display::DisplayPrefs,
    /// The tab shown: the Default Tab until the segmented control picks the other.
    pub tab: headroom_core::display::DefaultTab,
    pub priority: Priority,
}

/// One limit row of the Priority tab: "Claude Work" above the row.
#[derive(Clone, Debug, PartialEq)]
pub struct PriorityRow {
    pub key: String,
    pub account_id: String,
    /// Provider and Account name (redacted under Privacy Mode).
    pub who: String,
    pub limit: Limit,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrioritySection {
    pub title: &'static str,
    pub rows: Vec<PriorityRow>,
}

/// The Priority tab: sections from `priority::board`, then All clear, Needs attention, Used up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Priority {
    /// Pinned, Running out, Use it or lose it (non-empty ones).
    pub sections: Vec<PrioritySection>,
    pub all_clear: bool,
    /// (who, why) per Account that needs attention.
    /// Needs attention: (Account id, who, why). The id routes its Fix to that Account.
    pub notices: Vec<(String, String, String)>,
    pub used_up: Vec<PriorityRow>,
    /// The whole tab's line when nothing can be listed.
    pub empty: Option<&'static str>,
}
pub struct Actions {
    pub refresh: fn(),
    /// Starts Headroom's sign-in for a Provider (the tray menu's Add account).
    pub sign_in: fn(ProviderId),
    pub dashboard: fn(),
    pub settings: fn(),
    /// Opens Settings with the Add account sheet (the no-accounts state).
    pub add_account: fn(),
    pub credit: CreditActions,
    /// Escape: cancels an open Reset Credit panel; false when none is open (the popup closes).
    pub escape: fn(&[String]) -> bool,
    /// A click on a reset time or an amount: flips every row's format (persisted).
    pub flip: fn(headroom::interact::Toggle),
    /// An account header menu pick, by Account id.
    pub account: fn(&str, headroom::interact::AccountAction),
    /// A Provider header menu pick.
    pub provider: fn(ProviderId, headroom::interact::ProviderAction),
    /// A limit menu pick: Account id, window id.
    pub limit: fn(&[String], &str, headroom::interact::LimitAction),
    /// The Priority footer's copy button: the tab as a PNG on the clipboard.
    pub copy_priority: fn(),
    /// The segmented control: show this tab now.
    pub tab: fn(headroom_core::display::DefaultTab),
    /// A notice's Fix: All usage with this Account first (review C popup.rs:494).
    pub fix: fn(&str),
    pub update: UpdateActions,
}

/// The Reset Credit panel's actions (popup and the Dashboard drawer): Use credit, Cancel (and OK),
/// Reset now, Try again, a kind; by Account id.
#[derive(Clone, Copy)]
pub struct CreditActions {
    pub use_credit: fn(&str),
    pub cancel: fn(&str),
    pub confirm: fn(&str),
    pub retry: fn(&str),
    /// Use on credit row i: opens its confirm step.
    pub select: fn(&str, usize),
    /// Collapses the expanded credit list.
    pub collapse: fn(&str),
}

#[cfg(test)]
mod tests {
    use super::{Header, Input, as_stored, model};
    use headroom::limits::Level;
    use headroom_core::display::{AmountDisplay, DisplayPrefs, ResetDisplay};
    use headroom_core::{
        AccountId, AccountRecord, AccountSnapshot, AccountSource, AccountStatus, AlertThresholds, Percent, ProviderId,
        Snapshot, UnixTime, UsageReport, UsageWindow,
    };
    use hegel::TestCase;
    use hegel::generators as gs;

    // Requirement (Unify Accounts in the popup, OpenUsage UnifiedAccounts): with Unify on for Codex,
    // two or more read Codex Accounts show as one card whose credits are offered per owning Account
    // (Use spends that Account's credit) and add up to the card's count; off, each Account is its own
    // card with no owners.
    #[hegel::test(test_cases = 300)]
    fn unified_codex_card_offers_each_owners_credits(tc: TestCase) {
        let now = 1_800_000_000i64;
        let n = tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
        let on = tc.draw(gs::booleans());
        let credits: Vec<Option<u32>> = (0..n)
            .map(|_| tc.draw(gs::optional(gs::integers::<u32>().min_value(1).max_value(5))))
            .collect();
        let accounts = credits
            .iter()
            .enumerate()
            .map(|(i, c)| AccountSnapshot {
                id: format!("codex:a{i}"),
                provider: ProviderId::Codex,
                source: AccountSource::Detected,
                label: format!("acct{i}"),
                status: AccountStatus::Ok(UsageReport {
                    reset_credits: *c,
                    subscription: Some("Plus".into()),
                    balances: Vec::new(),
                    windows: vec![UsageWindow {
                        id: "primary".into(),
                        label: "5-hour".into(),
                        percent_used: Percent::clamped(tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0)))
                            .expect("finite"),
                        resets_at: Some(UnixTime(now + 3600)),
                        duration_secs: Some(18_000),
                    }],
                }),
            })
            .collect();
        let listed = Snapshot {
            taken_at: UnixTime(now),
            accounts,
        };
        let mut prefs = DisplayPrefs::default();
        prefs.unify.codex = on;
        let shown = crate::dashboard::displayed(&listed, &prefs, &[], UnixTime(now));
        let merged = crate::dashboard::merged_ids(&listed, &shown);
        let mut m = model(&Input {
            snapshot: Some(&shown),
            last_ok: &[],
            retry_at: &|_| None,
            reading: false,
            interval_secs: 300,
            order: &[ProviderId::Codex],
            now: UnixTime(now),
            broken_since: &|_| None,
            h24: true,
            sign_in: &[],
            thresholds: AlertThresholds::DEFAULT,
            prefs,
            pinned: &[],
            limit_prefs: &[],
            use_it_or_lose_it: false,
            merged: &merged,
        });
        super::attach_owners(&mut m, &listed, &prefs, UnixTime(now));
        let cards = &m.sections[0].accounts;
        if !on {
            assert_eq!(cards.len(), n);
            assert!(cards.iter().all(|a| a.owners.is_empty()));
            return;
        }
        assert_eq!(cards.len(), 1, "{cards:?}");
        let card = &cards[0];
        let want: Vec<(String, u32)> = credits
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.map(|c| (format!("codex:a{i}"), c)))
            .collect();
        let got: Vec<(String, u32)> = card
            .owners
            .iter()
            .map(|o| (o.id.clone(), o.reset_credits.expect("count")))
            .collect();
        assert_eq!(got, want);
        let total: u32 = want.iter().map(|(_, c)| c).sum();
        assert_eq!(card.reset_credits.unwrap_or(0), total);
        assert!(!card.menu.removable, "a unified card is not an Account to remove");
    }

    // Requirement (docs/spec.md, Display preferences + Privacy Mode; OpenUsage click-to-flip): every
    // limit row shows the amount and reset in the stored formats with the other format as its
    // tooltip (display::row_text), and while Privacy Mode is on no Account name is shown.
    #[hegel::test(test_cases = 300)]
    fn rows_follow_display_prefs_and_privacy_mode(tc: TestCase) {
        let now = 1_800_000_000i64;
        let pct = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0));
        let ahead = tc.draw(gs::integers::<i64>().min_value(1).max_value(40_000_000));
        let prefs = DisplayPrefs {
            reset: tc.draw(gs::sampled_from(vec![ResetDisplay::Countdown, ResetDisplay::ExactTime])),
            amount: tc.draw(gs::sampled_from(vec![AmountDisplay::Used, AmountDisplay::Left])),
            privacy_mode: tc.draw(gs::booleans()),
            ..DisplayPrefs::default()
        };
        // Limit menu choices (state store limit_prefs).
        let (lp_pinned, lp_hidden) = (tc.draw(gs::booleans()), tc.draw(gs::booleans()));
        let limit_prefs: Vec<headroom_core::LimitPref> = (lp_pinned || lp_hidden)
            .then(|| headroom_core::LimitPref {
                account: AccountId::new("codex:a"),
                window: "w".into(),
                pinned: lp_pinned,
                hidden: lp_hidden,
            })
            .into_iter()
            .collect();
        let w = UsageWindow {
            id: "w".into(),
            label: "Weekly".into(),
            percent_used: Percent::clamped(pct).expect("finite"),
            resets_at: Some(UnixTime(now + ahead)),
            duration_secs: Some(604_800),
        };
        let snapshot = Snapshot {
            taken_at: UnixTime(now),
            accounts: vec![AccountSnapshot {
                id: "codex:a".into(),
                provider: ProviderId::Codex,
                source: AccountSource::Detected,
                label: "a@example.com".into(),
                status: AccountStatus::Ok(UsageReport {
                    reset_credits: None,
                    subscription: None,
                    balances: Vec::new(),
                    windows: vec![w.clone()],
                }),
            }],
        };
        let m = model(&Input {
            snapshot: Some(&snapshot),
            last_ok: &[],
            retry_at: &|_| None,
            reading: false,
            interval_secs: 300,
            order: &[ProviderId::Codex],
            now: UnixTime(now),
            broken_since: &|_| None,
            h24: true,
            sign_in: &[],
            thresholds: AlertThresholds::DEFAULT,
            prefs,
            pinned: &[],
            limit_prefs: &limit_prefs,
            use_it_or_lose_it: false,
            merged: &[],
        });
        let a = &m.sections[0].accounts[0];
        if lp_hidden {
            // A hidden limit is on neither tab.
            assert!(a.limits.is_empty(), "{a:?}");
            let p = &m.priority;
            assert!(p.sections.is_empty() && p.used_up.is_empty(), "{p:?}");
            return;
        }
        assert_eq!(a.limits[0].pinned, lp_pinned);
        let want = headroom::display::row_text(&w, UnixTime(now), prefs.reset, prefs.amount, &chrono::Local, true);
        let l = &a.limits[0];
        assert_eq!(l.amount.as_deref(), Some(want.amount.as_str()));
        assert_eq!(l.amount_tip, want.amount_tooltip);
        assert_eq!(l.reset, want.reset);
        assert_eq!(l.reset_tip, want.reset_tooltip);
        assert_eq!(a.label == headroom::privacy::MASK, prefs.privacy_mode, "{}", a.label);
        // Priority tab (priority::board): a limit at or past warn is under Running out, a used-up
        // one under Used up, and its row names the Account (masked under Privacy Mode).
        let pri = &m.priority;
        let titles: Vec<&str> = pri.sections.iter().map(|s| s.title).collect();
        let order = ["Pinned", "Running out", "Use it or lose it"];
        assert!(
            titles
                .windows(2)
                .all(|t| order.iter().position(|o| *o == t[0]) < order.iter().position(|o| *o == t[1]))
        );
        let all_rows: Vec<&super::PriorityRow> =
            pri.sections.iter().flat_map(|s| &s.rows).chain(&pri.used_up).collect();
        if (100.0 - pct).round() <= 0.0 {
            assert_eq!(pri.used_up.len(), 1, "{pri:?}");
        } else if lp_pinned {
            assert_eq!(titles, ["Pinned"], "{pri:?}");
        } else if pct >= f64::from(AlertThresholds::DEFAULT.warn()) {
            assert_eq!(titles, ["Running out"], "{pri:?}");
        }
        for r in &all_rows {
            assert_eq!(r.account_id, "codex:a");
            assert_eq!(r.who.contains("a@example.com"), !prefs.privacy_mode, "{}", r.who);
        }
        // The header's next-refill line never names an e-mail (it stays one short line).
        if let Header::Limits {
            next_refill: Some(n), ..
        } = &m.header
        {
            assert!(!n.contains('@'), "{n}");
        }
        if prefs.privacy_mode {
            // No name anywhere in the popup, the header's next refill included.
            assert!(!format!("{m:?}").contains("a@example.com"), "{m:?}");
        }
    }

    // Requirement (#2, story 11; #21 criterion 3): the popup shows no percent for a window whose
    // Window Reset time has passed (reset <= now); a window whose reset is ahead, or that reports
    // none, shows its percent used.
    #[hegel::test(test_cases = 1000)]
    fn popup_shows_percent_only_for_windows_whose_reset_is_ahead(tc: TestCase) {
        let now = tc.draw(gs::integers::<i64>().min_value(-(1 << 40)).max_value(1 << 40));
        let windows: Vec<(f64, Option<i64>)> = tc.draw(
            gs::vecs(gs::tuples2(
                gs::floats::<f64>().min_value(0.0).max_value(100.0),
                gs::optional(
                    gs::integers::<i64>()
                        .min_value(now - 1_000_000)
                        .max_value(now + 1_000_000),
                ),
            ))
            .min_size(1),
        );
        let report = UsageReport {
            reset_credits: None,
            subscription: None,
            balances: Vec::new(),
            windows: windows
                .iter()
                .enumerate()
                .map(|(i, (pct, reset))| UsageWindow {
                    id: format!("w{i}"),
                    label: format!("w{i}"),
                    percent_used: Percent::clamped(*pct).expect("finite"),
                    resets_at: reset.map(UnixTime),
                    duration_secs: Some(18_000),
                })
                .collect(),
        };
        let snapshot = Snapshot {
            taken_at: UnixTime(now),
            accounts: vec![AccountSnapshot {
                id: "codex:a".into(),
                provider: ProviderId::Codex,
                source: AccountSource::Detected,
                label: "a@example.com".into(),
                status: AccountStatus::Ok(report),
            }],
        };
        let m = model(&Input {
            snapshot: Some(&snapshot),
            last_ok: &[],
            retry_at: &|_| None,
            reading: false,
            interval_secs: 300,
            order: &[ProviderId::Codex],
            now: UnixTime(now),
            broken_since: &|_| None,
            h24: true,
            sign_in: &[],
            thresholds: AlertThresholds::DEFAULT,
            prefs: DisplayPrefs::default(),
            pinned: &[],
            limit_prefs: &[],
            use_it_or_lose_it: false,
            merged: &[],
        });
        let limits = &m.sections[0].accounts[0].limits;
        assert_eq!(limits.len(), windows.len());
        for ((pct, reset), l) in windows.iter().zip(limits) {
            let passed = reset.is_some_and(|r| r <= now);
            if passed {
                assert_eq!(l.percent, None, "passed reset {reset:?} <= {now} shown as current");
                assert_eq!(l.elapsed, None, "a passed window shows no pace tick");
                assert_eq!(l.reset.as_deref(), Some("soon"), "a passed reset reads soon");
            } else {
                assert_eq!(l.percent, Some(*pct), "reset {reset:?} > {now}");
            }
        }
    }

    fn ok_account(i: usize, source: AccountSource, pcts: &[f64]) -> AccountSnapshot {
        AccountSnapshot {
            id: format!("claude:a{i}"),
            provider: ProviderId::Claude,
            source,
            label: format!("detected{i}"),
            status: AccountStatus::Ok(UsageReport {
                reset_credits: None,
                subscription: None,
                balances: Vec::new(),
                windows: pcts
                    .iter()
                    .enumerate()
                    .map(|(k, p)| UsageWindow {
                        id: format!("w{k}"),
                        label: format!("w{k}"),
                        percent_used: Percent::clamped(*p).expect("finite"),
                        resets_at: None,
                        duration_secs: None,
                    })
                    .collect(),
            }),
        }
    }

    // Requirement (review-ui P1; design "N limits over 80% (threshold follows the setting)"): the
    // header counts the current windows at or above the user's warn threshold, and every limit row
    // takes its level from the user's thresholds. Several Accounts, fractional percents (often
    // right at a threshold) and windows whose reset has passed (not current: not counted).
    #[hegel::test(test_cases = 300)]
    fn header_counts_windows_over_the_users_warn(tc: TestCase) {
        let warn = tc.draw(gs::integers::<i64>().min_value(1).max_value(99));
        let critical = tc.draw(gs::integers::<i64>().min_value(warn + 1).max_value(100));
        let t = AlertThresholds::new(warn, critical).expect("valid");
        let now = 1_800_000_000i64;
        let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
        // Per Account: (percent, reset time) of each window.
        let mut drawn: Vec<Vec<(f64, Option<i64>)>> = Vec::new();
        let mut accounts = Vec::new();
        for i in 0..n {
            let k = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
            let ws: Vec<(f64, Option<i64>)> = (0..k)
                .map(|_| {
                    let p = if tc.draw(gs::booleans()) {
                        let at = tc.draw(gs::sampled_from(vec![warn, critical]));
                        at as f64 + tc.draw(gs::sampled_from(vec![-0.01, 0.0, 0.01]))
                    } else {
                        tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0))
                    };
                    let reset = tc.draw(gs::sampled_from(vec![None, Some(now - 60), Some(now), Some(now + 60)]));
                    (p.clamp(0.0, 100.0), reset)
                })
                .collect();
            let mut a = ok_account(i, AccountSource::Detected, &ws.iter().map(|w| w.0).collect::<Vec<_>>());
            if let AccountStatus::Ok(r) = &mut a.status {
                for (w, (_, reset)) in r.windows.iter_mut().zip(&ws) {
                    w.resets_at = reset.map(UnixTime);
                }
            }
            accounts.push(a);
            drawn.push(ws);
        }
        let snapshot = Snapshot {
            taken_at: UnixTime(now),
            accounts,
        };
        let m = model(&Input {
            snapshot: Some(&snapshot),
            last_ok: &[],
            retry_at: &|_| None,
            reading: false,
            interval_secs: 300,
            order: &[ProviderId::Claude],
            now: UnixTime(now),
            broken_since: &|_| None,
            h24: true,
            sign_in: &[],
            thresholds: t,
            prefs: DisplayPrefs::default(),
            pinned: &[],
            limit_prefs: &[],
            use_it_or_lose_it: false,
            merged: &[],
        });
        // A window is current until its reset time has come (a reset at now has passed).
        let current = |reset: &Option<i64>| reset.is_none_or(|r| r > now);
        let want = drawn
            .iter()
            .flatten()
            .filter(|(p, reset)| current(reset) && *p >= warn as f64)
            .count();
        match m.header {
            Header::Limits { over, .. } => assert_eq!(over, want, "{drawn:?} at {warn}"),
            h => panic!("header {h:?}"),
        }
        let shown: Vec<&super::AccountView> = m.sections.iter().flat_map(|s| &s.accounts).collect();
        assert_eq!(shown.len(), n);
        for (i, ws) in drawn.iter().enumerate() {
            let view = shown.iter().find(|a| a.id == format!("claude:a{i}")).expect("shown");
            for ((p, reset), l) in ws.iter().zip(&view.limits) {
                if !current(reset) {
                    continue;
                }
                let lv = if *p >= critical as f64 {
                    Level::Critical
                } else if *p >= warn as f64 {
                    Level::Warn
                } else {
                    Level::Normal
                };
                assert_eq!(l.level(), lv, "{p} at {warn}/{critical}");
            }
        }
    }

    // Requirement (review-ui P1 Rename and Remove; spec stories 30, 32): what the popup, Dashboard,
    // tray and feed show carries each stored Account's label, and no signed-in Account that is
    // not stored; Accounts not stored (Detected, Proxy Hub, first seen) keep their read label.
    #[hegel::test(test_cases = 300)]
    fn as_stored_applies_labels_and_drops_removed_signed_in(tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(6));
        let mut accounts = Vec::new();
        let mut stored = Vec::new();
        for i in 0..n {
            let source = tc.draw(gs::sampled_from(vec![
                AccountSource::Detected,
                AccountSource::SignedIn,
                AccountSource::ProxyHub,
            ]));
            let a = ok_account(i, source, &[10.0]);
            if tc.draw(gs::booleans()) {
                stored.push(AccountRecord {
                    id: AccountId::new(a.id.clone()),
                    provider: a.provider,
                    source,
                    label: format!("renamed{i}"),
                    hidden: false,
                });
            }
            accounts.push(a);
        }
        let snapshot = Snapshot {
            taken_at: UnixTime(1_800_000_000),
            accounts: accounts.clone(),
        };
        let got = as_stored(snapshot, &stored);
        let find = |id: &str| stored.iter().find(|r| r.id.as_str() == id);
        let want: Vec<(String, String)> = accounts
            .iter()
            .filter(|a| a.source != AccountSource::SignedIn || find(&a.id).is_some())
            .map(|a| (a.id.clone(), find(&a.id).map_or(a.label.clone(), |r| r.label.clone())))
            .collect();
        let got: Vec<(String, String)> = got.accounts.into_iter().map(|a| (a.id, a.label)).collect();
        assert_eq!(got, want);
    }
}

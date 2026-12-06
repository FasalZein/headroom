//! Property tests (Hegel) for the local state store (ticket #4): Accounts and settings survive a
//! reopen; history keeps exactly the samples inside the retention; each successful read adds one
//! sample per Usage Window.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use headroom_core::{
    AccountId, AccountRecord, AccountSnapshot, AccountSource, AccountStatus, Appearance, HistorySample, Percent,
    PopupCorner, PopupShortcut, ProviderError, ProviderId, RefreshInterval, Settings, Snapshot, Store, TimeFormat,
    UnixTime, UsageReport, UsageWindow,
};
use hegel::TestCase;
use hegel::generators as gs;

const DAY: i64 = 86_400;

/// A fresh database path under the OS temp directory; the directory is removed on drop.
struct TempDb(PathBuf);

impl TempDb {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "headroom-store-prop-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }
    fn path(&self) -> PathBuf {
        self.0.join("state.sqlite3")
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// Requirement (user story 69): Accounts (with hidden flag and label) and settings written through
// the core API read back unchanged after the store is closed and reopened. Kept on the real store settings
// (Store::open): the durability check; the other properties use Store::open_for_tests.
#[hegel::test]
fn accounts_and_settings_survive_reopen(tc: TestCase) {
    let db = TempDb::new();
    let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(5));
    let mut accounts = Vec::new();
    for i in 0..n {
        accounts.push(AccountRecord {
            id: AccountId::new(format!("codex:{i}:{}", tc.draw(gs::text()))),
            provider: ProviderId::Codex,
            source: tc.draw(gs::sampled_from(vec![
                AccountSource::SignedIn,
                AccountSource::Detected,
                AccountSource::ProxyHub,
            ])),
            label: tc.draw(gs::text()),
            hidden: tc.draw(gs::booleans()),
        });
    }
    let settings = Settings {
        refresh_interval: RefreshInterval::from_secs(tc.draw(gs::integers::<u32>().min_value(60).max_value(86_400)))
            .expect("in range"),
        thresholds: tc
            .draw(gs::vecs(gs::floats::<f64>().min_value(0.0).max_value(100.0)).max_size(4))
            .into_iter()
            .map(|v| Percent::clamped(v).expect("finite"))
            .collect(),
        launch_at_login: tc.draw(gs::booleans()),
        linux_popup_corner: tc.draw(gs::sampled_from(PopupCorner::ALL.to_vec())),
        history_retention_days: tc.draw(gs::integers::<u16>()),
        appearance: tc.draw(gs::sampled_from(Appearance::ALL.to_vec())),
        popup_shortcut: match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => PopupShortcut::Default,
            1 => PopupShortcut::Off,
            _ => {
                PopupShortcut::Custom(tc.draw(gs::sampled_from(vec!["ctrl+alt+u".to_owned(), "super+shift+h".into()])))
            }
        },
        notify_burning_fast: tc.draw(gs::booleans()),
        notify_use_it_or_lose_it: tc.draw(gs::booleans()),
        time_format: tc.draw(gs::sampled_from(TimeFormat::ALL.to_vec())),
    };
    {
        let store = Store::open(&db.path()).expect("open");
        for a in &accounts {
            store.save_account(a).expect("save account");
        }
        store.save_settings(&settings).expect("save settings");
    }
    let store = Store::open(&db.path()).expect("reopen");
    let mut want_accounts = accounts.clone();
    want_accounts.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(store.accounts().expect("accounts"), want_accounts);
    assert_eq!(store.settings().expect("settings"), settings);
}

// Requirement (spec, "Local state store"): samples are kept for the retention (90 days by
// default) and then pruned: exactly the samples taken at or after now - retention remain.
#[hegel::test]
fn pruning_keeps_exactly_the_samples_inside_retention(tc: TestCase) {
    let db = TempDb::new();
    let store = Store::open_for_tests(&db.path()).expect("open");
    let now = tc.draw(gs::integers::<i64>().min_value(0).max_value(4_000_000_000));
    let retention = tc.draw(gs::sampled_from(vec![90u16, 0, 1, 30, 365]));
    let offsets = tc.draw(gs::vecs(gs::integers::<i64>().min_value(-200 * DAY).max_value(DAY)).max_size(20));
    let mut ats: Vec<i64> = offsets.iter().map(|o| now + o).collect();
    // The boundary itself, and one second outside it.
    ats.push(now - retention as i64 * DAY);
    ats.push(now - retention as i64 * DAY - 1);
    for at in &ats {
        store
            .add_sample(&HistorySample {
                account_id: AccountId::new("codex:a"),
                window_id: "codex:primary".into(),
                at: UnixTime(*at),
                percent_used: Percent::clamped(10.0).expect("finite"),
                resets_at: None,
                duration_secs: None,
            })
            .expect("add");
    }
    store.prune_history(UnixTime(now), retention).expect("prune");
    let mut want: Vec<i64> = ats
        .into_iter()
        .filter(|at| *at >= now - retention as i64 * DAY)
        .collect();
    want.sort();
    want.dedup();
    let got: Vec<i64> = store.history().expect("history").iter().map(|s| s.at.0).collect();
    assert_eq!(got, want);
}

// Requirement (review-ui P2, Dashboard history): history_since(t) returns exactly the samples
// taken at or after t, ordered by (Account, window, time). Oracle: the drawn samples themselves,
// deduplicated on their key and sorted in the test, not the store's history().
#[hegel::test]
fn history_since_is_history_filtered_at_or_after(tc: TestCase) {
    let db = TempDb::new();
    let store = Store::open_for_tests(&db.path()).expect("open");
    let ats = tc.draw(gs::vecs(gs::integers::<i64>().min_value(0).max_value(100 * DAY)).max_size(20));
    for (n, at) in ats.iter().enumerate() {
        store
            .add_sample(&HistorySample {
                account_id: AccountId::new(format!("codex:{}", n % 3)),
                window_id: format!("codex:w{}", n % 2),
                at: UnixTime(*at),
                percent_used: Percent::clamped(n as f64).expect("finite"),
                resets_at: None,
                duration_secs: None,
            })
            .expect("add");
    }
    // Often exactly a sample's time: the boundary is inclusive.
    let since = if !ats.is_empty() && tc.draw(gs::booleans()) {
        ats[tc.draw(gs::integers::<usize>().max_value(ats.len() - 1))]
    } else {
        tc.draw(gs::integers::<i64>().min_value(-DAY).max_value(101 * DAY))
    };
    // The key is (account, window, at); a later add of the same key replaces the earlier one.
    let mut want: Vec<(String, String, i64, f64)> = Vec::new();
    for (n, at) in ats.iter().enumerate() {
        let (a, w) = (format!("codex:{}", n % 3), format!("codex:w{}", n % 2));
        want.retain(|(wa, ww, t, _)| !(t == at && *wa == a && *ww == w));
        if *at >= since {
            want.push((a, w, *at, n as f64));
        }
    }
    want.sort_by(|x, y| (&x.0, &x.1, x.2).cmp(&(&y.0, &y.1, y.2)));
    let got: Vec<(String, String, i64, f64)> = store
        .history_since(UnixTime(since))
        .expect("history since")
        .into_iter()
        .map(|s| {
            (
                s.account_id.as_str().to_owned(),
                s.window_id,
                s.at.0,
                s.percent_used.value(),
            )
        })
        .collect();
    assert_eq!(got, want);
}

fn window(i: usize, pct: f64, resets_at: Option<i64>) -> UsageWindow {
    UsageWindow {
        id: format!("w{i}"),
        label: format!("w{i}"),
        percent_used: Percent::clamped(pct).expect("finite"),
        resets_at: resets_at.map(UnixTime),
        duration_secs: None,
    }
}

/// One stored history row as plain values: (account id, window id, at, percent used, resets at).
type Row = (String, String, i64, f64, Option<i64>);

// Requirement (ticket #4): each successful read adds one history sample per Usage Window of each
// Account read successfully, holding that window's id, the read time, its percent used and its
// Window Reset time; failed Accounts add none. The last Snapshot reads back equal.
#[hegel::test]
fn each_read_adds_one_sample_per_usage_window(tc: TestCase) {
    let db = TempDb::new();
    let store = Store::open_for_tests(&db.path()).expect("open");
    let reads = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
    let mut want: Vec<Row> = Vec::new();
    let mut last = None;
    for r in 0..reads {
        let n_accounts = tc.draw(gs::integers::<usize>().min_value(0).max_value(3));
        let mut accounts = Vec::new();
        for a in 0..n_accounts {
            let status = if tc.draw(gs::booleans()) {
                let pcts = tc.draw(gs::vecs(gs::floats::<f64>().min_value(0.0).max_value(100.0)).max_size(4));
                let resets: Vec<Option<i64>> = pcts
                    .iter()
                    .map(|_| {
                        tc.draw(gs::optional(
                            gs::integers::<i64>().min_value(0).max_value(4_000_000_000),
                        ))
                    })
                    .collect();
                let at = 1_800_000_000 + r as i64 * 300;
                for (i, (p, reset)) in pcts.iter().zip(&resets).enumerate() {
                    want.push((format!("codex:{a}"), format!("w{i}"), at, *p, *reset));
                }
                AccountStatus::Ok(UsageReport {
                    reset_credits: None,
                    subscription: Some("plus".into()),
                    balances: Vec::new(),
                    windows: pcts
                        .iter()
                        .zip(&resets)
                        .enumerate()
                        .map(|(i, (p, reset))| window(i, *p, *reset))
                        .collect(),
                })
            } else {
                AccountStatus::Failed(ProviderError::BackingOff {
                    provider: ProviderId::Codex,
                    retry_after_secs: Some(30),
                })
            };
            accounts.push(AccountSnapshot {
                id: format!("codex:{a}"),
                provider: ProviderId::Codex,
                source: AccountSource::Detected,
                label: format!("a{a}@example.com"),
                status,
            });
        }
        let snapshot = Snapshot {
            taken_at: UnixTime(1_800_000_000 + r as i64 * 300),
            accounts,
        };
        store.record_read(&snapshot).expect("record read");
        last = Some(snapshot);
    }
    let got: Vec<Row> = store
        .history()
        .expect("history")
        .into_iter()
        .map(|s| {
            (
                s.account_id.as_str().to_owned(),
                s.window_id,
                s.at.0,
                s.percent_used.value(),
                s.resets_at.map(|t| t.0),
            )
        })
        .collect();
    want.sort_by(|x, y| (&x.0, &x.1, x.2).cmp(&(&y.0, &y.1, y.2)));
    assert_eq!(got, want);
    assert_eq!(store.last_snapshot().expect("last snapshot"), last);
}

// Requirement (ticket #28): an Account's last read time is the latest time of its successful
// reads; it never moves backwards (a read stamped earlier, such as after a clock change, leaves it)
// and a failed, unreadable or disabled read never sets it. It survives a reopen.
#[hegel::test]
fn last_read_time_never_moves_back_and_failed_reads_never_set_it(tc: TestCase) {
    let db = TempDb::new();
    let store = Store::open_for_tests(&db.path()).expect("open");
    let mut want: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    let reads = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    for _ in 0..reads {
        let at = tc.draw(gs::integers::<i64>().min_value(1_700_000_000).max_value(1_700_010_000));
        let n_accounts = tc.draw(gs::integers::<usize>().min_value(0).max_value(3));
        let mut accounts = Vec::new();
        for a in 0..n_accounts {
            let id = format!("codex:{a}");
            let status = match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => {
                    let best = want.entry(id.clone()).or_insert(at);
                    *best = (*best).max(at);
                    AccountStatus::Ok(UsageReport {
                        reset_credits: None,
                        subscription: None,
                        balances: Vec::new(),
                        windows: Vec::new(),
                    })
                }
                1 => AccountStatus::Failed(ProviderError::Network {
                    provider: ProviderId::Codex,
                    url: "https://example.com".into(),
                    reason: "offline".into(),
                }),
                _ => AccountStatus::Disabled { reason: "off".into() },
            };
            accounts.push(AccountSnapshot {
                id,
                provider: ProviderId::Codex,
                source: AccountSource::Detected,
                label: format!("a{a}@example.com"),
                status,
            });
        }
        store
            .record_read(&Snapshot {
                taken_at: UnixTime(at),
                accounts,
            })
            .expect("record read");
        let got: Vec<(String, i64)> = store
            .last_reads()
            .expect("last reads")
            .into_iter()
            .map(|(id, t)| (id.as_str().to_owned(), t.0))
            .collect();
        let expected: Vec<(String, i64)> = want.iter().map(|(k, v)| (k.clone(), *v)).collect();
        assert_eq!(got, expected);
    }
    drop(store);
    let reopened = Store::open_for_tests(&db.path()).expect("reopen");
    let got: Vec<(String, i64)> = reopened
        .last_reads()
        .expect("last reads")
        .into_iter()
        .map(|(id, t)| (id.as_str().to_owned(), t.0))
        .collect();
    assert_eq!(got, want.into_iter().collect::<Vec<_>>());
}

// Requirement (review-ui P1 stale write; spec story 30): a read that finishes after its signed-in
// Account was removed does not bring it back. record_read never adds a SignedIn Account that is
// not stored (no row, no history, not in the stored Snapshot); Detected and Proxy Hub Accounts
// are still added when first seen.
#[hegel::test(test_cases = 100)]
fn record_read_never_adds_a_signed_in_account(tc: TestCase) {
    let db = TempDb::new();
    let store = Store::open_for_tests(&db.path()).expect("open");
    let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    let mut accounts = Vec::new();
    let mut stored_signed_in = Vec::new();
    for i in 0..n {
        let source = tc.draw(gs::sampled_from(vec![
            AccountSource::Detected,
            AccountSource::SignedIn,
            AccountSource::ProxyHub,
        ]));
        let id = format!("claude:a{i}");
        if source == AccountSource::SignedIn && tc.draw(gs::booleans()) {
            store
                .add_account_if_new(&AccountRecord {
                    id: AccountId::new(id.clone()),
                    provider: ProviderId::Claude,
                    source,
                    label: id.clone(),
                    hidden: false,
                })
                .expect("add");
            stored_signed_in.push(id.clone());
        }
        accounts.push(AccountSnapshot {
            id,
            provider: ProviderId::Claude,
            source,
            label: format!("a{i}"),
            status: AccountStatus::Ok(UsageReport {
                reset_credits: None,
                subscription: None,
                balances: Vec::new(),
                windows: vec![window(0, 10.0, None)],
            }),
        });
    }
    let snapshot = Snapshot {
        taken_at: UnixTime(1_800_000_000),
        accounts: accounts.clone(),
    };
    store.record_read(&snapshot).expect("record read");
    let kept = |a: &AccountSnapshot| a.source != AccountSource::SignedIn || stored_signed_in.contains(&a.id);
    let mut want: Vec<String> = accounts.iter().filter(|a| kept(a)).map(|a| a.id.clone()).collect();
    want.sort();
    let mut got: Vec<String> = store
        .accounts()
        .expect("accounts")
        .into_iter()
        .map(|a| a.id.as_str().to_owned())
        .collect();
    got.sort();
    assert_eq!(got, want);
    let mut hist: Vec<String> = store
        .history()
        .expect("history")
        .into_iter()
        .map(|s| s.account_id.as_str().to_owned())
        .collect();
    hist.sort();
    assert_eq!(hist, want);
    let last = store.last_snapshot().expect("last").expect("some");
    assert!(
        last.accounts.iter().all(kept),
        "a removed Account is in the stored Snapshot"
    );
}

fn read_of(id: &str, source: AccountSource, label: &str) -> AccountSnapshot {
    AccountSnapshot {
        id: id.to_owned(),
        provider: ProviderId::Codex,
        source,
        label: label.to_owned(),
        status: AccountStatus::Ok(UsageReport {
            reset_credits: None,
            subscription: None,
            balances: Vec::new(),
            windows: vec![window(0, 10.0, None)],
        }),
    }
}

// Requirement (review-ui-closure P2, frozen first-seen label): a Detected or Proxy Hub Account's
// stored label is its latest read label until the user renames it; after a Rename it stays the
// user's label; a signed-in Account's label never follows a read.
#[hegel::test(test_cases = 100)]
fn stored_label_follows_reads_until_renamed(tc: TestCase) {
    let db = TempDb::new();
    let store = Store::open_for_tests(&db.path()).expect("open");
    let source = tc.draw(gs::sampled_from(vec![
        AccountSource::Detected,
        AccountSource::ProxyHub,
        AccountSource::SignedIn,
    ]));
    let id = "codex:acct";
    if source == AccountSource::SignedIn {
        store
            .save_account(&AccountRecord {
                id: AccountId::new(id),
                provider: ProviderId::Codex,
                source,
                label: "signed".into(),
                hidden: false,
            })
            .expect("save");
    }
    let mut want = if source == AccountSource::SignedIn {
        "signed".to_owned()
    } else {
        String::new()
    };
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    let mut renamed = false;
    for k in 0..steps {
        // A Rename needs a stored Account (a Detected one is stored at its first read).
        if !want.is_empty() && tc.draw(gs::booleans()) {
            let label = format!("mine{k}");
            store.set_label(&AccountId::new(id), &label).expect("rename");
            want = label;
            renamed = true;
        } else {
            let label = format!("read{k}");
            let snapshot = Snapshot {
                taken_at: UnixTime(1_800_000_000 + k as i64),
                accounts: vec![read_of(id, source, &label)],
            };
            store.record_read(&snapshot).expect("record read");
            if source != AccountSource::SignedIn && !renamed {
                want = label;
            }
        }
        let got = store
            .accounts()
            .expect("accounts")
            .into_iter()
            .find(|a| a.id.as_str() == id);
        if want.is_empty() {
            assert!(got.is_none());
        } else {
            assert_eq!(got.expect("stored").label, want);
        }
    }
}

// Requirement (review-ui P2 remove leftovers): Remove deletes the Account's notification ledger
// entries and no other Account's, and keeps its pending Reset Credit spend (a request that may
// have reached the Provider: the stored key must survive a sign-in again to avoid a double spend).
#[hegel::test(test_cases = 100)]
fn remove_deletes_its_ledger_entries_and_keeps_its_pending_spend(tc: TestCase) {
    let db = TempDb::new();
    let store = Store::open_for_tests(&db.path()).expect("open");
    // Ids that share a prefix or hold the escaped characters must not match each other.
    let ids = ["claude:a", "claude:ab", "claude:a|b", "claude:a%7Cb"];
    let gone = tc.draw(gs::sampled_from(ids.to_vec()));
    for id in ids {
        store
            .add_account_if_new(&AccountRecord {
                id: AccountId::new(id),
                provider: ProviderId::Claude,
                source: AccountSource::SignedIn,
                label: id.into(),
                hidden: false,
            })
            .expect("add");
    }
    let kinds = ["threshold", "reset", "login"];
    let mut keys: Vec<(String, String)> = Vec::new();
    let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(10));
    for k in 0..n {
        let id = tc.draw(gs::sampled_from(ids.to_vec()));
        let kind = tc.draw(gs::sampled_from(kinds.to_vec()));
        let escaped = id.replace('%', "%25").replace('|', "%7C");
        let key = format!("{kind}|{escaped}|w|{k}");
        store.mark_notified(&key, UnixTime(k as i64)).expect("mark");
        keys.push((id.to_owned(), key));
    }
    let pending = headroom_core::spend::Pending {
        key: headroom_core::spend::SpendKey::new("k-1").expect("key"),
        offer: headroom_core::spend::Offer {
            kind: headroom_core::spend::CreditKind::Weekly,
            org: None,
            credit: "g1".into(),
            count: 1,
            ends_at: None,
        },
    };
    store
        .put_pending_spend(&AccountId::new(gone), &pending)
        .expect("pending");
    store.remove_account(&AccountId::new(gone)).expect("remove");
    for (id, key) in &keys {
        // An entry still in the ledger refuses a second mark.
        let still = !store.mark_notified(key, UnixTime(0)).expect("mark again");
        assert_eq!(still, id != gone, "{key} after removing {gone}");
    }
    let spends = store.pending_spends().expect("pending spends");
    assert_eq!(spends.len(), 1, "the pending spend was deleted");
    assert_eq!(spends[0].0.as_str(), gone);
}

// Requirement (docs/spec.md, Display preferences): a fresh store gives OpenUsage's defaults
// (countdown, amount left, Priority tab, Privacy Mode off, nothing unified), and any saved
// display preferences read back unchanged after a reopen.
#[hegel::test(test_cases = 50)]
fn display_prefs_default_then_survive_reopen(tc: TestCase) {
    use headroom_core::display::{AmountDisplay, DefaultTab, DisplayPrefs, ResetDisplay, Unify};
    let db = TempDb::new();
    let store = Store::open_for_tests(&db.path()).expect("open");
    let defaults = store.display_prefs().expect("read defaults");
    assert_eq!(defaults.reset, ResetDisplay::Countdown);
    assert_eq!(defaults.amount, AmountDisplay::Left);
    assert_eq!(defaults.default_tab, DefaultTab::Priority);
    assert!(!defaults.privacy_mode);
    assert_eq!(
        defaults.unify,
        Unify {
            claude: false,
            codex: false
        }
    );
    let prefs = DisplayPrefs {
        reset: tc.draw(gs::sampled_from(vec![ResetDisplay::Countdown, ResetDisplay::ExactTime])),
        amount: tc.draw(gs::sampled_from(vec![AmountDisplay::Used, AmountDisplay::Left])),
        default_tab: tc.draw(gs::sampled_from(vec![DefaultTab::Priority, DefaultTab::AllUsage])),
        privacy_mode: tc.draw(gs::booleans()),
        unify: Unify {
            claude: tc.draw(gs::booleans()),
            codex: tc.draw(gs::booleans()),
        },
    };
    store.save_display_prefs(&prefs).expect("save");
    drop(store);
    let store = Store::open_for_tests(&db.path()).expect("reopen");
    assert_eq!(store.display_prefs().expect("read"), prefs);
    assert_eq!(prefs.reset.toggled().toggled(), prefs.reset);
    assert_ne!(prefs.amount.toggled(), prefs.amount);
}

// Requirement (popup limit menu: Pin to Priority, Hide; stored): after any sequence of choices the
// stored limit prefs are exactly the last choice per limit with pin or hide set, they survive a
// reopen, and removing the Account drops its rows.
#[hegel::test]
fn limit_prefs_keep_the_last_choice_per_limit(tc: TestCase) {
    use std::collections::BTreeMap;
    let db = TempDb::new();
    let store = Store::open_for_tests(&db.path()).expect("open");
    let ops: Vec<(u8, u8, bool, bool)> = tc.draw(gs::vecs(gs::tuples4(
        gs::integers::<u8>().max_value(2),
        gs::integers::<u8>().max_value(3),
        gs::booleans(),
        gs::booleans(),
    )));
    let mut want: BTreeMap<(String, String), (bool, bool)> = BTreeMap::new();
    for (a, w, pinned, hidden) in &ops {
        let (a, w) = (format!("codex:a{a}"), format!("w{w}"));
        store
            .set_limit_pref(&AccountId::new(&a), &w, *pinned, *hidden)
            .expect("save");
        if *pinned || *hidden {
            want.insert((a, w), (*pinned, *hidden));
        } else {
            want.remove(&(a, w));
        }
    }
    drop(store);
    let store = Store::open_for_tests(&db.path()).expect("reopen");
    let got: BTreeMap<(String, String), (bool, bool)> = store
        .limit_prefs()
        .expect("list")
        .into_iter()
        .map(|p| ((p.account.as_str().to_owned(), p.window), (p.pinned, p.hidden)))
        .collect();
    assert_eq!(got, want);
    store.remove_account(&AccountId::new("codex:a0")).expect("remove");
    assert!(
        store
            .limit_prefs()
            .expect("list")
            .iter()
            .all(|p| p.account.as_str() != "codex:a0")
    );
}

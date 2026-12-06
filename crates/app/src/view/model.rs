//! The popup's pure model: Snapshot filters (order, stored labels, hidden) and `model()`.

use super::*;

/// The Snapshot with Account `id` moved to the front (a clicked notification opens the popup at
/// it; the popup still groups by Provider).
pub fn focused_first(mut snapshot: Snapshot, id: &str) -> Snapshot {
    if let Some(i) = snapshot.accounts.iter().position(|a| a.id == id) {
        let a = snapshot.accounts.remove(i);
        snapshot.accounts.insert(0, a);
    }
    snapshot
}

/// The Snapshot as the user set it up in Settings: each stored Account under its stored label
/// (Rename), and no signed-in Account that is no longer stored (removed while its read ran).
pub fn as_stored(mut snapshot: Snapshot, stored: &[AccountRecord]) -> Snapshot {
    let find = |id: &str| stored.iter().find(|r| r.id.as_str() == id);
    snapshot
        .accounts
        .retain(|a| a.source != AccountSource::SignedIn || find(&a.id).is_some());
    for a in &mut snapshot.accounts {
        if let Some(r) = find(&a.id) {
            a.label.clone_from(&r.label);
        }
    }
    snapshot
}

/// The Snapshot without the Accounts the user hid.
pub fn without_hidden(snapshot: &Snapshot, hidden: &[AccountId]) -> Snapshot {
    Snapshot {
        taken_at: snapshot.taken_at,
        accounts: snapshot
            .accounts
            .iter()
            .filter(|a| !hidden.iter().any(|h| h.as_str() == a.id))
            .cloned()
            .collect(),
    }
}

/// The Snapshot without the limits the user hid (limit menu Hide), so a merged card (Unify) pools
/// only the copies its members show and every summary skips them. Raw history and the Usage Feed
/// keep reading the unfiltered Snapshot.
pub fn without_hidden_limits(snapshot: &Snapshot, prefs: &[headroom_core::LimitPref]) -> Snapshot {
    let mut s = snapshot.clone();
    for a in &mut s.accounts {
        if let AccountStatus::Ok(r) = &mut a.status {
            r.windows.retain(|w| !limit_pref(prefs, &a.id, &w.id).1);
        }
    }
    s
}

/// Unify Accounts: the pins as the merged cards of `shown` carry them. A merged card
/// (`<provider>:unified`, `dashboard::displayed`) stands for every read Account of its Provider
/// in `listed` that `shown` no longer lists; it is pinned when any member is pinned, and its limit
/// is pinned when any member pinned its copy. Returns (pinned ids, limit prefs) with the merged
/// entries added to the stored ones.
pub fn unified_prefs(
    listed: &Snapshot,
    shown: &Snapshot,
    pinned: &[String],
    prefs: &[headroom_core::LimitPref],
) -> (Vec<String>, Vec<headroom_core::LimitPref>) {
    // Choices stored on a merged card's own id (the old popup wrote them) stand for no Account:
    // they are dropped, so only the members' choices count (review C view/model.rs:68).
    let merged = crate::dashboard::merged_ids(listed, shown);
    let mut pins: Vec<String> = pinned.iter().filter(|p| !merged.contains(p)).cloned().collect();
    let mut limit: Vec<headroom_core::LimitPref> = prefs
        .iter()
        .filter(|p| !merged.iter().any(|m| m == p.account.as_str()))
        .cloned()
        .collect();
    for card in shown.accounts.iter().filter(|a| merged.contains(&a.id)) {
        let members = unified_members(listed, shown, card.provider);
        if members.iter().any(|m| pinned.contains(m)) && !pins.contains(&card.id) {
            pins.push(card.id.clone());
        }
        let AccountStatus::Ok(r) = &card.status else { continue };
        for w in &r.windows {
            if members.iter().any(|m| limit_pref(prefs, m, &w.id).0) {
                limit.push(headroom_core::LimitPref {
                    account: AccountId::new(card.id.clone()),
                    window: w.id.clone(),
                    pinned: true,
                    hidden: false,
                });
            }
        }
    }
    (pins, limit)
}

/// The Accounts a merged card of `provider` stands for: the read Accounts of `listed` that the
/// shown (merged) Snapshot no longer lists.
pub fn unified_members(listed: &Snapshot, shown: &Snapshot, provider: ProviderId) -> Vec<String> {
    listed
        .accounts
        .iter()
        .filter(|a| a.provider == provider && matches!(a.status, AccountStatus::Ok(_)))
        .filter(|a| !shown.accounts.iter().any(|s| s.id == a.id))
        .map(|a| a.id.clone())
        .collect()
}

/// The row index of Account `account`'s limit `window` in `model` (the Dashboard keeps its
/// selection by window id, so hiding a row or a refresh never retargets the open drawer); None
/// when that limit is no longer shown.
pub fn limit_index(model: &Model, account: &str, window: &str) -> Option<usize> {
    model
        .sections
        .iter()
        .flat_map(|s| &s.accounts)
        .find(|a| a.id == account)?
        .limits
        .iter()
        .position(|l| l.window_id == window)
}

/// Replaces each Account's last successful reading with the one in `snapshot`, if it read.
pub fn remember_ok(last: &mut Vec<LastOk>, snapshot: &Snapshot) {
    for a in &snapshot.accounts {
        if let AccountStatus::Ok(report) = &a.status {
            last.retain(|l| l.id != a.id);
            last.push(LastOk {
                id: a.id.clone(),
                report: report.clone(),
                taken_at: snapshot.taken_at,
            });
        }
    }
}

pub(super) fn every(secs: u64) -> String {
    let m = secs.div_ceil(60).max(1);
    if m == 1 {
        "every minute".into()
    } else {
        format!("every {m} minutes")
    }
}

pub(super) fn clock(t: UnixTime, h24: bool) -> String {
    match DateTime::from_timestamp(t.0, 0) {
        Some(t) => t
            .with_timezone(&Local)
            .format(if h24 { "%H:%M" } else { "%-I:%M%P" })
            .to_string(),
        None => t.0.to_string(),
    }
}

/// Today in the local zone.
pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// The Provider list's height cap: min(720, screen height − 40) less the header and footer.
pub fn list_cap() -> f32 {
    static CAP: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        let screen = rune::displays()
            .first()
            .map_or(900.0, |d| d.size.1 as f32 / d.scale as f32);
        720f32.min(screen - 40.0) - 150.0
    })
}

pub(super) fn balance_line(b: &Balance) -> String {
    match b.limit_usd {
        Some(limit) => format!("{}: ${:.2} left of ${limit:.2}", b.label, b.remaining_usd),
        None => format!("{}: ${:.2} left", b.label, b.remaining_usd),
    }
}

pub(super) fn limits_of(account: &str, report: &UsageReport, stale: bool, input: &Input) -> Vec<Limit> {
    report
        .windows
        .iter()
        .filter(|w| !limit_pref(input.limit_prefs, account, &w.id).1)
        .map(|w| Limit {
            pinned: limit_pref(input.limit_prefs, account, &w.id).0,
            ..limit_of(w, input.now, stale, input.h24, input.thresholds, &input.prefs)
        })
        .collect()
}

/// (pinned to Priority, hidden) of one limit.
pub(crate) fn limit_pref(prefs: &[headroom_core::LimitPref], account: &str, window: &str) -> (bool, bool) {
    prefs
        .iter()
        .find(|p| p.account.as_str() == account && p.window == window)
        .map_or((false, false), |p| (p.pinned, p.hidden))
}

/// One Usage Window as a limit row under the display preferences.
pub(super) fn limit_of(
    w: &headroom_core::UsageWindow,
    now: UnixTime,
    stale: bool,
    h24: bool,
    thresholds: AlertThresholds,
    prefs: &headroom_core::display::DisplayPrefs,
) -> Limit {
    {
        {
            let current = w.is_current(now);
            let elapsed = limits::elapsed_share(w.resets_at, w.duration_secs, now).filter(|_| current);
            let percent = current.then(|| w.percent_used.value());
            let text = headroom::display::row_text(w, now, prefs.reset, prefs.amount, &Local, h24);
            Limit {
                window_id: w.id.clone(),
                pinned: false,
                label: w.label.clone(),
                percent,
                elapsed,
                amount: current.then_some(text.amount),
                amount_tip: text.amount_tooltip,
                reset: text.reset,
                reset_tip: text.reset_tooltip,
                pace: percent.zip(elapsed).map(|(p, e)| Pace::of(p, e).text()),
                stale,
                thresholds,
                targets: None,
            }
        }
    }
}

/// The Priority tab (priority::board, OpenUsage section order: Pinned, Running out, Use it or lose
/// it, All clear, Needs attention, Used up) for the shown Accounts in the user's order.
pub(super) fn priority_of(accounts: &[&AccountSnapshot], input: &Input) -> Priority {
    use headroom::priority::{self, BoardAccount, ReadStatus};
    let board_accounts: Vec<BoardAccount> = accounts
        .iter()
        .flat_map(|a| {
            let (limits, status) = match &a.status {
                AccountStatus::Ok(r) => (r.windows.clone(), ReadStatus::Current),
                AccountStatus::Failed(e) => (Vec::new(), ReadStatus::Unavailable(e.to_string())),
                AccountStatus::Unreadable(e) => (Vec::new(), ReadStatus::Unavailable(e.to_string())),
                AccountStatus::Disabled { reason } => (Vec::new(), ReadStatus::Unavailable(reason.clone())),
            };
            // Hidden limits leave the board; a limit pinned on its own joins a pinned entry of its
            // Account (the board pins whole entries).
            let account_pinned = input.pinned.contains(&a.id);
            let (pinned, rest): (Vec<_>, Vec<_>) = limits
                .into_iter()
                .filter(|w| !limit_pref(input.limit_prefs, &a.id, &w.id).1)
                .partition(|w| account_pinned || limit_pref(input.limit_prefs, &a.id, &w.id).0);
            let entry = |limits, pinned, status| BoardAccount {
                id: a.id.clone(),
                limits,
                pinned,
                unified: input.merged.contains(&a.id),
                members: Vec::new(),
                status,
            };
            let mut entries = vec![entry(rest, false, status.clone())];
            if !pinned.is_empty() {
                entries.insert(0, entry(pinned, true, ReadStatus::Current));
            }
            entries
        })
        .collect();
    let b = priority::board(&board_accounts, input.now, input.thresholds, input.use_it_or_lose_it);
    let who = |id: &str| {
        accounts.iter().find(|a| a.id == id).map_or_else(String::new, |a| {
            format!(
                "{} {}",
                a.provider.name(),
                headroom::interact::shown_name(&a.label, &input.prefs)
            )
        })
    };
    let row = |n: usize, id: &str, w: &headroom_core::UsageWindow| PriorityRow {
        key: format!("pri-{n}"),
        account_id: id.to_owned(),
        who: who(id),
        // The row's menu offers Unpin when this limit is pinned on its own (as in All usage).
        limit: Limit {
            pinned: limit_pref(input.limit_prefs, id, &w.id).0,
            ..limit_of(w, input.now, false, input.h24, input.thresholds, &input.prefs)
        },
    };
    let mut n = 0;
    let mut next = || {
        n += 1;
        n
    };
    let mut sections = Vec::new();
    let mut push = |title: &'static str, rows: Vec<PriorityRow>| {
        if !rows.is_empty() {
            sections.push(PrioritySection { title, rows });
        }
    };
    push(
        "Pinned",
        b.pinned.iter().map(|p| row(next(), &p.account, &p.window)).collect(),
    );
    push(
        "Running out",
        b.attention.iter().map(|i| row(next(), &i.account, &i.window)).collect(),
    );
    push(
        "Use it or lose it",
        b.use_it_or_lose_it
            .iter()
            .map(|i| row(next(), &i.account, &i.window))
            .collect(),
    );
    let used_up: Vec<PriorityRow> = b.used_up.iter().map(|i| row(next(), &i.account, &i.window)).collect();
    let all_clear = b.shows_clear_row;
    let notices = b
        .notices
        .iter()
        .map(|(id, why)| {
            (
                id.clone(),
                who(id),
                private_text(why, accounts.iter().find(|a| a.id == *id).copied(), input),
            )
        })
        .collect();
    let empty = match b.summary {
        priority::Summary::WaitingForUsage => Some("Waiting for the first readings…"),
        priority::Summary::NoReportedLimits => Some("No account reports a limit."),
        priority::Summary::Unavailable => Some("No account could be read."),
        priority::Summary::SomeUnread | priority::Summary::AllClear | priority::Summary::Listed => None,
    };
    Priority {
        sections,
        all_clear,
        notices,
        used_up,
        empty,
    }
}

/// Provider or file text about Account `a` (an error, a disabled reason, a login path) as the
/// popup shows it: while Privacy Mode is on, without the Account's name, id or any e-mail, keeping
/// the status words.
fn private_text(text: &str, a: Option<&AccountSnapshot>, input: &Input) -> String {
    let names: Vec<&str> = a.map_or_else(Vec::new, |a| {
        let mut n = vec![a.label.as_str(), a.id.as_str()];
        // The part of an id after its Provider key (`codex:<who>`) can be the login name.
        n.extend(a.id.split_once(':').map(|(_, who)| who));
        n
    });
    headroom::privacy::redact_text(text, &names, input.prefs.privacy_mode)
}

pub(super) fn account_view(a: &AccountSnapshot, input: &Input) -> AccountView {
    let now = input.now;
    let private = |t: String| private_text(&t, Some(a), input);
    let merged = input.merged.contains(&a.id);
    let (report, notice) = match &a.status {
        AccountStatus::Ok(r) => (Some(r), None),
        AccountStatus::Failed(e) => {
            let notice = match e {
                ProviderError::LoginBroken { provider, .. } => Notice::LoginExpired {
                    ago: (input.broken_since)(&a.id).map(|t| {
                        if now.0 - t.0 < 60 {
                            "just now".to_owned()
                        } else {
                            format!("{} ago", limits::countdown(now.0 - t.0))
                        }
                    }),
                    fix: match a.source {
                        AccountSource::Detected => format!("Sign in again in {}.", provider.local_tool()),
                        AccountSource::ProxyHub => {
                            "Sign in again on the Proxy Hub, or connect it again if its management key changed.".into()
                        }
                        _ => "Sign in again.".to_owned(),
                    },
                    sign_in: (a.source != AccountSource::ProxyHub && input.sign_in.contains(provider))
                        .then_some(*provider),
                },
                ProviderError::BackingOff { .. } => Notice::Error {
                    text: match (input.retry_at)(&a.id) {
                        Some(t) if t.0 > now.0 => format!(
                            "Couldn't read usage: rate limited. Trying again at {} (in {}).",
                            clock(t, input.h24),
                            limits::countdown(t.0 - now.0)
                        ),
                        _ => "Couldn't read usage: rate limited. Trying again soon.".into(),
                    },
                    try_again: false,
                },
                ProviderError::UnexpectedResponse { reason, .. } => Notice::Error {
                    text: private(format!(
                        "Couldn't read usage: unexpected response ({reason}). Retrying {}.",
                        every(input.interval_secs)
                    )),
                    try_again: true,
                },
                ProviderError::Network { provider, .. } => Notice::Error {
                    text: format!(
                        "Couldn't reach {}. Retrying {}.",
                        provider.name(),
                        every(input.interval_secs)
                    ),
                    try_again: true,
                },
            };
            let last = input.last_ok.iter().find(|l| l.id == a.id).map(|l| &l.report);
            (last, Some(notice))
        }
        AccountStatus::Unreadable(e) => (
            None,
            Some(Notice::Error {
                text: private(format!("Couldn't read the login: {e}")),
                try_again: true,
            }),
        ),
        AccountStatus::Disabled { reason } => (
            None,
            Some(Notice::Error {
                text: private(format!("Disabled: {reason}.")),
                try_again: false,
            }),
        ),
    };
    let stale = notice.is_some();
    AccountView {
        id: a.id.clone(),
        label: headroom::interact::shown_name(&a.label, &input.prefs),
        plan: report.and_then(|r| r.subscription.clone()),
        notice,
        limits: report.map(|r| limits_of(&a.id, r, stale, input)).unwrap_or_default(),
        balances: report
            .map(|r| r.balances.iter().map(balance_line).collect())
            .unwrap_or_default(),
        reset_credits: report.and_then(|r| r.reset_credits).filter(|n| *n > 0),
        can_spend: matches!(a.provider, ProviderId::Claude | ProviderId::Codex),
        spend: None,
        pinned: false,
        menu: headroom::interact::AccountMenu {
            pinned: false,
            relogin: match a.source {
                _ if merged => headroom::interact::Relogin::None,
                // An API-key Account replaces its key; every other Account signed in inside
                // Headroom (browser or device code: Claude … Devin, Amp, Muse, OpenCode) signs in
                // again (review C settings.rs:211).
                AccountSource::SignedIn if crate::settings::API_KEY.contains(&a.provider) => {
                    headroom::interact::Relogin::ReplaceKey
                }
                AccountSource::SignedIn => headroom::interact::Relogin::SignIn,
                _ => headroom::interact::Relogin::None,
            },
            removable: a.source == AccountSource::SignedIn && !merged,
            can_share: true,
            merged,
        },
        owners: Vec::new(),
    }
}

/// The popup model for the shown Snapshot.
pub fn model(input: &Input) -> Model {
    let footer = if input.reading {
        "Updating…".to_owned()
    } else {
        match input.snapshot {
            Some(s) if input.now.0 - s.taken_at.0 < 60 => "Updated just now".into(),
            Some(s) => format!("Updated {} ago", limits::countdown(input.now.0 - s.taken_at.0)),
            None => String::new(),
        }
    };
    let done = |header| Model {
        header,
        sections: Vec::new(),
        footer: footer.clone(),
        refreshing: input.reading,
        interval_secs: input.interval_secs,
        thresholds: input.thresholds,
        prefs: input.prefs,
        tab: input.prefs.default_tab,
        priority: Priority::default(),
    };
    let Some(snapshot) = input.snapshot else {
        return done(Header::FirstFetch);
    };
    if snapshot.is_empty() {
        // An empty Snapshot while a read runs is not yet an answer: keep the first-fetch skeleton.
        return done(if input.reading && input.last_ok.is_empty() {
            Header::FirstFetch
        } else {
            Header::NoAccounts
        });
    }
    let mut providers: Vec<ProviderId> = input
        .order
        .iter()
        .copied()
        .filter(|p| snapshot.accounts.iter().any(|a| a.provider == *p))
        .collect();
    for a in &snapshot.accounts {
        if !providers.contains(&a.provider) {
            providers.push(a.provider);
        }
    }
    let sections: Vec<Section> = providers
        .into_iter()
        .map(|p| Section {
            provider: p,
            accounts: snapshot
                .accounts
                .iter()
                .filter(|a| a.provider == p)
                .map(|a| account_view(a, input))
                .collect(),
        })
        .collect();
    let ordered: Vec<&AccountSnapshot> = sections
        .iter()
        .flat_map(|s| snapshot.accounts.iter().filter(move |a| a.provider == s.provider))
        .collect();
    let priority = priority_of(&ordered, input);
    let offline = snapshot
        .accounts
        .iter()
        .all(|a| matches!(a.status, AccountStatus::Failed(ProviderError::Network { .. })));
    let header = if offline {
        Header::Offline {
            since: input
                .last_ok
                .iter()
                .map(|l| l.taken_at)
                .max()
                .map(|t| clock(t, input.h24)),
        }
    } else {
        let fresh = || {
            snapshot.accounts.iter().filter_map(|a| match &a.status {
                AccountStatus::Ok(r) => Some((a, r)),
                _ => None,
            })
        };
        // Hidden limits leave the summary too: it names only limits the rows show.
        let visible =
            |a: &AccountSnapshot, w: &headroom_core::UsageWindow| !limit_pref(input.limit_prefs, &a.id, &w.id).1;
        let over = fresh()
            .flat_map(|(a, r)| r.current_windows(input.now).filter(move |w| visible(a, w)))
            .filter(|w| w.percent_used.value() >= f64::from(input.thresholds.warn()))
            .count();
        let next = fresh()
            .flat_map(|(a, r)| {
                r.current_windows(input.now)
                    .filter(move |w| visible(a, w))
                    .map(move |w| (a, w))
            })
            .filter_map(|(a, w)| w.resets_at.map(|t| (t, a, w)))
            .min_by_key(|(t, _, _)| t.0);
        Header::Limits {
            over,
            next_refill: next.map(|(t, a, w)| {
                // The Account's short label: never an e-mail (none left: the Provider alone).
                let short = headroom::interact::shown_name(&headroom::privacy::strip_emails(&a.label), &input.prefs)
                    .replace(headroom::privacy::MASK, "")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                let who = if short.is_empty() || input.prefs.privacy_mode {
                    a.provider.name().to_owned()
                } else {
                    format!("{} {short}", a.provider.name())
                };
                format!(
                    "Next refill: {who} {} in {}",
                    w.label.to_lowercase(),
                    limits::countdown(t.0 - input.now.0)
                )
            }),
        }
    };
    Model {
        header,
        sections,
        footer,
        refreshing: input.reading,
        interval_secs: input.interval_secs,
        thresholds: input.thresholds,
        prefs: input.prefs,
        tab: input.prefs.default_tab,
        priority,
    }
}

/// Unify Accounts: gives each unified card (`dashboard::displayed` merged it) one credit view per
/// owning Account from the listed (not merged) Snapshot, under that Account's id and name.
pub(crate) fn attach_owners(
    model: &mut Model,
    listed: &Snapshot,
    prefs: &headroom_core::display::DisplayPrefs,
    now: UnixTime,
) {
    for (merged, list) in crate::dashboard::credit_owners(listed, prefs, now) {
        for card in model
            .sections
            .iter_mut()
            .flat_map(|s| s.accounts.iter_mut())
            .filter(|a| a.id == merged)
        {
            card.owners = list
                .iter()
                .map(|(id, n)| AccountView {
                    id: id.clone(),
                    label: listed
                        .accounts
                        .iter()
                        .find(|a| &a.id == id)
                        .map_or_else(String::new, |a| headroom::interact::shown_name(&a.label, prefs)),
                    reset_credits: Some(*n),
                    spend: None,
                    owners: Vec::new(),
                    ..card.clone()
                })
                .collect();
        }
    }
}

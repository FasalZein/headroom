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

pub(super) fn source_name(s: AccountSource) -> &'static str {
    match s {
        AccountSource::SignedIn => "Signed in",
        AccountSource::Detected => "Detected",
        AccountSource::ProxyHub => "Proxy Hub",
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

pub(super) fn naive(d: CivilDate) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(d.year(), u32::from(d.month()), u32::from(d.day()))
}

/// "Renews Dec 19 · 13d" ("· today" on the day).
pub fn renews_label(next: CivilDate, today: CivilDate) -> Option<String> {
    let (n, t) = (naive(next)?, naive(today)?);
    let days = (n - t).num_days();
    let when = if days == 0 {
        "today".to_owned()
    } else {
        format!("{days}d")
    };
    Some(format!("Renews {} · {when}", n.format("%b %-d")))
}

/// Today in the local zone.
pub fn today() -> CivilDate {
    use chrono::Datelike;
    let d = Local::now().date_naive();
    match CivilDate::new(d.year(), d.month() as u8, d.day() as u8) {
        Ok(c) => c,
        Err(e) => unreachable!("chrono gave a valid date {d}: {e}"),
    }
}

/// Each Account's next Renewal Date on or after `today`, from the state store.
pub fn next_renewals(store: &headroom_core::Store, today: CivilDate) -> Vec<(String, CivilDate)> {
    match store.renewals() {
        Ok(rs) => rs
            .into_iter()
            .filter_map(|r| Some((r.account_id.as_str().to_owned(), r.schedule.next_on_or_after(today)?)))
            .collect(),
        Err(e) => {
            eprintln!("headroom: {e}");
            Vec::new()
        }
    }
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

pub(super) fn limits_of(
    report: &UsageReport,
    now: UnixTime,
    stale: bool,
    h24: bool,
    thresholds: AlertThresholds,
) -> Vec<Limit> {
    report
        .windows
        .iter()
        .map(|w| {
            let current = w.is_current(now);
            let elapsed = limits::elapsed_share(w.resets_at, w.duration_secs, now).filter(|_| current);
            let percent = current.then(|| w.percent_used.value());
            Limit {
                label: w.label.clone(),
                percent,
                elapsed,
                reset: w.resets_at.and_then(|r| limits::reset_label(r, now, &Local, h24)),
                pace: percent.zip(elapsed).map(|(p, e)| Pace::of(p, e).text()),
                stale,
                thresholds,
            }
        })
        .collect()
}

pub(super) fn account_view(a: &AccountSnapshot, input: &Input) -> AccountView {
    let now = input.now;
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
                    text: format!(
                        "Couldn't read usage: unexpected response ({reason}). Retrying {}.",
                        every(input.interval_secs)
                    ),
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
                text: format!("Couldn't read the login: {e}"),
                try_again: true,
            }),
        ),
        AccountStatus::Disabled { reason } => (
            None,
            Some(Notice::Error {
                text: format!("Disabled: {reason}."),
                try_again: false,
            }),
        ),
    };
    let stale = notice.is_some();
    AccountView {
        id: a.id.clone(),
        label: a.label.clone(),
        plan: report.and_then(|r| r.subscription.clone()),
        source: source_name(a.source),
        renews: input
            .renewals
            .iter()
            .find(|(id, _)| *id == a.id)
            .and_then(|(_, d)| renews_label(*d, input.today)),
        notice,
        limits: report
            .map(|r| limits_of(r, now, stale, input.h24, input.thresholds))
            .unwrap_or_default(),
        balances: report
            .map(|r| r.balances.iter().map(balance_line).collect())
            .unwrap_or_default(),
        reset_credits: report.and_then(|r| r.reset_credits).filter(|n| *n > 0),
        can_spend: matches!(a.provider, ProviderId::Claude | ProviderId::Codex),
        spend: None,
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
        interval_secs: input.interval_secs,
        thresholds: input.thresholds,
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
        let over = fresh()
            .flat_map(|(_, r)| r.current_windows(input.now))
            .filter(|w| w.percent_used.value() >= f64::from(input.thresholds.warn()))
            .count();
        let next = fresh()
            .flat_map(|(a, r)| r.current_windows(input.now).map(move |w| (a, w)))
            .filter_map(|(a, w)| w.resets_at.map(|t| (t, a, w)))
            .min_by_key(|(t, _, _)| t.0);
        Header::Limits {
            over,
            next_refill: next.map(|(t, a, w)| {
                format!(
                    "Next refill: {} {} {} in {}",
                    a.provider.name(),
                    a.label,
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
        interval_secs: input.interval_secs,
        thresholds: input.thresholds,
    }
}

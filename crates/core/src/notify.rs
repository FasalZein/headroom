//! Notification rules (spec, "Notifications"): which events one read makes notify-worthy, each
//! with a ledger key, so the notification ledger in the state store sends every event once,
//! across reads and restarts.
//!
//! [`Notifier`] keeps the last reading of every Usage Window and the last working read of every
//! Account, rebuilt at launch from the state store's usage history ([`Notifier::from_store`]), so
//! a restart after a failed read still compares with the last real reading.
//! [`Notifier::observe`] runs one function per rule. [`notify_each`] marks each event in the ledger
//! and posts it before marking the next.

use std::collections::BTreeMap;

use crate::account::AccountRecord;
use crate::provider::{ProviderError, ProviderId};
use crate::renewal::{CivilDate, RenewalSchedule};
use crate::snapshot::{AccountSnapshot, AccountStatus, Snapshot};
use crate::store::{HistorySample, RenewalDate, Settings, Store, StoreError};
use crate::usage::{Percent, UnixTime, UsageWindow};

/// Two Window Reset times at most this far apart belong to the same window cycle (some Providers
/// report the reset as "now + seconds left", which moves by a few seconds between reads). The
/// ledger compares reset times by this distance, so no rounding edge can split one cycle.
pub const SAME_CYCLE_SECS: i64 = 600;

/// What the rules are evaluated with: the settings' thresholds and renewal lead days.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    pub thresholds: Vec<Percent>,
    pub renewal_lead_days: u16,
}

impl Rules {
    pub fn from_settings(s: &Settings) -> Self {
        Self {
            thresholds: s.thresholds.clone(),
            renewal_lead_days: s.renewal_lead_days,
        }
    }
}

/// A notification ledger entry. Its text is stored: never change a format, add one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LedgerKey {
    /// Equal text, same event.
    Exact(String),
    /// `<prefix><time>`: the same event as any entry with this prefix whose time is at most
    /// [`SAME_CYCLE_SECS`] away (a Window Reset time that drifts between reads).
    Near { prefix: String, at: UnixTime },
}

impl LedgerKey {
    /// The text stored in the ledger.
    pub fn text(&self) -> String {
        match self {
            LedgerKey::Exact(k) => k.clone(),
            LedgerKey::Near { prefix, at } => format!("{prefix}{}", at.0),
        }
    }
}

/// A key part: `%` and `|` escaped (`%25`, `%7C`), so ids that contain `|` (a login file path
/// can) never make two events share a key.
fn part(s: &str) -> String {
    s.replace('%', "%25").replace('|', "%7C")
}

/// The Account id as it appears in its ledger keys (`<kind>|<this>|…`), for removing them.
pub(crate) fn ledger_account_part(account_id: &str) -> String {
    part(account_id)
}

/// What a notification is about.
#[derive(Clone, Debug, PartialEq)]
pub enum AlertKind {
    /// A Usage Window's percent used reached `threshold` (upward).
    Threshold {
        window: String,
        threshold: Percent,
        percent_used: Percent,
    },
    /// A Usage Window had its Window Reset.
    WindowReset { window: String },
    /// A Renewal Date is `days` days away (1 up to the lead days).
    RenewalSoon { date: CivilDate, days: i64 },
    /// A Renewal Date is today.
    RenewalToday { date: CivilDate },
    /// The Account's login went from working to broken.
    LoginBroken,
}

/// One notification to send, unless the ledger already holds its key.
#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub key: LedgerKey,
    pub account_id: String,
    pub provider: ProviderId,
    /// The Account's label (no token or key is ever in it).
    pub label: String,
    pub kind: AlertKind,
}

impl Alert {
    pub fn title(&self) -> String {
        let who = self.provider.name();
        match &self.kind {
            AlertKind::Threshold { window, threshold, .. } => {
                format!("{who} {window} passed {}%", threshold.value().round())
            }
            AlertKind::WindowReset { window } => format!("{who} {window} window reset"),
            AlertKind::RenewalSoon { days: 1, .. } => format!("{who} renews tomorrow"),
            AlertKind::RenewalSoon { days, .. } => format!("{who} renews in {days} days"),
            AlertKind::RenewalToday { .. } => format!("{who} renews today"),
            AlertKind::LoginBroken => format!("{who} login broken"),
        }
    }

    pub fn body(&self) -> String {
        let label = &self.label;
        match &self.kind {
            AlertKind::Threshold { percent_used, .. } => {
                format!("{label}: {}% used", percent_used.value().round())
            }
            AlertKind::WindowReset { .. } => format!("{label}: usage starts again from empty"),
            AlertKind::RenewalSoon { date, .. } | AlertKind::RenewalToday { date } => {
                format!("{label}: Renewal Date {date}")
            }
            AlertKind::LoginBroken => format!("{label}: sign in again to keep reading usage"),
        }
    }
}

/// A Renewal Date to remind about: a stored, shown Account's, with its label and Provider.
#[derive(Clone, Debug, PartialEq)]
pub struct RenewalTarget {
    pub account_id: String,
    pub provider: ProviderId,
    pub label: String,
    pub schedule: RenewalSchedule,
}

/// The Renewal Dates of stored Accounts that are not hidden (hidden Accounts never notify).
pub fn renewal_targets(renewals: &[RenewalDate], accounts: &[AccountRecord]) -> Vec<RenewalTarget> {
    renewals
        .iter()
        .filter_map(|r| {
            let a = accounts.iter().find(|a| a.id == r.account_id && !a.hidden)?;
            Some(RenewalTarget {
                account_id: a.id.as_str().to_owned(),
                provider: a.provider,
                label: a.label.clone(),
                schedule: r.schedule,
            })
        })
        .collect()
}

/// A Usage Window's last reading.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Last {
    percent: Percent,
    resets_at: Option<UnixTime>,
    at: UnixTime,
}

/// The last reading of every Usage Window and the last working read of every Account.
#[derive(Clone, Debug, Default)]
pub struct Notifier {
    windows: BTreeMap<(String, String), Last>,
    working: BTreeMap<String, UnixTime>,
}

fn alert(a: &AccountSnapshot, key: LedgerKey, kind: AlertKind) -> Alert {
    Alert {
        key,
        account_id: a.id.clone(),
        provider: a.provider,
        label: a.label.clone(),
        kind,
    }
}

/// Whether `w`, read at `now`, is in the same window cycle as `prev`. Windows with no Window
/// Reset time but a length run in cycles of that length counted from the Unix epoch.
fn same_cycle(prev: &Last, w: &UsageWindow, now: UnixTime) -> bool {
    match (prev.resets_at, w.resets_at) {
        (Some(x), Some(y)) => (x.0 - y.0).abs() <= SAME_CYCLE_SECS,
        (None, None) => match length(w) {
            Some(d) => prev.at.0.div_euclid(d) == now.0.div_euclid(d),
            None => true,
        },
        _ => false,
    }
}

fn length(w: &UsageWindow) -> Option<i64> {
    w.duration_secs.and_then(|d| i64::try_from(d).ok()).filter(|d| *d > 0)
}

/// Rule: a Usage Window's percent used reaches a threshold: once per threshold per window cycle.
fn threshold_alerts(
    prev: Option<&Last>,
    a: &AccountSnapshot,
    w: &UsageWindow,
    rules: &Rules,
    now: UnixTime,
) -> Vec<Alert> {
    let mut out = Vec::new();
    for t in &rules.thresholds {
        if w.percent_used.value() < t.value() {
            continue;
        }
        if prev.is_some_and(|p| same_cycle(p, w, now) && p.percent.value() >= t.value()) {
            continue;
        }
        let prefix = format!("threshold|{}|{}|{}|", part(&a.id), part(&w.id), t.value());
        let key = match (w.resets_at, length(w)) {
            (Some(at), _) => LedgerKey::Near { prefix, at },
            (None, Some(d)) => LedgerKey::Exact(format!("{prefix}d{d}:{}", now.0.div_euclid(d))),
            // No cycle known: each upward crossing is its own event.
            (None, None) => LedgerKey::Exact(format!("{prefix}at{}", now.0)),
        };
        let kind = AlertKind::Threshold {
            window: w.label.clone(),
            threshold: *t,
            percent_used: w.percent_used,
        };
        out.push(alert(a, key, kind));
    }
    out
}

/// Rule: the first reading at or after the previous reading's Window Reset time: once per cycle.
/// The reset time passing is the event, whatever the new percent.
fn reset_alert(prev: Option<&Last>, a: &AccountSnapshot, w: &UsageWindow, now: UnixTime) -> Option<Alert> {
    let reset = prev?.resets_at?;
    if now < reset {
        return None;
    }
    let key = LedgerKey::Near {
        prefix: format!("reset|{}|{}|", part(&a.id), part(&w.id)),
        at: reset,
    };
    Some(alert(
        a,
        key,
        AlertKind::WindowReset {
            window: w.label.clone(),
        },
    ))
}

/// Rule: a broken login after a working read: once per working-to-broken change, named by the
/// last working read.
fn login_alert(last_working: Option<UnixTime>, a: &AccountSnapshot) -> Option<Alert> {
    let since = last_working?;
    let key = LedgerKey::Exact(format!("login|{}|{}", part(&a.id), since.0));
    Some(alert(a, key, AlertKind::LoginBroken))
}

/// Rule: a Renewal Date 1 to N days away, and on the day: once each per renewal cycle.
fn renewal_alerts(renewals: &[RenewalTarget], lead_days: u16, today: CivilDate) -> Vec<Alert> {
    let mut out = Vec::new();
    for r in renewals {
        let Some(date) = r.schedule.next_on_or_after(today) else {
            continue;
        };
        let days = today.days_until(date);
        let id = part(&r.account_id);
        let (key, kind) = if days == 0 {
            (format!("renewal-day|{id}|{date}"), AlertKind::RenewalToday { date })
        } else if days <= i64::from(lead_days) {
            (
                format!("renewal-soon|{id}|{date}"),
                AlertKind::RenewalSoon { date, days },
            )
        } else {
            continue;
        };
        out.push(Alert {
            key: LedgerKey::Exact(key),
            account_id: r.account_id.clone(),
            provider: r.provider,
            label: r.label.clone(),
            kind,
        });
    }
    out
}

impl Notifier {
    /// Rebuilt from the latest history sample of each Usage Window (every successful read stores
    /// one) and the last Snapshot: an Account with any successful read counts as working.
    pub fn new(last: Option<&Snapshot>, history: &[HistorySample]) -> Self {
        let mut n = Self::default();
        for s in history {
            let id = s.account_id.as_str().to_owned();
            let w = n.working.entry(id.clone()).or_insert(s.at);
            *w = (*w).max(s.at);
            let last = Last {
                percent: s.percent_used,
                resets_at: s.resets_at,
                at: s.at,
            };
            let e = n.windows.entry((id, s.window_id.clone())).or_insert(last);
            if s.at >= e.at {
                *e = last;
            }
        }
        if let Some(s) = last {
            for a in &s.accounts {
                if let AccountStatus::Ok(report) = &a.status {
                    n.remember(a, &report.windows, s.taken_at);
                }
            }
        }
        n
    }

    /// The Notifier for the app's launch, from the state store.
    pub fn from_store(store: &Store) -> Result<Self, StoreError> {
        Ok(Self::new(store.last_snapshot()?.as_ref(), &store.history()?))
    }

    fn remember(&mut self, a: &AccountSnapshot, windows: &[UsageWindow], at: UnixTime) {
        let w = self.working.entry(a.id.clone()).or_insert(at);
        *w = (*w).max(at);
        for win in windows {
            let last = Last {
                percent: win.percent_used,
                resets_at: win.resets_at,
                at,
            };
            let e = self.windows.entry((a.id.clone(), win.id.clone())).or_insert(last);
            if at >= e.at {
                *e = last;
            }
        }
    }

    /// The events `snapshot` (on local day `today`) makes notify-worthy, and remembers its
    /// readings. The same event always has the same ledger key; sending each once is the ledger's
    /// job ([`notify_each`]). Pass only shown Accounts and their [`renewal_targets`].
    pub fn observe(
        &mut self,
        snapshot: &Snapshot,
        renewals: &[RenewalTarget],
        rules: &Rules,
        today: CivilDate,
    ) -> Vec<Alert> {
        let now = snapshot.taken_at;
        let mut out = Vec::new();
        for a in &snapshot.accounts {
            match &a.status {
                AccountStatus::Ok(report) => {
                    for w in &report.windows {
                        let prev = self.windows.get(&(a.id.clone(), w.id.clone()));
                        out.extend(reset_alert(prev, a, w, now));
                        out.extend(threshold_alerts(prev, a, w, rules, now));
                    }
                    self.remember(a, &report.windows, now);
                }
                AccountStatus::Failed(ProviderError::LoginBroken { .. }) => {
                    out.extend(login_alert(self.working.get(&a.id).copied(), a));
                }
                // Other failures say nothing about the login or the usage.
                _ => {}
            }
        }
        out.extend(renewal_alerts(renewals, rules.renewal_lead_days, today));
        out
    }
}

/// Where events are marked as notified (the state store's notification ledger).
pub trait Ledger {
    /// Marks the event; false when it was already marked (send nothing).
    fn mark(&self, key: &LedgerKey, at: UnixTime) -> Result<bool, StoreError>;
}

impl Ledger for Store {
    fn mark(&self, key: &LedgerKey, at: UnixTime) -> Result<bool, StoreError> {
        match key {
            LedgerKey::Exact(k) => self.mark_notified(k, at),
            LedgerKey::Near { prefix, at: t } => self.mark_notified_near(prefix, *t, SAME_CYCLE_SECS, at),
        }
    }
}

/// Marks each alert in the ledger at `at` and posts it at once when the ledger did not hold it
/// yet. Marking first means a crash in between loses a notification rather than repeating one;
/// an error stops the rest, after every alert marked so far was posted.
pub fn notify_each(
    ledger: &dyn Ledger,
    alerts: Vec<Alert>,
    at: UnixTime,
    post: &mut dyn FnMut(&Alert),
) -> Result<(), StoreError> {
    for a in alerts {
        if ledger.mark(&a.key, at)? {
            post(&a);
        }
    }
    Ok(())
}

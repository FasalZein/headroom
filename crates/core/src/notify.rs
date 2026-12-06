//! Notification rules (spec, "Notifications"): which events one read makes notify-worthy, each
//! with a stable ledger key, so the notification ledger in the state store sends every event once,
//! across reads and restarts.
//!
//! [`Notifier`] keeps the last reading of every Usage Window and every Account's last known login
//! state; [`Notifier::observe`] compares a new Snapshot with them. [`unsent`] marks the events in
//! the ledger and keeps only those not notified before.

use std::collections::BTreeMap;

use crate::provider::{ProviderError, ProviderId};
use crate::renewal::CivilDate;
use crate::snapshot::{AccountStatus, Snapshot};
use crate::store::{RenewalDate, Settings, Store, StoreError};
use crate::usage::{Percent, UnixTime, UsageWindow};

/// Two readings of one Usage Window whose Window Reset times are at most this far apart belong
/// to the same window cycle (some Providers report the reset as "now + seconds left", which moves
/// by a second or two between reads).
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
    /// The notification ledger's event key: equal for the same event, different for another.
    pub key: String,
    pub account_id: String,
    pub provider: Option<ProviderId>,
    /// The Account's label (no token or key is ever in it).
    pub label: String,
    pub kind: AlertKind,
}

impl Alert {
    pub fn title(&self) -> String {
        let who = self.provider.map_or("Headroom", |p| p.name());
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

/// An Account's login as last read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Login {
    Working,
    Broken,
}

/// The last reading of every Usage Window and the last login state of every Account.
#[derive(Clone, Debug, Default)]
pub struct Notifier {
    windows: BTreeMap<(String, String), UsageWindow>,
    logins: BTreeMap<String, Login>,
}

/// The Window Reset time rounded to the nearest [`SAME_CYCLE_SECS`]: names a window cycle in
/// ledger keys, so a reading whose reset moved by a few seconds keeps its key.
fn cycle_key(reset: UnixTime) -> i64 {
    (reset.0 + SAME_CYCLE_SECS / 2).div_euclid(SAME_CYCLE_SECS) * SAME_CYCLE_SECS
}

fn same_cycle(a: &UsageWindow, b: &UsageWindow) -> bool {
    match (a.resets_at, b.resets_at) {
        (None, None) => true,
        (Some(x), Some(y)) => (x.0 - y.0).abs() <= SAME_CYCLE_SECS,
        _ => false,
    }
}

/// Days from `a` to `b` (negative when `b` is earlier).
fn days_between(a: CivilDate, b: CivilDate) -> i64 {
    day_number(b) - day_number(a)
}

/// Days since 1970-01-01 (Howard Hinnant's days_from_civil).
fn day_number(d: CivilDate) -> i64 {
    let (m, day) = (d.month() as i64, d.day() as i64);
    let y = d.year() as i64 - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

impl Notifier {
    /// Starts from the last stored Snapshot, so a restart compares the first read with it.
    pub fn new(last: Option<&Snapshot>) -> Self {
        let mut n = Self::default();
        if let Some(s) = last {
            n.remember(s);
        }
        n
    }

    fn remember(&mut self, snapshot: &Snapshot) {
        for a in &snapshot.accounts {
            match &a.status {
                AccountStatus::Ok(report) => {
                    self.logins.insert(a.id.clone(), Login::Working);
                    for w in &report.windows {
                        self.windows.insert((a.id.clone(), w.id.clone()), w.clone());
                    }
                }
                AccountStatus::Failed(ProviderError::LoginBroken { .. }) => {
                    self.logins.insert(a.id.clone(), Login::Broken);
                }
                _ => {}
            }
        }
    }

    /// The events `snapshot` (read at `snapshot.taken_at`, on local day `today`) makes
    /// notify-worthy, and remembers its readings. The same event always has the same key; sending
    /// each key once is the ledger's job ([`unsent`]).
    pub fn observe(
        &mut self,
        snapshot: &Snapshot,
        renewals: &[RenewalDate],
        rules: &Rules,
        today: CivilDate,
    ) -> Vec<Alert> {
        let mut out = Vec::new();
        for a in &snapshot.accounts {
            let alert = |kind, key: String| Alert {
                key,
                account_id: a.id.clone(),
                provider: Some(a.provider),
                label: a.label.clone(),
                kind,
            };
            match &a.status {
                AccountStatus::Ok(report) => {
                    self.logins.insert(a.id.clone(), Login::Working);
                    for w in &report.windows {
                        let prev = self.windows.get(&(a.id.clone(), w.id.clone()));
                        // Window Reset: a reading after the previous Window Reset time shows the
                        // window emptied.
                        if let Some(p) = prev
                            && let Some(reset) = p.resets_at
                            && snapshot.taken_at >= reset
                            && w.percent_used.value() < p.percent_used.value()
                        {
                            out.push(alert(
                                AlertKind::WindowReset {
                                    window: w.label.clone(),
                                },
                                format!("reset|{}|{}|{}", a.id, w.id, cycle_key(reset)),
                            ));
                        }
                        for t in &rules.thresholds {
                            if w.percent_used.value() < t.value() {
                                continue;
                            }
                            let already = prev.is_some_and(|p| same_cycle(p, w) && p.percent_used.value() >= t.value());
                            if already {
                                continue;
                            }
                            let cycle = match w.resets_at {
                                Some(r) => cycle_key(r).to_string(),
                                // No Window Reset time: each upward crossing is its own event.
                                None => format!("at{}", snapshot.taken_at.0),
                            };
                            out.push(alert(
                                AlertKind::Threshold {
                                    window: w.label.clone(),
                                    threshold: *t,
                                    percent_used: w.percent_used,
                                },
                                format!("threshold|{}|{}|{}|{cycle}", a.id, w.id, t.value()),
                            ));
                        }
                        self.windows.insert((a.id.clone(), w.id.clone()), w.clone());
                    }
                }
                AccountStatus::Failed(ProviderError::LoginBroken { .. }) => {
                    let was = self.logins.insert(a.id.clone(), Login::Broken);
                    if was == Some(Login::Working) {
                        out.push(alert(
                            AlertKind::LoginBroken,
                            format!("login|{}|{}", a.id, snapshot.taken_at.0),
                        ));
                    }
                }
                // Other failures say nothing about the login or the usage.
                _ => {}
            }
        }
        for r in renewals {
            let Some(date) = r.schedule.next_on_or_after(today) else {
                continue;
            };
            let days = days_between(today, date);
            let id = r.account_id.as_str();
            let known = snapshot.accounts.iter().find(|a| a.id == id);
            let alert = |kind, key: String| Alert {
                key,
                account_id: id.to_owned(),
                provider: known.map(|a| a.provider),
                label: known.map_or_else(|| id.to_owned(), |a| a.label.clone()),
                kind,
            };
            if days == 0 {
                out.push(alert(
                    AlertKind::RenewalToday { date },
                    format!("renewal-day|{id}|{date}"),
                ));
            } else if days <= i64::from(rules.renewal_lead_days) {
                out.push(alert(
                    AlertKind::RenewalSoon { date, days },
                    format!("renewal-soon|{id}|{date}"),
                ));
            }
        }
        out
    }
}

/// Marks each alert in the notification ledger at `at` and returns the ones it did not hold yet:
/// those to post now. Marking first means a crash after it loses a notification rather than
/// repeating one.
pub fn unsent(store: &Store, alerts: Vec<Alert>, at: UnixTime) -> Result<Vec<Alert>, StoreError> {
    let mut out = Vec::new();
    for a in alerts {
        if store.mark_notified(&a.key, at)? {
            out.push(a);
        }
    }
    Ok(out)
}

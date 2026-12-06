//! The alert settings the Settings window edits (docs/design.md, Alerts): a warn and a critical
//! threshold, each 1–100 % with warn below critical, and the renewal lead days (0 or more).

use crate::Percent;

/// The two notification thresholds. Only `new` builds one, so warn < critical, both in 1..=100.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlertThresholds {
    warn: u8,
    critical: u8,
}

impl AlertThresholds {
    /// The defaults: warn at 80 %, critical at 95 %.
    pub const DEFAULT: AlertThresholds = AlertThresholds { warn: 80, critical: 95 };

    /// None unless 1 <= warn < critical <= 100.
    pub fn new(warn: i64, critical: i64) -> Option<Self> {
        let ok = 1 <= warn && warn < critical && critical <= 100;
        ok.then_some(AlertThresholds {
            warn: warn as u8,
            critical: critical as u8,
        })
    }

    /// The thresholds kept in settings: two ordered percents give them back, anything else is
    /// None (the window then shows the defaults).
    pub fn from_percents(p: &[Percent]) -> Option<Self> {
        match p {
            [w, c] => Self::new(w.value().round() as i64, c.value().round() as i64),
            _ => None,
        }
    }

    pub fn warn(self) -> u8 {
        self.warn
    }

    pub fn critical(self) -> u8 {
        self.critical
    }

    /// The form `Settings.thresholds` keeps: [warn, critical].
    pub fn percents(self) -> Vec<Percent> {
        [self.warn, self.critical]
            .into_iter()
            .map(|v| Percent::clamped(f64::from(v)).unwrap_or_else(|_| unreachable!("1..=100 is finite")))
            .collect()
    }
}

/// Renewal lead days as entered: None for a negative count or one over a year.
pub fn lead_days(days: i64) -> Option<u16> {
    (0..=366).contains(&days).then_some(days as u16)
}

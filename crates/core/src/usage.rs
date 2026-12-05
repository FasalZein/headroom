//! The usage report a Provider module returns for one Account.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Seconds since the Unix epoch, UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnixTime(pub i64);

/// Percent of a Usage Window used, always within 0–100.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct Percent(f64);

impl TryFrom<f64> for Percent {
    type Error = PercentError;
    fn try_from(value: f64) -> Result<Self, PercentError> {
        Self::clamped(value)
    }
}

impl From<Percent> for f64 {
    fn from(p: Percent) -> f64 {
        p.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PercentError {
    /// The Provider sent NaN or an infinity.
    NotFinite(f64),
    /// A used/limit pair whose limit is zero, negative or not finite: there is no allowance to
    /// take a percent of.
    NoLimit(f64),
}

impl fmt::Display for PercentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PercentError::NotFinite(v) => write!(f, "percent used is not a finite number: {v}"),
            PercentError::NoLimit(v) => write!(f, "limit is not a positive finite number: {v}"),
        }
    }
}

impl std::error::Error for PercentError {}

impl Percent {
    /// Normalises a Provider's percent: values below 0 become 0, above 100 become 100.
    /// A non-finite value is an unexpected response, not a percent.
    pub fn clamped(value: f64) -> Result<Self, PercentError> {
        if !value.is_finite() {
            return Err(PercentError::NotFinite(value));
        }
        Ok(Self(value.clamp(0.0, 100.0)))
    }

    pub fn value(self) -> f64 {
        self.0
    }

    /// The percent of `limit` that `used` is, clamped to 0–100. A limit that is not a positive
    /// finite number has no percent; a non-finite `used` is not a reading.
    pub fn of(used: f64, limit: f64) -> Result<Self, PercentError> {
        if !limit.is_finite() || limit <= 0.0 {
            return Err(PercentError::NoLimit(limit));
        }
        if !used.is_finite() {
            return Err(PercentError::NotFinite(used));
        }
        // A tiny limit can push the ratio to +/- infinity; that clamps like any other overflow.
        Ok(Self((used / limit * 100.0).clamp(0.0, 100.0)))
    }
}

/// One Usage Window of an Account as the Provider reported it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageWindow {
    /// Stable id within the Provider, such as `codex:primary`.
    pub id: String,
    /// Human label, such as `5-hour` or `Weekly`.
    pub label: String,
    pub percent_used: Percent,
    /// The Window Reset time, when the Provider reports one.
    pub resets_at: Option<UnixTime>,
    /// The window's span in seconds, where known.
    pub duration_secs: Option<u64>,
}

impl UsageWindow {
    /// A window whose Window Reset time has passed no longer shows its old percentage
    /// (user story 11): it is current only while `now` is before its Window Reset.
    pub fn is_current(&self, now: UnixTime) -> bool {
        match self.resets_at {
            Some(reset) => now < reset,
            None => true,
        }
    }
}

/// A money balance with no span of time (spec open question 4): an Account detail, never a
/// Usage Window. Amounts are US dollars, never negative.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Balance {
    /// Stable id within the Provider, such as `openrouter:credits`.
    pub id: String,
    /// Human label, such as `Credits`.
    pub label: String,
    pub remaining_usd: f64,
    /// The allowance the remainder is out of, where there is one (a key's spending limit).
    pub limit_usd: Option<f64>,
}

/// The span of time an allowance belongs to: its Window Reset, its length, or both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    resets_at: Option<UnixTime>,
    duration_secs: Option<u64>,
}

impl Span {
    /// None when neither the reset nor a positive length is known: then there is no span.
    pub fn new(resets_at: Option<UnixTime>, duration_secs: Option<u64>) -> Option<Self> {
        let duration_secs = duration_secs.filter(|d| *d > 0);
        (resets_at.is_some() || duration_secs.is_some()).then_some(Self {
            resets_at,
            duration_secs,
        })
    }

    pub fn resets_at(self) -> Option<UnixTime> {
        self.resets_at
    }

    pub fn duration_secs(self) -> Option<u64> {
        self.duration_secs
    }
}

/// A used/limit pair in US dollars as a Provider reports it, with its span of time if any.
#[derive(Clone, Debug, PartialEq)]
pub struct Allowance {
    pub id: String,
    pub label: String,
    pub used: f64,
    pub limit: f64,
    pub span: Option<Span>,
}

/// One reading of an Account: a Usage Window, or a balance shown as an Account detail.
#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    Window(UsageWindow),
    Balance(Balance),
}

impl Allowance {
    /// An allowance with a span of time is a Usage Window (percent of the limit used); one without
    /// is a balance (what is left of the limit). Errors when used or limit is no number.
    pub fn classify(self) -> Result<Reading, PercentError> {
        let percent_used = Percent::of(self.used, self.limit)?;
        Ok(match self.span {
            Some(span) => Reading::Window(UsageWindow {
                id: self.id,
                label: self.label,
                percent_used,
                resets_at: span.resets_at,
                duration_secs: span.duration_secs,
            }),
            None => Reading::Balance(Balance {
                id: self.id,
                label: self.label,
                remaining_usd: (self.limit - self.used.max(0.0)).max(0.0),
                limit_usd: Some(self.limit),
            }),
        })
    }
}

/// What one usage read returns for one Account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageReport {
    /// Subscription name where the Provider reports it (for example `plus`).
    pub subscription: Option<String>,
    pub windows: Vec<UsageWindow>,
    /// Balances with no span of time, shown as Account details. Absent in Snapshots stored
    /// before balances existed.
    #[serde(default)]
    pub balances: Vec<Balance>,
    /// Available Reset Credits where the Provider reports them; None when not read.
    #[serde(default)]
    pub reset_credits: Option<u32>,
}

impl UsageReport {
    /// Adds one reading to the windows or the balances.
    pub fn push(&mut self, reading: Reading) {
        match reading {
            Reading::Window(w) => self.windows.push(w),
            Reading::Balance(b) => self.balances.push(b),
        }
    }

    /// The windows that are still current at `now`, in report order.
    pub fn current_windows(&self, now: UnixTime) -> impl Iterator<Item = &UsageWindow> {
        self.windows.iter().filter(move |w| w.is_current(now))
    }
}

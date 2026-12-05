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
}

impl fmt::Display for PercentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PercentError::NotFinite(v) => write!(f, "percent used is not a finite number: {v}"),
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

/// What one usage read returns for one Account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageReport {
    /// Subscription name where the Provider reports it (for example `plus`).
    pub subscription: Option<String>,
    pub windows: Vec<UsageWindow>,
}

impl UsageReport {
    /// The windows that are still current at `now`, in report order.
    pub fn current_windows(&self, now: UnixTime) -> impl Iterator<Item = &UsageWindow> {
        self.windows.iter().filter(move |w| w.is_current(now))
    }
}

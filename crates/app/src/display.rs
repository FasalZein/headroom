//! Limit row text under the display preferences (OpenUsage `DashboardRowModel`,
//! `ResetDisplayMode`): the primary amount and reset, plus the other format for the tooltip.

use chrono::{DateTime, Datelike, Months, TimeZone};
use headroom_core::display::{AmountDisplay, ResetDisplay};
use headroom_core::{UnixTime, UsageWindow};

/// What a passed or imminent reset reads (OpenUsage `Formatters.imminent`).
pub const SOON: &str = "soon";
/// The amount of a window with no current reading (OpenUsage `WidgetData.noDataValue`).
pub const NO_DATA: &str = "—";

/// One limit row's text. Clicking the amount flips `AmountDisplay`, clicking the reset flips
/// `ResetDisplay` (both global, `DisplayPrefs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowText {
    /// "58%" (left) or "42%" (used); "—" with no current reading.
    pub amount: String,
    /// The other amount with its word: "42% used" under Left, "58% left" under Used.
    pub amount_tooltip: Option<String>,
    /// The reset in the chosen format; "soon" once it has passed; None with no reset time.
    pub reset: Option<String>,
    /// The reset in the other format; None once it has passed.
    pub reset_tooltip: Option<String>,
}

/// The row text of one Usage Window. A window whose reset has passed has no current reading.
pub fn row_text<Tz: TimeZone>(
    w: &UsageWindow,
    now: UnixTime,
    reset: ResetDisplay,
    amount: AmountDisplay,
    tz: &Tz,
    h24: bool,
) -> RowText
where
    Tz::Offset: std::fmt::Display,
{
    if !w.is_current(now) {
        return RowText {
            amount: NO_DATA.into(),
            amount_tooltip: None,
            reset: Some(SOON.to_owned()),
            reset_tooltip: None,
        };
    }
    let used = w.percent_used.value().round() as i64;
    let value = |a: AmountDisplay| match a {
        AmountDisplay::Used => used,
        AmountDisplay::Left => 100 - used,
    };
    let other = amount.toggled();
    let (reset_text, reset_tooltip) = match w.resets_at {
        None => (None, None),
        Some(at) if at.0 <= now.0 => (Some(SOON.to_owned()), None),
        Some(at) => (
            reset_reading(at, reset, now, tz, h24),
            reset_reading(at, reset.toggled(), now, tz, h24),
        ),
    };
    RowText {
        amount: format!("{}%", value(amount)),
        amount_tooltip: Some(format!("{}% {}", value(other), other.word())),
        reset: reset_text,
        reset_tooltip,
    }
}

fn reset_reading<Tz: TimeZone>(at: UnixTime, mode: ResetDisplay, now: UnixTime, tz: &Tz, h24: bool) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    match mode {
        ResetDisplay::Countdown => duration(now, at, tz),
        ResetDisplay::ExactTime => compact_clock(at, now, tz, h24),
    }
}

/// OpenUsage `Formatters.compactClock`: the time today ("14:05"), weekday + time within 7 calendar
/// days ("Thu 09:00"), else month and day ("Dec 19"). 12-hour clocks read "2:05pm".
pub fn compact_clock<Tz: TimeZone>(at: UnixTime, now: UnixTime, tz: &Tz, h24: bool) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    let at = DateTime::from_timestamp(at.0, 0)?.with_timezone(tz);
    let today = DateTime::from_timestamp(now.0, 0)?.with_timezone(tz).date_naive();
    let days = (at.date_naive() - today).num_days();
    let time = if h24 { "%H:%M" } else { "%-I:%M%P" };
    Some(if days <= 0 {
        at.format(time).to_string()
    } else if days < 7 {
        at.format(&format!("%a {time}")).to_string()
    } else {
        at.format("%b %-d").to_string()
    })
}

/// OpenUsage `Formatters.duration`: the time from `from` to `to`, rounded up to the minute, in
/// its largest unit and the next one down ("45m", "4h 12m", "2d 5h", "17d", "3mo 17d", "1y 2mo"),
/// a zero second unit left out. Years and months are calendar ones in `tz`. None when `to` is
/// not after `from` or either end is outside chrono's date range.
pub fn duration<Tz: TimeZone>(from: UnixTime, to: UnixTime, tz: &Tz) -> Option<String> {
    let secs = to.0.checked_sub(from.0)?;
    if secs <= 0 {
        return None;
    }
    let start = DateTime::from_timestamp(from.0, 0)?.with_timezone(tz);
    let end = start
        .clone()
        .checked_add_signed(chrono::TimeDelta::try_minutes(secs / 60 + i64::from(secs % 60 != 0))?)?;
    let mut months = (end.year() - start.year()) * 12 + end.month() as i32 - start.month() as i32;
    let after = |m: i32| start.clone().checked_add_months(Months::new(m.max(0) as u32));
    while months > 0 && after(months).is_none_or(|t| t > end) {
        months -= 1;
    }
    let months = months.max(0);
    let months_end = after(months)?;
    let minutes = (end - months_end).num_minutes();
    let parts = [
        (i64::from(months / 12), "y"),
        (i64::from(months % 12), "mo"),
        (minutes / 1440, "d"),
        (minutes % 1440 / 60, "h"),
        (minutes % 60, "m"),
    ];
    let first = parts.iter().position(|(n, _)| *n > 0)?;
    let shown: Vec<String> = parts[first..]
        .iter()
        .take(2)
        .filter(|(n, _)| *n > 0)
        .map(|(n, u)| format!("{n}{u}"))
        .collect();
    Some(shown.join(" "))
}

#[cfg(test)]
mod tests;

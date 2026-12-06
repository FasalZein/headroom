//! Renewal Dates: the day a Subscription next bills or runs out, entered by hand, with an
//! optional monthly or yearly recurrence (user stories 59–61).

use std::fmt;

/// A calendar day (proleptic Gregorian), always a valid date in years 1–9999.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDate {
    year: i32,
    month: u8,
    day: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidDate(pub String);

impl fmt::Display for InvalidDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid date: {}", self.0)
    }
}

impl std::error::Error for InvalidDate {}

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

impl CivilDate {
    pub const MIN_YEAR: i32 = 1;
    pub const MAX_YEAR: i32 = 9999;

    pub fn new(year: i32, month: u8, day: u8) -> Result<Self, InvalidDate> {
        if !(Self::MIN_YEAR..=Self::MAX_YEAR).contains(&year)
            || !(1..=12).contains(&month)
            || day == 0
            || day > days_in_month(year, month)
        {
            return Err(InvalidDate(format!("{year:04}-{month:02}-{day:02}")));
        }
        Ok(Self { year, month, day })
    }

    pub fn year(self) -> i32 {
        self.year
    }
    pub fn month(self) -> u8 {
        self.month
    }
    pub fn day(self) -> u8 {
        self.day
    }

    /// Parses `YYYY-MM-DD`.
    pub fn parse(s: &str) -> Result<Self, InvalidDate> {
        let bad = || InvalidDate(s.to_string());
        let mut parts = s.splitn(3, '-');
        let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(bad());
        };
        if y.len() != 4 || m.len() != 2 || d.len() != 2 {
            return Err(bad());
        }
        let y = y.parse().map_err(|_| bad())?;
        let m = m.parse().map_err(|_| bad())?;
        let d = d.parse().map_err(|_| bad())?;
        Self::new(y, m, d).map_err(|_| bad())
    }

    /// Days from `self` to `other` (negative when `other` is earlier).
    pub fn days_until(self, other: CivilDate) -> i64 {
        other.day_number() - self.day_number()
    }

    /// Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    fn day_number(self) -> i64 {
        let (m, day) = (self.month as i64, self.day as i64);
        let y = self.year as i64 - i64::from(m <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// Months counted from year 0, month 1.
    fn month_index(self) -> i64 {
        self.year as i64 * 12 + (self.month as i64 - 1)
    }

    /// This date `months` later, the day clamped to the target month's length
    /// (Jan 31 + 1 month = Feb 28 or 29). None past year 9999.
    pub fn add_months(self, months: u32) -> Option<Self> {
        let idx = self.month_index() + months as i64;
        let year = i32::try_from(idx.div_euclid(12)).ok()?;
        let month = (idx.rem_euclid(12) + 1) as u8;
        if year > Self::MAX_YEAR {
            return None;
        }
        let day = self.day.min(days_in_month(year, month));
        Some(Self { year, month, day })
    }
}

impl fmt::Display for CivilDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Recurrence {
    /// A single date (for example a Subscription that runs out).
    Once,
    Monthly,
    Yearly,
}

impl Recurrence {
    pub fn key(self) -> &'static str {
        match self {
            Recurrence::Once => "once",
            Recurrence::Monthly => "monthly",
            Recurrence::Yearly => "yearly",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "once" => Some(Recurrence::Once),
            "monthly" => Some(Recurrence::Monthly),
            "yearly" => Some(Recurrence::Yearly),
            _ => None,
        }
    }

    fn step_months(self) -> Option<u32> {
        match self {
            Recurrence::Once => None,
            Recurrence::Monthly => Some(1),
            Recurrence::Yearly => Some(12),
        }
    }
}

/// The date the user entered and how it repeats. Each occurrence is counted from the entered
/// date, so a Jan 31 monthly renewal falls on Feb 28 (29 in a leap year) and then Mar 31 again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RenewalSchedule {
    pub anchor: CivilDate,
    pub recurrence: Recurrence,
}

impl RenewalSchedule {
    /// The first occurrence on or after `today`. None for a past one-off date, or when the next
    /// occurrence falls after year 9999.
    pub fn next_on_or_after(self, today: CivilDate) -> Option<CivilDate> {
        if self.anchor >= today {
            return Some(self.anchor);
        }
        let step = self.recurrence.step_months()? as i64;
        let gap = today.month_index() - self.anchor.month_index();
        // The occurrence in today's month (or the step before it) is at most one step early.
        let mut k = (gap / step).max(0);
        loop {
            let d = self.anchor.add_months(u32::try_from(k * step).ok()?)?;
            if d >= today {
                return Some(d);
            }
            k += 1;
        }
    }
}

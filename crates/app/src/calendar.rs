//! The Dashboard's month calendar (#26, docs/design.md Calendar): a Monday-first grid of whole
//! weeks around one month, and the marks placed on its days (up to 3 per day).

use chrono::{Datelike, Duration, NaiveDate};
use headroom_core::renewal::{CivilDate, RenewalSchedule};

use crate::limits::Level;

/// One day cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub date: CivilDate,
    /// False for the leading and trailing days of the neighbouring months (drawn `faint`).
    pub in_month: bool,
}

/// A mark on a day: a Window Reset in its state, or a Renewal Date (diamond).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Refill(Level),
    Renewal,
}

/// Marks drawn per day at most.
pub const MAX_MARKS: usize = 3;

fn naive(d: CivilDate) -> NaiveDate {
    match NaiveDate::from_ymd_opt(d.year(), u32::from(d.month()), u32::from(d.day())) {
        Some(n) => n,
        None => unreachable!("CivilDate {d:?} is a valid date"),
    }
}

fn civil(n: NaiveDate) -> Option<CivilDate> {
    CivilDate::new(n.year(), n.month() as u8, n.day() as u8).ok()
}

/// Whole weeks, Monday first, from the Monday on or before the 1st to the Sunday on or after the
/// month's last day (4 to 6 weeks). Empty only at the ends of CivilDate's range.
pub fn month_grid(year: i32, month: u8) -> Vec<Cell> {
    let Some(first) = NaiveDate::from_ymd_opt(year, u32::from(month), 1) else {
        return Vec::new();
    };
    let last = headroom_core::renewal::days_in_month(year, month);
    let start = first - Duration::days(i64::from(first.weekday().num_days_from_monday()));
    let end_day = first + Duration::days(i64::from(last) - 1);
    let end = end_day + Duration::days(6 - i64::from(end_day.weekday().num_days_from_monday()));
    let mut out = Vec::new();
    let mut d = start;
    while d <= end {
        match civil(d) {
            Some(date) => out.push(Cell {
                date,
                in_month: d.month() == u32::from(month) && d.year() == year,
            }),
            None => return Vec::new(),
        }
        d += Duration::days(1);
    }
    out
}

/// The grid index of `date`, if the grid shows it.
pub fn cell_of(grid: &[Cell], date: CivilDate) -> Option<usize> {
    let first = grid.first()?;
    let i = usize::try_from((naive(date) - naive(first.date)).num_days()).ok()?;
    (i < grid.len()).then_some(i)
}

/// The marks of each cell, in input order, at most `MAX_MARKS`; a Renewal Date is never dropped
/// for a refill (it goes first in its cell). Marks on days the grid does not show are left out.
pub fn place(grid: &[Cell], marks: &[(CivilDate, Mark)]) -> Vec<Vec<Mark>> {
    let mut out = vec![Vec::new(); grid.len()];
    for want in [true, false] {
        for (d, m) in marks {
            if (*m == Mark::Renewal) != want {
                continue;
            }
            if let Some(i) = cell_of(grid, *d)
                && out[i].len() < MAX_MARKS
            {
                out[i].push(*m);
            }
        }
    }
    out
}

/// Every occurrence of a Renewal Date's schedule from `from` to `to` (both included), in order:
/// a monthly or yearly renewal repeats in the range, a one-off date shows once.
pub fn occurrences(s: RenewalSchedule, from: CivilDate, to: CivilDate) -> Vec<CivilDate> {
    let mut out = Vec::new();
    let mut next = s.next_on_or_after(from);
    while let Some(d) = next.filter(|d| *d <= to) {
        out.push(d);
        next = civil(naive(d) + Duration::days(1)).and_then(|after| s.next_on_or_after(after));
    }
    out
}

/// Today's month as (year, month).
pub fn month_of(d: CivilDate) -> (i32, u8) {
    (d.year(), d.month())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::TestCase;
    use hegel::generators as gs;

    fn draw_month(tc: &TestCase) -> (i32, u8) {
        // Leap years, century years and every month end come up often in this range.
        (
            tc.draw(gs::integers::<i32>().min_value(1898).max_value(2104)),
            tc.draw(gs::integers::<u8>().min_value(1).max_value(12)),
        )
    }

    // Requirement (#26, docs/design.md Calendar): 7 columns Monday first, whole weeks; every day
    // of the month once, in order, in its weekday column, including month ends and Feb 29.
    #[hegel::test(test_cases = 500)]
    fn grid_is_whole_weeks_holding_each_day_of_the_month_once(tc: TestCase) {
        let (y, m) = draw_month(&tc);
        let g = month_grid(y, m);
        assert_eq!(g.len() % 7, 0, "{y}-{m}: {} cells", g.len());
        assert!((28..=42).contains(&g.len()));
        for (i, c) in g.iter().enumerate() {
            assert_eq!(
                naive(c.date).weekday().num_days_from_monday() as usize,
                i % 7,
                "{c:?} in column {}",
                i % 7
            );
            if i > 0 {
                assert_eq!(naive(c.date) - naive(g[i - 1].date), Duration::days(1));
            }
        }
        let days: Vec<u8> = g.iter().filter(|c| c.in_month).map(|c| c.date.day()).collect();
        let n = headroom_core::renewal::days_in_month(y, m);
        assert_eq!(days, (1..=n).collect::<Vec<_>>());
        assert!(
            g.iter()
                .filter(|c| c.in_month)
                .all(|c| c.date.month() == m && c.date.year() == y)
        );
        // No whole week of another month.
        assert!(g[..7].iter().any(|c| c.in_month) && g[g.len() - 7..].iter().any(|c| c.in_month));
    }

    // Requirement (#26): Renewal Dates repeat monthly or yearly on the right days of a month view
    // (counted from the entered date, so a 31st clamps to short months and Feb 29 to Feb 28);
    // a one-off date shows once; nothing outside the view.
    #[hegel::test(test_cases = 500)]
    fn renewals_repeat_on_their_days_in_a_month_view(tc: TestCase) {
        use headroom_core::renewal::Recurrence;
        let (y, m) = draw_month(&tc);
        let g = month_grid(y, m);
        let (from, to) = (g[0].date, g[g.len() - 1].date);
        let ay = tc.draw(gs::integers::<i32>().min_value(y - 3).max_value(y + 1));
        let am = tc.draw(gs::integers::<u8>().min_value(1).max_value(12));
        let ad = tc.draw(
            gs::integers::<u8>()
                .min_value(1)
                .max_value(headroom_core::renewal::days_in_month(ay, am)),
        );
        let recurrence = tc.draw(gs::sampled_from(vec![
            Recurrence::Once,
            Recurrence::Monthly,
            Recurrence::Yearly,
        ]));
        let anchor = CivilDate::new(ay, am, ad).expect("valid");
        let s = RenewalSchedule { anchor, recurrence };
        let got = occurrences(s, from, to);
        // Reference (chrono, not the code's own add_months): step the entered date by whole
        // months, clamped to the month's end, and keep the ones in view.
        let step = match recurrence {
            Recurrence::Once => 0,
            Recurrence::Monthly => 1,
            Recurrence::Yearly => 12,
        };
        let mut want = Vec::new();
        for k in 0..=60u32.checked_div(step).unwrap_or(0) {
            if let Some(d) = naive(anchor)
                .checked_add_months(chrono::Months::new(k * step))
                .and_then(civil)
                && from <= d
                && d <= to
                && !want.contains(&d)
            {
                want.push(d);
            }
        }
        assert_eq!(got, want, "{s:?} in {from:?}..={to:?}");
    }

    // Requirement (#26): a mark lands on its own day's cell, at most 3 per day, renewals kept
    // first; marks outside the grid are left out.
    #[hegel::test(test_cases = 300)]
    fn marks_land_on_their_day_capped_with_renewals_first(tc: TestCase) {
        let (y, m) = draw_month(&tc);
        let g = month_grid(y, m);
        let first = naive(g[0].date);
        let marks: Vec<(CivilDate, Mark)> = tc
            .draw(gs::vecs(gs::tuples2(
                gs::integers::<i64>().min_value(-10).max_value(50),
                gs::integers::<u8>().min_value(0).max_value(3),
            )))
            .into_iter()
            .filter_map(|(off, k)| {
                let mark = match k {
                    0 => Mark::Renewal,
                    1 => Mark::Refill(Level::Normal),
                    2 => Mark::Refill(Level::Warn),
                    _ => Mark::Refill(Level::Critical),
                };
                civil(first + Duration::days(off)).map(|d| (d, mark))
            })
            .collect();
        let placed = place(&g, &marks);
        assert_eq!(placed.len(), g.len());
        for (i, cell) in g.iter().enumerate() {
            let on_day: Vec<Mark> = marks.iter().filter(|(d, _)| *d == cell.date).map(|(_, m)| *m).collect();
            // The day's renewals, then its refills, each in input order, the first MAX_MARKS kept.
            let mut want: Vec<Mark> = on_day.iter().copied().filter(|m| *m == Mark::Renewal).collect();
            want.extend(on_day.iter().copied().filter(|m| *m != Mark::Renewal));
            want.truncate(MAX_MARKS);
            assert_eq!(placed[i], want, "day {:?}", cell.date);
        }
        let shown: usize = placed.iter().map(Vec::len).sum();
        let in_grid = marks.iter().filter(|(d, _)| cell_of(&g, *d).is_some()).count();
        assert!(shown <= in_grid);
    }
}

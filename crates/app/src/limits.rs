//! Pure rules behind the Hairline limit row (docs/design.md): state level, pace and the Window
//! Reset label. Shared by the tray popup and the Dashboard.

use chrono::{DateTime, TimeZone};
use headroom_core::{AlertThresholds, UnixTime};

/// The state a percent used puts a limit in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Normal,
    Warn,
    Critical,
}

impl Level {
    /// The level at the user's thresholds (Settings → Alerts; docs/design.md: "warn and crit
    /// replace it at the thresholds").
    pub fn of(percent_used: f64, t: AlertThresholds) -> Self {
        if percent_used >= f64::from(t.critical()) {
            Level::Critical
        } else if percent_used >= f64::from(t.warn()) {
            Level::Warn
        } else {
            Level::Normal
        }
    }
}

/// Points of slack either side of even use that still read "On pace".
pub const ON_PACE_POINTS: f64 = 5.0;

/// Percent used against the elapsed share of the window (docs/design.md, Pace).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    OnPace,
    /// Used this many points more than the elapsed share.
    Ahead(u32),
    /// Used this many points less than the elapsed share.
    Under(u32),
}

impl Pace {
    /// `elapsed` is the elapsed share of the window, 0..=1.
    pub fn of(percent_used: f64, elapsed: f64) -> Self {
        let delta = percent_used - elapsed * 100.0;
        // |delta| <= 100 + 100, so the rounded value fits in u32.
        let n = delta.abs().round() as u32;
        if delta > ON_PACE_POINTS {
            Pace::Ahead(n)
        } else if delta < -ON_PACE_POINTS {
            Pace::Under(n)
        } else {
            Pace::OnPace
        }
    }

    pub fn text(self) -> String {
        match self {
            Pace::OnPace => "On pace".into(),
            Pace::Ahead(n) => format!("{n}% ahead"),
            Pace::Under(n) => format!("{n}% under"),
        }
    }
}

/// The elapsed share of a window, 1 − time to reset ÷ window length, clamped to 0..=1. None when
/// the Provider gives no reset time or no window length (the pace tick is then hidden).
pub fn elapsed_share(resets_at: Option<UnixTime>, duration_secs: Option<u64>, now: UnixTime) -> Option<f64> {
    let reset = resets_at?;
    let length = duration_secs.filter(|d| *d > 0)? as f64;
    let left = (reset.0 as f64) - (now.0 as f64);
    Some((1.0 - left / length).clamp(0.0, 1.0))
}

/// The usage bar's tooltip (OpenUsage: where the current pace lands at reset): the pace words,
/// then the % used at the reset at the average rate so far (% used ÷ elapsed share), or that it
/// runs out first. `elapsed` is the elapsed share of the window, 0..=1.
pub fn pace_tip(percent_used: f64, elapsed: f64) -> String {
    let pace = Pace::of(percent_used, elapsed).text();
    if percent_used <= 0.0 {
        return format!("{pace}. Nothing used yet at this pace.");
    }
    if elapsed <= 0.0 {
        return format!("{pace}. Too early to tell where this pace lands.");
    }
    let at_reset = percent_used / elapsed;
    // Exactly 100% at the refill lasts (history::project: runs out only strictly before it).
    if at_reset > 100.0 {
        format!("{pace}. At this pace it runs out before it refills.")
    } else {
        format!(
            "{pace}. At this pace about {}% is used when it refills.",
            at_reset.round()
        )
    }
}

/// A countdown: "<1m", "22m", "1h 05m", "3d 22h". Negative input counts as 0.
pub fn countdown(secs: i64) -> String {
    let s = secs.max(0);
    let (d, h, m) = (s / 86_400, s % 86_400 / 3600, s % 3600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        "<1m".into()
    }
}

/// The Window Reset label: a countdown under 24 h, weekday + time under 7 days ("Thu 09:00", or
/// "Thu 9:00am" on a 12-hour clock), the date beyond. None once the reset has passed (the window
/// then shows no percent).
pub fn reset_label<Tz: TimeZone>(reset: UnixTime, now: UnixTime, tz: &Tz, h24: bool) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    let left = reset.0.checked_sub(now.0)?;
    if left <= 0 {
        return None;
    }
    if left < 86_400 {
        return Some(countdown(left));
    }
    let at = DateTime::from_timestamp(reset.0, 0)?.with_timezone(tz);
    Some(if left < 7 * 86_400 {
        at.format(if h24 { "%a %H:%M" } else { "%a %-I:%M%P" }).to_string()
    } else {
        at.format("%b %-d").to_string()
    })
}

/// A Reset Credit's expiry: month, day and the clock time on the user's clock ("Mar 5, 14:00", or
/// "Mar 5, 2:00pm" on a 12-hour clock). None for a time chrono cannot place.
pub fn expiry_label<Tz: TimeZone>(at: UnixTime, tz: &Tz, h24: bool) -> Option<String>
where
    Tz::Offset: std::fmt::Display,
{
    let at = DateTime::from_timestamp(at.0, 0)?.with_timezone(tz);
    Some(
        at.format(if h24 { "%b %-d, %H:%M" } else { "%b %-d, %-I:%M%P" })
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Datelike, FixedOffset, Timelike};
    use hegel::TestCase;
    use hegel::generators as gs;

    /// Parses a countdown back to (days, hours, minutes); None for "<1m".
    fn parse_countdown(s: &str) -> Option<(i64, i64, i64)> {
        if s == "<1m" {
            return None;
        }
        let (mut d, mut h, mut m) = (0, 0, 0);
        for part in s.split(' ') {
            let (n, unit) = part.split_at(part.len() - 1);
            let n: i64 = n.parse().unwrap_or_else(|e| panic!("{s}: {part}: {e}"));
            match unit {
                "d" => d = n,
                "h" => h = n,
                "m" => m = n,
                _ => panic!("{s}: unit {unit}"),
            }
        }
        Some((d, h, m))
    }

    // Requirement (design Pace): the elapsed share is 1 − time to reset ÷ window length within
    // 0..=1, and the pace word follows percent used − elapsed share: within ±5 points "On pace",
    // above "N% ahead", below "N% under", N the rounded difference.
    #[hegel::test(test_cases = 1000)]
    fn pace_follows_percent_used_against_elapsed_share(tc: TestCase) {
        let now = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
        let length = tc.draw(gs::integers::<u64>().min_value(1).max_value(400 * 86_400));
        let left = tc.draw(gs::integers::<i64>().min_value(-(1 << 30)).max_value(1 << 30));
        let used = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0));
        let elapsed = elapsed_share(Some(UnixTime(now + left)), Some(length), UnixTime(now)).expect("both given");
        assert!((0.0..=1.0).contains(&elapsed), "{elapsed}");
        let want = (1.0 - left as f64 / length as f64).clamp(0.0, 1.0);
        assert!((elapsed - want).abs() < 1e-9, "{elapsed} vs {want}");
        let delta = used - elapsed * 100.0;
        match Pace::of(used, elapsed) {
            Pace::OnPace => assert!(delta.abs() <= ON_PACE_POINTS, "{delta}"),
            Pace::Ahead(n) => {
                assert!(delta > ON_PACE_POINTS, "{delta}");
                assert_eq!(n as f64, delta.round(), "{delta}");
            }
            Pace::Under(n) => {
                assert!(delta < -ON_PACE_POINTS, "{delta}");
                assert_eq!(n as f64, (-delta).round(), "{delta}");
            }
        }
    }

    // Requirement (OpenUsage bar tooltip: where the current pace lands at reset): the tooltip says
    // it runs out exactly when the drawer's time-based projection (history::project) does, and
    // otherwise names a % below 100 that is at least the % used now.
    #[hegel::test(test_cases = 1000)]
    fn pace_tip_agrees_with_the_runs_out_projection(tc: TestCase) {
        let duration = tc.draw(gs::integers::<u64>().min_value(60).max_value(40 * 86_400));
        let since = tc.draw(gs::integers::<i64>().min_value(1).max_value(duration as i64 - 1));
        let used = tc.draw(gs::floats::<f64>().min_value(0.01).max_value(99.99));
        let now = 1_800_000_000_i64;
        let resets_at = now - since + duration as i64;
        let elapsed = elapsed_share(Some(UnixTime(resets_at)), Some(duration), UnixTime(now)).expect("both given");
        // Away from the exact boundary, where whole-second rounding in project decides.
        tc.assume(((used / elapsed) - 100.0).abs() > 0.01);
        let tip = pace_tip(used, elapsed);
        let runs_out = matches!(
            crate::history::project(used, now, resets_at, duration),
            Some(crate::history::Projection::RunsOut { .. })
        );
        assert_eq!(tip.contains("runs out"), runs_out, "{tip} ({used}% at {elapsed})");
        if !runs_out {
            let n: f64 = tip
                .split("about ")
                .nth(1)
                .and_then(|s| s.split('%').next())
                .and_then(|s| s.parse().ok())
                .unwrap_or_else(|| panic!("no % in {tip}"));
            assert!(n <= 100.0 && n >= used.round(), "{tip} ({used}%)");
        }
        assert!(tip.starts_with(&Pace::of(used, elapsed).text()), "{tip}");
    }

    // Requirement (review C limits.rs:80; history::project's contract): at exactly the pace that
    // uses 100% at the refill the tooltip agrees with the drawer that it lasts, and use with no
    // elapsed time never reads "Nothing used yet".
    #[test]
    fn pace_tip_boundaries_match_the_projection() {
        // 50% used halfway through a week: project says Lasts.
        let now = 1_800_000_000_i64;
        let week = 7 * 86_400_u64;
        let resets_at = now + week as i64 / 2;
        assert_eq!(
            crate::history::project(50.0, now, resets_at, week),
            Some(crate::history::Projection::Lasts)
        );
        assert!(!pace_tip(50.0, 0.5).contains("runs out"), "{}", pace_tip(50.0, 0.5));
        assert!(pace_tip(50.0, 0.5).contains("about 100%"), "{}", pace_tip(50.0, 0.5));
        assert!(!pace_tip(5.0, 0.0).contains("Nothing used"), "{}", pace_tip(5.0, 0.0));
        assert!(pace_tip(0.0, 0.3).contains("Nothing used"));
    }

    // Requirement (design Pace): using more of a window never reads as less ahead.
    #[hegel::test(test_cases = 1000)]
    fn pace_never_drops_as_use_grows(tc: TestCase) {
        let elapsed = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(1.0));
        let a = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0));
        let b = tc.draw(gs::floats::<f64>().min_value(a).max_value(100.0));
        let rank = |p: Pace| match p {
            Pace::Under(n) => -(n as i64),
            Pace::OnPace => 0,
            Pace::Ahead(n) => n as i64,
        };
        let (pa, pb) = (Pace::of(a, elapsed), Pace::of(b, elapsed));
        assert!(rank(pa) <= rank(pb), "{a} -> {pa:?}, {b} -> {pb:?} at {elapsed}");
    }

    // Requirement (design Pace): no window length or no reset time hides the pace (no tick).
    #[hegel::test(test_cases = 200)]
    fn no_pace_without_window_length_or_reset(tc: TestCase) {
        let now = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
        let reset = tc.draw(gs::optional(gs::integers::<i64>().min_value(0).max_value(1 << 40)));
        assert_eq!(elapsed_share(reset.map(UnixTime), None, UnixTime(now)), None);
        assert_eq!(elapsed_share(reset.map(UnixTime), Some(0), UnixTime(now)), None);
        assert_eq!(elapsed_share(None, Some(3600), UnixTime(now)), None);
    }

    // Requirement (Reset Credits listed one by one): each credit's expiry shows its month, day and
    // clock time in the local zone on the user's 12/24-hour clock.
    #[hegel::test(test_cases = 1000)]
    fn expiry_label_reads_back(tc: TestCase) {
        let t = tc.draw(gs::integers::<i64>().min_value(0).max_value(4_000_000_000));
        let offset_min = tc.draw(gs::integers::<i32>().min_value(-14 * 60).max_value(14 * 60));
        let tz = FixedOffset::east_opt(offset_min * 60).expect("within ±14h");
        let h24 = tc.draw(gs::booleans());
        let label = expiry_label(UnixTime(t), &tz, h24).expect("in range");
        let at = DateTime::from_timestamp(t, 0).expect("in range").with_timezone(&tz);
        let month = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ][at.month0() as usize];
        let time = if h24 {
            format!("{:02}:{:02}", at.hour(), at.minute())
        } else {
            let (pm, h12) = at.hour12();
            format!("{h12}:{:02}{}", at.minute(), if pm { "pm" } else { "am" })
        };
        assert_eq!(label, format!("{month} {}, {time}", at.day()));
    }

    // Requirement (design Layout, Reset time): under 24 h a countdown that reads back to the
    // whole minutes left ("<1m" under a minute); under 7 days weekday + 24 h time of the reset in
    // the local zone; beyond, the month and day; nothing once the reset has passed.
    #[hegel::test(test_cases = 1000)]
    fn reset_label_by_time_left(tc: TestCase) {
        let now = tc.draw(gs::integers::<i64>().min_value(0).max_value(4_000_000_000));
        let left = tc.draw(gs::integers::<i64>().min_value(-86_400).max_value(400 * 86_400));
        let offset_min = tc.draw(gs::integers::<i32>().min_value(-14 * 60).max_value(14 * 60));
        let tz = FixedOffset::east_opt(offset_min * 60).expect("within ±14h");
        let h24 = tc.draw(gs::booleans());
        let label = reset_label(UnixTime(now + left), UnixTime(now), &tz, h24);
        if left <= 0 {
            assert_eq!(label, None);
            return;
        }
        let label = label.expect("reset ahead");
        let at = DateTime::from_timestamp(now + left, 0)
            .expect("in range")
            .with_timezone(&tz);
        if left < 86_400 {
            match parse_countdown(&label) {
                None => assert!(left < 60, "{label} for {left}s"),
                Some((d, h, m)) => {
                    assert_eq!(d, 0, "{label}");
                    assert_eq!(h * 60 + m, left / 60, "{label} for {left}s");
                    if h > 0 {
                        assert!(label.ends_with(&format!("{m:02}m")), "{label}");
                    }
                }
            }
        } else if left < 7 * 86_400 {
            let weekday =
                ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][at.weekday().num_days_from_monday() as usize];
            if h24 {
                assert_eq!(label, format!("{weekday} {:02}:{:02}", at.hour(), at.minute()));
            } else {
                let (pm, h12) = at.hour12();
                let half = if pm { "pm" } else { "am" };
                assert_eq!(label, format!("{weekday} {h12}:{:02}{half}", at.minute()));
            }
        } else {
            let month = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ][at.month0() as usize];
            assert_eq!(label, format!("{month} {}", at.day()));
        }
    }

    // Requirement (design Copy, countdowns): any duration reads back to its whole days and hours
    // ("3d 22h") from a day up, its hours and minutes below.
    #[hegel::test(test_cases = 1000)]
    fn countdown_reads_back(tc: TestCase) {
        let secs = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
        let s = countdown(secs);
        match parse_countdown(&s) {
            None => assert!(secs < 60, "{s} for {secs}"),
            Some((d, h, m)) if secs >= 86_400 => {
                assert_eq!((d, m), (secs / 86_400, 0), "{s}");
                assert_eq!(d * 24 + h, secs / 3600, "{s}");
            }
            Some((d, h, m)) => {
                assert_eq!(d, 0, "{s}");
                assert_eq!(h * 60 + m, secs / 60, "{s}");
            }
        }
    }

    // Requirement (design Tokens, state thresholds; review-ui P1): warn at >= the user's warn
    // threshold, critical at >= their critical one, for any valid Settings → Alerts pair.
    #[hegel::test(test_cases = 500)]
    fn level_by_threshold(tc: TestCase) {
        let warn = tc.draw(gs::integers::<i64>().min_value(1).max_value(99));
        let critical = tc.draw(gs::integers::<i64>().min_value(warn + 1).max_value(100));
        let t = AlertThresholds::new(warn, critical).expect("valid thresholds");
        let p = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0));
        let want = if p >= critical as f64 {
            Level::Critical
        } else if p >= warn as f64 {
            Level::Warn
        } else {
            Level::Normal
        };
        assert_eq!(Level::of(p, t), want, "{p} at {warn}/{critical}");
    }
}

use super::*;
use chrono::FixedOffset;
use headroom_core::Percent;
use hegel::TestCase;
use hegel::generators as gs;

fn window(used: f64, resets_at: Option<i64>) -> UsageWindow {
    UsageWindow {
        id: "w".into(),
        label: "Weekly".into(),
        percent_used: Percent::clamped(used).expect("finite"),
        resets_at: resets_at.map(UnixTime),
        duration_secs: Some(7 * 86_400),
    }
}

/// Parses "1y 2mo", "4h 12m" into (unit, n) pairs.
fn parts(s: &str) -> Vec<(String, i64)> {
    s.split(' ')
        .map(|p| {
            let i = p.find(|c: char| c.is_ascii_alphabetic()).expect("a unit");
            (p[i..].to_owned(), p[..i].parse().expect("a number"))
        })
        .collect()
}

// Requirement (OpenUsage DashboardRowModel): the amount shows the chosen side, the tooltip the
// other side with its word, and the two add up to 100; the reset shows the chosen format and
// the tooltip the other one; a window past its reset has no current reading.
#[hegel::test(test_cases = 500)]
fn row_shows_chosen_format_and_tooltip_the_other(tc: TestCase) {
    let now = tc.draw(gs::integers::<i64>().min_value(0).max_value(4_000_000_000));
    let used = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0));
    let left = tc.draw(gs::optional(gs::integers::<i64>().min_value(1).max_value(90 * 86_400)));
    let reset = tc.draw(gs::sampled_from(vec![ResetDisplay::Countdown, ResetDisplay::ExactTime]));
    let amount = tc.draw(gs::sampled_from(vec![AmountDisplay::Used, AmountDisplay::Left]));
    let tz = FixedOffset::east_opt(0).expect("utc");
    let w = window(used, left.map(|l| now + l));
    let t = row_text(&w, UnixTime(now), reset, amount, &tz, true);
    let pct = |s: &str| s.split('%').next().expect("pct").parse::<i64>().expect("number");
    let main = pct(&t.amount);
    let tip = t.amount_tooltip.expect("a tooltip");
    assert_eq!(main + pct(&tip), 100, "{} / {tip}", t.amount);
    let want_used = used.round() as i64;
    match amount {
        AmountDisplay::Used => {
            assert_eq!(main, want_used);
            assert!(tip.ends_with(" left"), "{tip}");
        }
        AmountDisplay::Left => {
            assert_eq!(main, 100 - want_used);
            assert!(tip.ends_with(" used"), "{tip}");
        }
    }
    match left {
        None => assert_eq!((t.reset, t.reset_tooltip), (None, None)),
        Some(l) => {
            let at = UnixTime(now + l);
            let countdown = duration(UnixTime(now), at, &tz);
            let clock = compact_clock(at, UnixTime(now), &tz, true);
            let (want, want_tip) = match reset {
                ResetDisplay::Countdown => (countdown, clock),
                ResetDisplay::ExactTime => (clock, countdown),
            };
            assert_eq!(t.reset, want);
            assert_eq!(t.reset_tooltip, want_tip);
        }
    }
    let past = window(used, Some(now));
    assert_eq!(row_text(&past, UnixTime(now), reset, amount, &tz, true).amount, NO_DATA);
}

// Requirement (docs/dashboard.md, Limits): a countdown under 28 days reads back to the minutes
// left rounded up, as its largest unit and the next one down, zero units left out.
#[hegel::test(test_cases = 1000)]
fn countdown_under_a_month_reads_back(tc: TestCase) {
    let now = tc.draw(gs::integers::<i64>().min_value(0).max_value(4_000_000_000));
    let secs = tc.draw(gs::integers::<i64>().min_value(1).max_value(28 * 86_400 - 60));
    let tz = FixedOffset::east_opt(0).expect("utc");
    let s = duration(UnixTime(now), UnixTime(now + secs), &tz).expect("positive");
    let total = (secs + 59) / 60;
    let units = [("d", 1440), ("h", 60), ("m", 1)];
    let first = units
        .iter()
        .position(|(_, size)| total >= *size)
        .expect("at least a minute");
    let mut rest = total;
    let mut want = Vec::new();
    for (i, (u, size)) in units.iter().enumerate() {
        let n = rest / size;
        rest %= size;
        if i >= first && i < first + 2 && n > 0 {
            want.push(((*u).to_owned(), n));
        }
    }
    assert_eq!(parts(&s), want, "{s} for {secs}s");
}

// Requirement (OpenUsage Formatters.duration, calendar months): exactly n calendar months ahead
// reads as years and months, with no day part.
#[hegel::test(test_cases = 300)]
fn whole_calendar_months_read_as_months(tc: TestCase) {
    let y = tc.draw(gs::integers::<i32>().min_value(2000).max_value(2090));
    let m = tc.draw(gs::integers::<u32>().min_value(1).max_value(12));
    let d = tc.draw(gs::integers::<u32>().min_value(1).max_value(28));
    let n = tc.draw(gs::integers::<u32>().min_value(1).max_value(40));
    let start = chrono::NaiveDate::from_ymd_opt(y, m, d)
        .expect("valid")
        .and_hms_opt(12, 0, 0)
        .expect("valid");
    let end = start.checked_add_months(Months::new(n)).expect("in range");
    let tz = FixedOffset::east_opt(0).expect("utc");
    let s = duration(
        UnixTime(start.and_utc().timestamp()),
        UnixTime(end.and_utc().timestamp()),
        &tz,
    )
    .expect("ahead");
    let mut want = Vec::new();
    if n / 12 > 0 {
        want.push(("y".to_owned(), i64::from(n / 12)));
    }
    if !n.is_multiple_of(12) {
        want.push(("mo".to_owned(), i64::from(n % 12)));
    }
    assert_eq!(parts(&s), want, "{s}");
}

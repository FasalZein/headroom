//! Pure rules behind the Dashboard's history charts (#25, docs/design.md): the "Last 7 days"
//! daily peaks, the refill lanes' events and the burn chart's runs-out projection.

use crate::calendar::Mark;
use crate::limits::Level;

/// The highest percent used per day; `day_starts` holds the 8 local midnights that bound the 7
/// days (oldest first). Samples outside them are left out; a day with none is None.
pub fn daily_peaks(samples: impl IntoIterator<Item = (i64, f64)>, day_starts: &[i64; 8]) -> [Option<f64>; 7] {
    let mut out = [None; 7];
    for (at, pct) in samples {
        for d in 0..7 {
            if day_starts[d] <= at && at < day_starts[d + 1] {
                let peak: &mut Option<f64> = &mut out[d];
                *peak = Some(peak.map_or(pct, |p: f64| p.max(pct)));
            }
        }
    }
    out
}

/// The Dashboard's history range (docs/design.md: 24 hours / 7 days / 30 days; none beyond 90).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Range {
    Day,
    #[default]
    Week,
    Month,
}

impl Range {
    pub const ALL: [Range; 3] = [Range::Day, Range::Week, Range::Month];

    pub fn secs(self) -> i64 {
        match self {
            Range::Day => 86_400,
            Range::Week => 7 * 86_400,
            Range::Month => 30 * 86_400,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Range::Day => "24 hours",
            Range::Week => "7 days",
            Range::Month => "30 days",
        }
    }
}

/// One history sample: time, percent used, the Window Reset it was read with.
pub type Sample = (i64, f64, Option<i64>);

/// History samples by (Account id, Usage Window id), each series in time order. Built once per
/// published read, so a Dashboard redraw looks a series up instead of scanning all history.
pub type Index = std::collections::BTreeMap<(String, String), Vec<Sample>>;

pub fn index<'a>(samples: impl IntoIterator<Item = &'a headroom_core::store::HistorySample>) -> Index {
    let mut out = Index::new();
    for s in samples {
        out.entry((s.account_id.as_str().to_owned(), s.window_id.clone()))
            .or_default()
            .push((s.at.0, s.percent_used.value(), s.resets_at.map(|t| t.0)));
    }
    for series in out.values_mut() {
        series.sort_by_key(|s| s.0);
    }
    out
}

/// `buckets` equal spans from `from` to `to`: each one's peak (None when it has no sample).
/// A Window Reset inside a bucket (a sample whose reset differs from the one before it) does not
/// hide the peak before it: `resets` lists the bucket index of every such sample.
pub fn downsample(samples: &[Sample], from: i64, to: i64, buckets: usize) -> (Vec<Option<f64>>, Vec<usize>) {
    if buckets == 0 || to <= from {
        return (vec![None; buckets], Vec::new());
    }
    let span = (to - from) as i128;
    // The first instant of bucket b is the smallest t with (t - from) * buckets / span >= b.
    let starts: Vec<i64> = (0..=buckets)
        .map(|b| from + ((b as i128 * span + buckets as i128 - 1) / buckets as i128) as i64)
        .collect();
    downsample_at(samples, &starts)
}

/// Whether a sample read with reset `next` after one read with `prev` is a Window Reset: the
/// reset time moved by more than [`MERGE_SECS`] (Providers that send "now + seconds left" jitter
/// by seconds), or it appeared or went away.
pub fn is_reset(prev: Option<i64>, next: Option<i64>) -> bool {
    match (prev, next) {
        (Some(a), Some(b)) => (a - b).abs() > MERGE_SECS,
        (a, b) => a != b,
    }
}

/// Like [`downsample`] over the buckets `starts[i]..starts[i + 1]` (ascending): the "Last 7
/// days" bars and their reset hairlines use the same local days.
pub fn downsample_at(samples: &[Sample], starts: &[i64]) -> (Vec<Option<f64>>, Vec<usize>) {
    let n = starts.len().saturating_sub(1);
    let mut peaks = vec![None; n];
    let mut resets = Vec::new();
    let mut sorted: Vec<&Sample> = samples.iter().collect();
    sorted.sort_by_key(|s| s.0);
    let mut prev: Option<Option<i64>> = None;
    for (at, pct, reset) in sorted {
        // The bucket holding `at`: the last start at or before it, if `at` is before the end.
        let b = starts.partition_point(|s| s <= at);
        if b >= 1 && b <= n {
            let b = b - 1;
            let peak: &mut Option<f64> = &mut peaks[b];
            *peak = Some(peak.map_or(*pct, |p: f64| p.max(*pct)));
            if prev.is_some_and(|p| is_reset(p, *reset)) && !resets.contains(&b) {
                resets.push(b);
            }
        }
        prev = Some(*reset);
    }
    (peaks, resets)
}

/// One marker on an Account's refill lane.
#[derive(Clone, Debug, PartialEq)]
pub struct LaneEvent {
    pub at: i64,
    /// Usage Window names of the refills merged here ("Weekly · Fable weekly"), or "Renews".
    pub labels: Vec<String>,
    pub mark: Mark,
}

/// Refills this close together share one marker (Providers that send "now + seconds left"
/// jitter by seconds; docs/design.md: labels merge when events coincide).
pub const MERGE_SECS: i64 = 600;

fn rank(l: Level) -> u8 {
    match l {
        Level::Normal => 0,
        Level::Warn => 1,
        Level::Critical => 2,
    }
}

/// An Account's lane between `from` and `to`: its refills (name, time, state) merged when they
/// fall within `MERGE_SECS` of a group's first refill, in the tightest merged state, plus its
/// Renewal Date (`renewal`, the day's start) as a diamond. Sorted by time.
pub fn lane(refills: &[(String, i64, Level)], renewal: Option<i64>, from: i64, to: i64) -> Vec<LaneEvent> {
    let mut rs: Vec<&(String, i64, Level)> = refills.iter().filter(|(_, at, _)| from <= *at && *at < to).collect();
    rs.sort_by_key(|(_, at, _)| *at);
    let mut out: Vec<LaneEvent> = Vec::new();
    let mut level = Level::Normal;
    for (name, at, l) in rs {
        match out.last_mut() {
            Some(e) if matches!(e.mark, Mark::Refill(_)) && *at - e.at <= MERGE_SECS => {
                e.labels.push(name.clone());
                if rank(*l) > rank(level) {
                    level = *l;
                }
                e.mark = Mark::Refill(level);
            }
            _ => {
                level = *l;
                out.push(LaneEvent {
                    at: *at,
                    labels: vec![name.clone()],
                    mark: Mark::Refill(level),
                });
            }
        }
    }
    if let Some(at) = renewal.filter(|at| from <= *at && *at < to) {
        out.push(LaneEvent {
            at,
            labels: vec!["Renews".into()],
            mark: Mark::Renewal,
        });
        out.sort_by_key(|e| e.at);
    }
    out
}

/// Where the current rate of use takes a Usage Window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    /// 100% is reached at this time, before the refill.
    RunsOut { at: i64 },
    /// The window refills before 100%.
    Lasts,
}

/// The runs-out projection at the window's average rate so far (% used ÷ time elapsed since the
/// window started at `resets_at - duration`). None when the window has refilled or has no length.
pub fn project(percent: f64, now: i64, resets_at: i64, duration: u64) -> Option<Projection> {
    let duration = i64::try_from(duration).ok().filter(|d| *d > 0)?;
    if now >= resets_at {
        return None;
    }
    if percent >= 100.0 {
        return Some(Projection::RunsOut { at: now });
    }
    let elapsed = now - (resets_at - duration);
    if elapsed <= 0 || percent <= 0.0 {
        return Some(Projection::Lasts);
    }
    let secs = (100.0 - percent) * elapsed as f64 / percent;
    if secs < (resets_at - now) as f64 {
        Some(Projection::RunsOut {
            at: now + secs.ceil() as i64,
        })
    } else {
        Some(Projection::Lasts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::TestCase;
    use hegel::generators as gs;

    // Requirement (#25, Sparkline): each day's bar is the highest sample of that day; a day with no
    // sample has no bar; samples outside the 7 days are ignored.
    #[hegel::test(test_cases = 400)]
    fn daily_peak_is_the_max_of_that_days_samples(tc: TestCase) {
        let start = 1_800_000_000i64;
        // Days of 23, 24 or 25 hours (DST changes).
        let mut starts = [start; 8];
        for i in 1..8 {
            starts[i] = starts[i - 1] + tc.draw(gs::sampled_from(vec![82_800i64, 86_400, 90_000]));
        }
        let samples: Vec<(i64, f64)> = tc.draw(gs::vecs(gs::tuples2(
            gs::integers::<i64>()
                .min_value(start - 100_000)
                .max_value(starts[7] + 100_000),
            gs::floats::<f64>().min_value(0.0).max_value(100.0),
        )));
        let peaks = daily_peaks(samples.iter().copied(), &starts);
        for d in 0..7 {
            let day: Vec<f64> = samples
                .iter()
                .filter(|(t, _)| starts[d] <= *t && *t < starts[d + 1])
                .map(|(_, p)| *p)
                .collect();
            let want = day.iter().copied().reduce(f64::max);
            assert_eq!(peaks[d], want, "day {d}");
        }
    }

    // Requirement (#25, Refill lanes): every refill inside the range shows in exactly one marker;
    // merged refills lie within MERGE_SECS of the marker; markers are sorted; a marker carries the
    // tightest state of its refills; the renewal is one diamond.
    #[hegel::test(test_cases = 400)]
    fn lane_shows_each_refill_once_merging_only_close_ones(tc: TestCase) {
        let (from, to) = (1_000_000i64, 1_000_000 + 7 * 86_400);
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(8));
        let refills: Vec<(String, i64, Level)> = (0..n)
            .map(|i| {
                let at = if tc.draw(gs::booleans()) {
                    tc.draw(gs::sampled_from(vec![
                        from - 1,
                        from,
                        from + 300,
                        from + 600,
                        from + 601,
                        to - 1,
                        to,
                    ]))
                } else {
                    tc.draw(gs::integers::<i64>().min_value(from - 1000).max_value(to + 1000))
                };
                let l = tc.draw(gs::sampled_from(vec![Level::Normal, Level::Warn, Level::Critical]));
                (format!("w{i}"), at, l)
            })
            .collect();
        let renewal = tc.draw(gs::optional(
            gs::integers::<i64>().min_value(from - 1000).max_value(to + 1000),
        ));
        let ev = lane(&refills, renewal, from, to);
        for pair in ev.windows(2) {
            assert!(pair[0].at <= pair[1].at);
        }
        for (name, at, l) in &refills {
            let holders: Vec<&LaneEvent> = ev
                .iter()
                .filter(|e| e.labels.contains(name) && matches!(e.mark, Mark::Refill(_)))
                .collect();
            if from <= *at && *at < to {
                assert_eq!(holders.len(), 1, "{name} at {at}: {ev:?}");
                let e = holders[0];
                assert!(
                    e.at <= *at && *at - e.at <= MERGE_SECS,
                    "{name} at {at} merged into {}",
                    e.at
                );
                // The tightest state of the refills merged into the marker (design.md: in the
                // window's state colour), not merely one at least as tight.
                let Mark::Refill(shown) = e.mark else { unreachable!() };
                let tightest = refills
                    .iter()
                    .filter(|(n, _, _)| e.labels.contains(n))
                    .map(|(_, _, l)| *l)
                    .max_by_key(|l| rank(*l))
                    .expect("a marker holds its refills");
                assert_eq!(shown, tightest, "{name} at {at}: {ev:?}");
                assert!(rank(shown) >= rank(*l));
            } else {
                assert!(holders.is_empty());
            }
        }
        let refill_markers: Vec<&LaneEvent> = ev.iter().filter(|e| matches!(e.mark, Mark::Refill(_))).collect();
        for pair in refill_markers.windows(2) {
            assert!(
                pair[1].at - pair[0].at > MERGE_SECS,
                "separate markers too close: {ev:?}"
            );
        }
        let diamonds: Vec<i64> = ev.iter().filter(|e| e.mark == Mark::Renewal).map(|e| e.at).collect();
        let want: Vec<i64> = renewal.filter(|r| from <= *r && *r < to).into_iter().collect();
        assert_eq!(diamonds, want, "the diamond sits at the Renewal Date");
    }

    // Requirement (#25, ranges): downsampling a series keeps each bucket's maximum and marks the
    // bucket of every Window Reset point, for arbitrary series.
    #[hegel::test(test_cases = 500)]
    fn downsample_keeps_bucket_maxima_and_reset_points(tc: TestCase) {
        let range = tc.draw(gs::sampled_from(Range::ALL.to_vec()));
        let to = 2_000_000_000i64;
        let from = to - range.secs();
        let buckets = tc.draw(gs::integers::<usize>().min_value(1).max_value(48));
        let samples: Vec<Sample> = tc.draw(gs::vecs(gs::tuples3(
            gs::integers::<i64>().min_value(from - 3600).max_value(to + 3600),
            gs::floats::<f64>().min_value(0.0).max_value(100.0),
            gs::optional(gs::sampled_from(vec![to - 5, to + 10, to + 99])),
        )));
        let (peaks, resets) = downsample(&samples, from, to, buckets);
        assert_eq!(peaks.len(), buckets);
        let bucket = |at: i64| (((at - from) as i128 * buckets as i128) / (to - from) as i128) as usize;
        for (b, peak) in peaks.iter().enumerate() {
            let want = samples
                .iter()
                .filter(|s| s.0 >= from && s.0 < to && bucket(s.0) == b)
                .map(|s| s.1)
                .reduce(f64::max);
            assert_eq!(*peak, want, "bucket {b}");
        }
        let mut sorted = samples.clone();
        sorted.sort_by_key(|s| s.0);
        for w in sorted.windows(2) {
            if w[1].0 >= from && w[1].0 < to && is_reset(w[0].2, w[1].2) {
                assert!(resets.contains(&bucket(w[1].0)), "reset at {} not marked", w[1].0);
            }
        }
        assert!(resets.iter().all(|b| *b < buckets));
    }

    // Requirement (#25, Burn chart): at the current rate the window runs out at the projected
    // time (the rate line reaches 100% there, before the refill), or it lasts when the line stays
    // at or under 100% until the refill.
    #[hegel::test(test_cases = 1000)]
    fn projection_follows_the_average_rate(tc: TestCase) {
        let duration = tc.draw(gs::sampled_from(vec![18_000u64, 604_800, 2_592_000]));
        let resets_at = 2_000_000_000i64;
        let start = resets_at - duration as i64;
        // Often right at the window's start (elapsed 0: not started, no rate yet).
        let now = if tc.draw(gs::booleans()) {
            tc.draw(gs::sampled_from(vec![start - 1, start, start + 1]))
        } else {
            tc.draw(gs::integers::<i64>().min_value(start - 10).max_value(resets_at + 10))
        };
        let percent = tc.draw(gs::floats::<f64>().min_value(0.0).max_value(100.0));
        let p = project(percent, now, resets_at, duration);
        if now >= resets_at {
            assert_eq!(p, None);
            return;
        }
        // A full window runs out now; a window that has not started yet, or is unused, has no
        // rate and lasts (history.rs project docs).
        if percent >= 100.0 {
            assert_eq!(p, Some(Projection::RunsOut { at: now }));
            return;
        }
        if now <= start || percent <= 0.0 {
            assert_eq!(p, Some(Projection::Lasts), "{percent}% at {now}, start {start}");
            return;
        }
        let elapsed = (now - start) as f64;
        let at_refill = if elapsed > 0.0 {
            percent * duration as f64 / elapsed
        } else {
            f64::INFINITY
        };
        match p {
            Some(Projection::RunsOut { at }) => {
                assert!(
                    now <= at && at <= resets_at,
                    "runs out at {at} outside [{now}, {resets_at}]"
                );
                if percent < 100.0 {
                    let reached = percent + percent / elapsed * (at - now) as f64;
                    assert!(
                        reached >= 100.0 - 1e-6 && reached <= 100.0 + percent / elapsed + 1e-6,
                        "{reached}"
                    );
                    assert!(at_refill > 100.0 - 1e-6);
                }
            }
            Some(Projection::Lasts) => assert!(
                percent <= 0.0 || elapsed <= 0.0 || at_refill <= 100.0 + 1e-6,
                "lasts but reaches {at_refill}% at refill"
            ),
            None => panic!("no projection before the refill"),
        }
    }

    // Requirement (review-ui P2; design "Last 7 days" sparkline): over any bucket boundaries (the
    // 7 local days, or equal spans) a reset hairline marks exactly the buckets that hold a Window
    // Reset: a sample whose reset time moved by more than MERGE_SECS from the sample before it
    // (Providers that send "now + seconds left" jitter by seconds), or appeared or went away. No
    // bucket without one is marked.
    #[hegel::test(test_cases = 500)]
    fn reset_marks_are_exactly_the_buckets_with_a_reset(tc: TestCase) {
        // The oracle, written from the requirement: moved by over 600 s, or appeared or went away.
        let oracle_reset = |a: Option<i64>, b: Option<i64>| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() > 600,
            (a, b) => a != b,
        };
        let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
        let mut starts = vec![1_000_000i64];
        for _ in 0..n {
            let len = tc.draw(gs::integers::<i64>().min_value(1).max_value(100_000));
            starts.push(starts[starts.len() - 1] + len);
        }
        let (from, to) = (starts[0], starts[n]);
        let base = to + 50_000;
        let samples: Vec<Sample> = tc.draw(gs::vecs(gs::tuples3(
            gs::integers::<i64>().min_value(from - 3600).max_value(to + 3600),
            gs::floats::<f64>().min_value(0.0).max_value(100.0),
            gs::optional(gs::sampled_from(vec![
                base - 5,
                base,
                base + 10,
                base + 599,
                base + 600,
                base + 601,
                base + 5_000,
            ])),
        )));
        let (peaks, resets) = downsample_at(&samples, &starts);
        assert_eq!(peaks.len(), n);
        let bucket = |at: i64| (0..n).find(|&b| starts[b] <= at && at < starts[b + 1]);
        let mut sorted = samples.clone();
        sorted.sort_by_key(|s| s.0);
        let mut want: Vec<usize> = sorted
            .windows(2)
            .filter(|w| oracle_reset(w[0].2, w[1].2))
            .filter_map(|w| bucket(w[1].0))
            .collect();
        want.sort_unstable();
        want.dedup();
        let mut got = resets.clone();
        got.sort_unstable();
        assert_eq!(got, want, "starts {starts:?}");
        for (b, peak) in peaks.iter().enumerate() {
            let want = samples
                .iter()
                .filter(|s| bucket(s.0) == Some(b))
                .map(|s| s.1)
                .reduce(f64::max);
            assert_eq!(*peak, want, "bucket {b}");
        }
    }
}

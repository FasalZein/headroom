//! The walking skeleton's popup: an unstyled plain list (replaced by the designed popup).

use chrono::{DateTime, Local};
use headroom_core::{AccountId, AccountStatus, Balance, ProviderError, Snapshot, UnixTime, UsageWindow};

/// When the shown Snapshot was read, and whether a newer read is running. None before any read.
pub fn last_read_line(snapshot: Option<&Snapshot>, reading: bool) -> Option<String> {
    let snapshot = snapshot?;
    let at = match DateTime::from_timestamp(snapshot.taken_at.0, 0) {
        Some(t) => t.with_timezone(&Local).format("%a %d %b %H:%M:%S").to_string(),
        None => snapshot.taken_at.0.to_string(),
    };
    Some(if reading {
        format!("Last read {at} · reading…")
    } else {
        format!("Last read {at}")
    })
}

/// The Snapshot without the Accounts the user hid.
pub fn without_hidden(snapshot: &Snapshot, hidden: &[AccountId]) -> Snapshot {
    Snapshot {
        taken_at: snapshot.taken_at,
        accounts: snapshot
            .accounts
            .iter()
            .filter(|a| !hidden.iter().any(|h| h.as_str() == a.id))
            .cloned()
            .collect(),
    }
}

/// The popup's lines, top to bottom, for a Snapshot read at `now`. `retry_at` gives a backing-off
/// Account's next read time.
pub fn lines(snapshot: Option<&Snapshot>, now: UnixTime, retry_at: &dyn Fn(&str) -> Option<UnixTime>) -> Vec<String> {
    let Some(snapshot) = snapshot else {
        return vec!["Reading usage…".into()];
    };
    if snapshot.is_empty() {
        return vec![
            "No Accounts found.".into(),
            "Sign in to Codex with the Codex CLI to see it here.".into(),
        ];
    }
    let mut out = Vec::new();
    for account in &snapshot.accounts {
        out.push(format!("{} — {}", account.provider.name(), account.label));
        match &account.status {
            AccountStatus::Ok(report) => {
                if let Some(plan) = &report.subscription {
                    out.push(format!("  Subscription: {plan}"));
                }
                if let Some(n) = report.reset_credits.filter(|n| *n > 0) {
                    out.push(format!("  Reset Credits: {n} available"));
                }
                if report.windows.is_empty() && report.balances.is_empty() {
                    out.push("  No Usage Windows reported".into());
                }
                for w in &report.windows {
                    out.push(window_line(w, now));
                }
                for b in &report.balances {
                    out.push(balance_line(b));
                }
            }
            AccountStatus::Failed(ProviderError::LoginBroken { provider, .. }) => {
                out.push(format!("  Login broken: sign in again in {}", provider.local_tool()));
            }
            AccountStatus::Failed(ProviderError::BackingOff { .. }) => out.push(match retry_at(&account.id) {
                Some(t) => format!("  Rate limited: trying again {}", reset_time(t, now)),
                None => "  Rate limited: backing off".into(),
            }),
            AccountStatus::Failed(e) => out.push(format!("  {e}")),
            AccountStatus::Unreadable(e) => out.push(format!("  {e}")),
        }
    }
    out
}

/// A balance with no span of time: an Account detail, such as `Credits: $12.50 left`.
fn balance_line(b: &Balance) -> String {
    match b.limit_usd {
        Some(limit) => format!("  {}: ${:.2} left of ${limit:.2}", b.label, b.remaining_usd),
        None => format!("  {}: ${:.2} left", b.label, b.remaining_usd),
    }
}

fn window_line(w: &UsageWindow, now: UnixTime) -> String {
    if !w.is_current(now) {
        return format!("  {}: Window Reset passed, waiting for the next reading", w.label);
    }
    let pct = w.percent_used.value().round();
    match w.resets_at {
        Some(reset) => format!("  {}: {pct}% used, resets {}", w.label, reset_time(reset, now)),
        None => format!("  {}: {pct}% used", w.label),
    }
}

/// Window Reset time as local wall time plus the time left, such as `Sun 14:05 (in 3h 12m)`.
pub fn reset_time(reset: UnixTime, now: UnixTime) -> String {
    let left = (reset.0 - now.0).max(0);
    let (d, h, m) = (left / 86_400, left % 86_400 / 3600, left % 3600 / 60);
    let rel = if d > 0 {
        format!("{d}d {h}h")
    } else {
        format!("{h}h {m:02}m")
    };
    match DateTime::from_timestamp(reset.0, 0) {
        Some(t) => format!("{} (in {rel})", t.with_timezone(&Local).format("%a %d %b %H:%M")),
        None => format!("at {} (in {rel})", reset.0),
    }
}

#[cfg(test)]
mod tests {
    use super::lines;
    use headroom_core::{
        AccountSnapshot, AccountSource, AccountStatus, Percent, ProviderId, Snapshot, UnixTime, UsageReport,
        UsageWindow,
    };
    use hegel::TestCase;
    use hegel::generators as gs;

    // Requirement (#2, story 11): the popup shows no percent for a window whose Window Reset time
    // has passed (reset <= now); a window whose reset is ahead, or that reports none, shows its
    // rounded percent used.
    #[hegel::test(test_cases = 1000)]
    fn popup_shows_percent_only_for_windows_whose_reset_is_ahead(tc: TestCase) {
        let now = tc.draw(gs::integers::<i64>().min_value(-(1 << 40)).max_value(1 << 40));
        let windows: Vec<(f64, Option<i64>)> = tc.draw(
            gs::vecs(gs::tuples2(
                gs::floats::<f64>().min_value(0.0).max_value(100.0),
                gs::optional(
                    gs::integers::<i64>()
                        .min_value(now - 1_000_000)
                        .max_value(now + 1_000_000),
                ),
            ))
            .min_size(1),
        );
        let report = UsageReport {
            reset_credits: None,
            subscription: None,
            balances: Vec::new(),
            windows: windows
                .iter()
                .enumerate()
                .map(|(i, (pct, reset))| UsageWindow {
                    id: format!("w{i}"),
                    label: format!("w{i}"),
                    percent_used: Percent::clamped(*pct).expect("finite"),
                    resets_at: reset.map(UnixTime),
                    duration_secs: None,
                })
                .collect(),
        };
        let snapshot = Snapshot {
            taken_at: UnixTime(now),
            accounts: vec![AccountSnapshot {
                id: "codex:a".into(),
                provider: ProviderId::Codex,
                source: AccountSource::Detected,
                label: "a@example.com".into(),
                status: AccountStatus::Ok(report),
            }],
        };
        let out = lines(Some(&snapshot), UnixTime(now), &|_| None);
        assert_eq!(out.len(), 1 + windows.len(), "{out:?}");
        for ((pct, reset), line) in windows.iter().zip(&out[1..]) {
            let passed = reset.is_some_and(|r| r <= now);
            if passed {
                assert!(
                    !line.contains('%'),
                    "passed reset {reset:?} <= {now} shown as current: {line}"
                );
            } else {
                let want = format!("{}% used", pct.round());
                assert!(line.contains(&want), "reset {reset:?} > {now}: {line} lacks {want}");
            }
        }
    }
}

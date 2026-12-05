//! The walking skeleton's popup: an unstyled plain list (replaced by the designed popup).

use chrono::{DateTime, Local};
use headroom_core::{AccountStatus, ProviderError, Snapshot, UnixTime, UsageWindow};

/// The popup's lines, top to bottom, for a Snapshot read at `now`.
pub fn lines(snapshot: Option<&Snapshot>, now: UnixTime) -> Vec<String> {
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
                if report.windows.is_empty() {
                    out.push("  No Usage Windows reported".into());
                }
                for w in &report.windows {
                    out.push(window_line(w, now));
                }
            }
            AccountStatus::Failed(ProviderError::LoginBroken { provider, .. }) => {
                out.push(format!("  Login broken: sign in again in {}", provider.local_tool()));
            }
            AccountStatus::Failed(ProviderError::BackingOff { retry_after_secs, .. }) => {
                out.push(match retry_after_secs {
                    Some(s) => format!("  Rate limited: backing off for {s}s"),
                    None => "  Rate limited: backing off".into(),
                })
            }
            AccountStatus::Failed(e) => out.push(format!("  {e}")),
            AccountStatus::Unreadable(e) => out.push(format!("  {e}")),
        }
    }
    out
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

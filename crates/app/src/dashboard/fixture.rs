//! Test builds: the mockup's accounts (docs/design/dashboard-*.png, key 2) as a Snapshot plus a
//! week of history, for the offscreen Dashboard render (`HEADROOM_SNAP_DASHBOARD`,
//! scripts/snap-dashboard.sh). Names and figures follow the mockup; times are relative to `now`.

use headroom::history;
use headroom_core::{
    AccountSnapshot, AccountSource, AccountStatus, Percent, ProviderError, ProviderId, Snapshot, UnixTime, UsageReport,
    UsageWindow,
};

const H: i64 = 3_600;
const D: i64 = 86_400;

fn w(id: &str, label: &str, used: f64, resets_in: i64, span: i64) -> UsageWindow {
    UsageWindow {
        id: id.to_owned(),
        label: label.to_owned(),
        percent_used: Percent::clamped(used).unwrap_or_else(|e| panic!("fixture percent {used}: {e}")),
        resets_at: Some(UnixTime(resets_in)),
        duration_secs: Some(span as u64),
    }
}

fn ok(
    id: &str,
    provider: ProviderId,
    label: &str,
    plan: &str,
    credits: Option<u32>,
    windows: Vec<UsageWindow>,
) -> AccountSnapshot {
    AccountSnapshot {
        id: id.to_owned(),
        provider,
        source: AccountSource::SignedIn,
        label: label.to_owned(),
        status: AccountStatus::Ok(UsageReport {
            subscription: Some(plan.to_owned()),
            windows,
            balances: Vec::new(),
            reset_credits: credits,
        }),
    }
}

/// The mockup's seven Accounts at `now`, and their history (rising samples over the window so far).
pub fn mockup(now: UnixTime) -> (Snapshot, history::Index) {
    let t = now.0;
    let s5 = 5 * H;
    let wk = 7 * D;
    let accounts = vec![
        ok(
            "claude:personal",
            ProviderId::Claude,
            "Personal",
            "Max 20x",
            None,
            vec![
                w("claude:five_hour", "Session", 62.0, t + 108 * 60, s5),
                w("claude:seven_day", "Weekly", 41.0, t + 4 * D + 9 * H, wk),
                w("claude:seven_day_opus", "Fable weekly", 73.0, t + 4 * D + 9 * H, wk),
            ],
        ),
        ok(
            "claude:work",
            ProviderId::Claude,
            "Work",
            "Max 5x",
            Some(1),
            vec![
                w("claude:five_hour", "Session", 91.0, t + 22 * 60, s5),
                w("claude:seven_day", "Weekly", 58.0, t + 2 * D + 14 * H, wk),
            ],
        ),
        ok(
            "codex:personal",
            ProviderId::Codex,
            "Personal",
            "Plus",
            Some(2),
            vec![
                w("codex:primary", "5-hour", 34.0, t + 3 * H + 5 * 60, s5),
                w("codex:secondary", "Weekly", 88.0, t + 3 * D + 8 * H, wk),
            ],
        ),
        ok(
            "cursor:team",
            ProviderId::Cursor,
            "Team",
            "Pro+",
            None,
            vec![
                w("cursor:included", "Included", 47.0, t + 5 * D + 6 * H, 30 * D),
                w(
                    "cursor:on_demand",
                    "On-demand · $18 of $50",
                    37.0,
                    t + 5 * D + 6 * H,
                    30 * D,
                ),
            ],
        ),
        ok(
            "copilot:personal",
            ProviderId::Copilot,
            "Personal",
            "Pro",
            None,
            vec![w(
                "copilot:premium",
                "AI credits · 1,128 of 1,500",
                75.0,
                t + 26 * D,
                30 * D,
            )],
        ),
        AccountSnapshot {
            id: "zai:work".to_owned(),
            provider: ProviderId::Zai,
            source: AccountSource::SignedIn,
            label: "Work".to_owned(),
            status: AccountStatus::Failed(ProviderError::LoginBroken {
                provider: ProviderId::Zai,
                reason: "401".to_owned(),
            }),
        },
        ok(
            "grok:personal",
            ProviderId::Grok,
            "Personal",
            "SuperGrok",
            None,
            vec![w("grok:credits", "Weekly pool", 96.0, t + 21 * H + 45 * 60, wk)],
        ),
    ];
    let mut index = history::Index::new();
    for a in &accounts {
        let AccountStatus::Ok(r) = &a.status else { continue };
        for win in &r.windows {
            let (Some(reset), Some(span)) = (win.resets_at, win.duration_secs) else {
                continue;
            };
            let start = (reset.0 - span as i64).max(t - 8 * D);
            let used = win.percent_used.value();
            let n = 48;
            let series = (0..n)
                .map(|k| {
                    let f = k as f64 / n as f64;
                    let at = start + ((t - start) as f64 * f) as i64;
                    // An S-curve up to the current reading, like the mockup's burn line.
                    let p = used * (f * f * (3.0 - 2.0 * f));
                    (at, p, Some(reset.0))
                })
                .collect();
            index.insert((a.id.clone(), win.id.clone()), series);
        }
    }
    (
        Snapshot {
            taken_at: now,
            accounts,
        },
        index,
    )
}

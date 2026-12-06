//! The Priority tab's model (OpenUsage `PriorityBoard`, docs/dashboard.md "Priority"): Pinned,
//! Running Out, Use It or Lose It, All Clear, Needs Attention, Used Up, with Headroom's warn and
//! critical thresholds. Pins are Headroom's Pinned Accounts: every limit of a pinned Account is a
//! pinned limit. Not drawn here.

use crate::limits::{self, Level};
use headroom_core::{AlertThresholds, UnixTime, UsageWindow};

/// Whether an Account has reported (OpenUsage `PriorityBoard.ReadStatus`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadStatus {
    /// No first reading yet.
    Waiting,
    Current,
    /// The read failed or the Provider sent a notice; the text says why (redact it first under
    /// Privacy Mode).
    Unavailable(String),
}

/// An Account (or a unified card) as Priority reads it, in the user's order.
#[derive(Clone, Debug, PartialEq)]
pub struct BoardAccount {
    pub id: String,
    pub limits: Vec<UsageWindow>,
    /// A Pinned Account, or for a unified card any of its Accounts.
    pub pinned: bool,
    /// A unified card: its limits get no runway and no Use It or Lose It.
    pub unified: bool,
    /// Each Account behind a unified card with its own status; empty for a plain Account.
    pub members: Vec<(String, ReadStatus)>,
    pub status: ReadStatus,
}

/// Why a limit is on the board.
#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    /// At or past the warn threshold. `left`: percent left; `runway`: seconds until it runs
    /// out at the current pace, when there is a pace.
    Low {
        level: Level,
        left: f64,
        runway: Option<i64>,
    },
    UsedUp {
        resets_at: Option<UnixTime>,
    },
    /// Over 50% left of a window longer than a day that resets within 24 hours.
    UseItOrLoseIt {
        resets_at: UnixTime,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    RunningOut,
    UsedUp,
    UseItOrLoseIt,
}

impl Reason {
    pub fn section(&self) -> Section {
        match self {
            Reason::Low { .. } => Section::RunningOut,
            Reason::UsedUp { .. } => Section::UsedUp,
            Reason::UseItOrLoseIt { .. } => Section::UseItOrLoseIt,
        }
    }

    /// Ascending: what runs out soonest, then what has no pace by what's left, then used up by
    /// soonest reset, then Use It or Lose It by soonest reset.
    fn rank(&self) -> (u8, f64) {
        match self {
            Reason::Low { runway: Some(r), .. } => (0, *r as f64),
            Reason::Low { left, runway: None, .. } => (1, *left),
            Reason::UsedUp { resets_at } => (2, resets_at.map_or(f64::INFINITY, |t| t.0 as f64)),
            Reason::UseItOrLoseIt { resets_at } => (3, resets_at.0 as f64),
        }
    }
}

/// A limit on the board.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub account: String,
    pub window: UsageWindow,
    pub reason: Reason,
    pub pinned: bool,
}

/// A pinned limit with data; `reason` is why another section would list it (its row shows the
/// same state).
#[derive(Clone, Debug, PartialEq)]
pub struct Pinned {
    pub account: String,
    pub window: UsageWindow,
    pub reason: Option<Reason>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Summary {
    WaitingForUsage,
    NoReportedLimits,
    Unavailable,
    /// Some Accounts were read, others could not be (their notices show; no global placeholder).
    SomeUnread,
    AllClear,
    Listed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Board {
    /// In the user's order; a used-up pinned limit is only under Used Up.
    pub pinned: Vec<Pinned>,
    /// Every limit running out, pinned or not, most urgent first.
    pub running_out: Vec<Item>,
    /// The Running Out section: running out and not pinned.
    pub attention: Vec<Item>,
    pub use_it_or_lose_it: Vec<Item>,
    /// Needs Attention: (Account id, why), each Account of a unified card on its own.
    pub notices: Vec<(String, String)>,
    /// Accounts with no first reading yet.
    pub waiting: Vec<String>,
    pub used_up: Vec<Item>,
    pub summary: Summary,
    /// The All Clear row: every Account reported, no notice, nothing running out.
    pub shows_clear_row: bool,
}

impl Board {
    /// The sections in drawing order, each with whether it shows: Pinned, Running Out, Use It or
    /// Lose It, All Clear, Needs Attention, Used Up.
    pub fn has_rows(&self) -> bool {
        self.summary == Summary::Listed || !self.pinned.is_empty()
    }
}

/// Seconds until the limit runs out at the current pace: linear projection of the share used
/// over the share of the window passed. None without a pace (no reset or length, under 1% or a
/// minute of the window passed, nothing used, or a unified limit).
pub fn runway(w: &UsageWindow, now: UnixTime) -> Option<i64> {
    let length = w.duration_secs.filter(|d| *d > 0)? as f64;
    let elapsed = limits::elapsed_share(w.resets_at, w.duration_secs, now)?;
    if elapsed < 0.01 || elapsed * length < 60.0 {
        return None;
    }
    let used = w.percent_used.value() / 100.0;
    let projected = used / elapsed;
    if used <= 0.0 || (projected >= 1.0 && used < 0.05) {
        return None;
    }
    Some(((1.0 - used).max(0.0) * length / projected).round() as i64)
}

/// Why Priority would list this limit, if at all (OpenUsage `PriorityItem.Reason.init`).
pub fn classify(
    w: &UsageWindow,
    unified: bool,
    now: UnixTime,
    t: AlertThresholds,
    use_it_or_lose_it: bool,
) -> Option<Reason> {
    if !w.is_current(now) {
        return None;
    }
    let used = w.percent_used.value();
    let left = 100.0 - used;
    if left.round() <= 0.0 {
        return Some(Reason::UsedUp { resets_at: w.resets_at });
    }
    let level = Level::of(used, t);
    if level != Level::Normal {
        let runway = if unified { None } else { runway(w, now) };
        return Some(Reason::Low { level, left, runway });
    }
    // The same rule as the Use it or lose it alert.
    let reset = w.resets_at?;
    (use_it_or_lose_it
        && !unified
        && headroom_core::notify::unused_near_reset(w.percent_used, w.resets_at, w.duration_secs, now))
    .then_some(Reason::UseItOrLoseIt { resets_at: reset })
}

/// Builds the board (OpenUsage `PriorityBoard.make`). `accounts` is in the user's order,
/// which breaks every tie; `use_it_or_lose_it` is the section's setting.
pub fn board(accounts: &[BoardAccount], now: UnixTime, t: AlertThresholds, use_it_or_lose_it: bool) -> Board {
    let mut pinned = Vec::new();
    let mut items: Vec<Item> = Vec::new();
    for a in accounts {
        for w in &a.limits {
            let reason = classify(w, a.unified, now, t, use_it_or_lose_it);
            if a.pinned && w.is_current(now) && reason.as_ref().is_none_or(|r| r.section() != Section::UsedUp) {
                pinned.push(Pinned {
                    account: a.id.clone(),
                    window: w.clone(),
                    reason: reason.clone(),
                });
            }
            if let Some(reason) = reason {
                items.push(Item {
                    account: a.id.clone(),
                    window: w.clone(),
                    reason,
                    pinned: a.pinned,
                });
            }
        }
    }
    // A stable sort keeps the user's order for ties.
    items.sort_by(|x, y| {
        let (a, b) = (x.reason.rank(), y.reason.rank());
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    let mut waiting = Vec::new();
    let mut notices = Vec::new();
    for a in accounts {
        let each: Vec<(String, ReadStatus)> = if a.members.is_empty() {
            vec![(a.id.clone(), a.status.clone())]
        } else {
            a.members.clone()
        };
        for (id, status) in each {
            match status {
                ReadStatus::Waiting => waiting.push(id),
                ReadStatus::Unavailable(why) => notices.push((id, why)),
                ReadStatus::Current => {}
            }
        }
    }
    let awaiting = accounts.is_empty() || !waiting.is_empty();
    let any_read = accounts.iter().any(|a| {
        if a.members.is_empty() {
            a.status == ReadStatus::Current
        } else {
            a.members.iter().any(|(_, s)| *s == ReadStatus::Current)
        }
    });
    let summary = if !items.is_empty() {
        Summary::Listed
    } else if !notices.is_empty() && any_read {
        Summary::SomeUnread
    } else if !notices.is_empty() {
        Summary::Unavailable
    } else if awaiting {
        Summary::WaitingForUsage
    } else if accounts.iter().any(|a| a.limits.iter().any(|w| w.is_current(now))) {
        Summary::AllClear
    } else {
        Summary::NoReportedLimits
    };
    let of = |s: Section| items.iter().filter(move |i| i.reason.section() == s).cloned();
    let running_out: Vec<Item> = of(Section::RunningOut).collect();
    Board {
        pinned,
        attention: running_out.iter().filter(|i| !i.pinned).cloned().collect(),
        use_it_or_lose_it: of(Section::UseItOrLoseIt).filter(|i| !i.pinned).collect(),
        used_up: of(Section::UsedUp).collect(),
        shows_clear_row: !awaiting && notices.is_empty() && running_out.is_empty(),
        running_out,
        notices,
        waiting,
        summary,
    }
}

#[cfg(test)]
mod tests;

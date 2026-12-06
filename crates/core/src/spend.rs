//! Spending a Reset Credit (spec, "Reset Credits"; ticket #27). The spend lifecycle of one Account
//! is one state type, [`Spend`], and one transition function, [`step`].
//!
//! The idempotency key ([`SpendKey`]: Claude `request_id`, Codex `redeem_request_id`) and the
//! Reset Credit it spends form a [`Pending`] spend. `step` asks the caller to store it
//! (`Effect::Send`) before the request and to clear it (`Effect::Clear`) only on a final Provider
//! answer (done or refused), as herdr's lib/spend.js does. While one is stored, every request for the
//! Account carries its key and credit: Cancel keeps it, a new Confirm reuses it and a restart
//! restores it (`SpendEvent::Restored`), so a spend whose answer was lost can never be followed by a
//! second spend under another key.

use std::fmt;

/// An idempotency key: 1–64 bytes of `[A-Za-z0-9_-]` (the form herdr sends and both Providers take).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SpendKey(String);

impl SpendKey {
    pub fn new(key: impl Into<String>) -> Result<Self, String> {
        let key = key.into();
        let ok =
            (1..=64).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if ok {
            Ok(Self(key))
        } else {
            Err(format!("spend key {key:?} is not 1-64 characters of [A-Za-z0-9_-]"))
        }
    }

    /// A new random key (std's per-process random hasher keys, the time and a counter).
    pub fn fresh() -> Self {
        use std::collections::hash_map::RandomState;
        use std::hash::BuildHasher;
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let a = RandomState::new().hash_one((n, t));
        let b = RandomState::new().hash_one((t, n, a));
        Self(format!("hr-{a:016x}{b:016x}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SpendKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SpendKey({})", self.0)
    }
}

/// What a Reset Credit refills (herdr's kinds; Codex credits are `Full`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CreditKind {
    /// The 5-hour (session) limit.
    Session,
    /// The weekly limit.
    Weekly,
    /// Gives back what the model-scoped weekly limit (Fable) used.
    Fable,
    /// The 5-hour and weekly limits.
    Full,
}

impl CreditKind {
    pub const ALL: [CreditKind; 4] = [Self::Session, Self::Weekly, Self::Fable, Self::Full];

    /// Stored string: never rename.
    pub fn key(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Weekly => "weekly",
            Self::Fable => "fable",
            Self::Full => "full",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }
}

/// One Reset Credit the Account can spend: its kind, the Provider's id for it (Claude grant id,
/// Codex credit id), the Claude organization, how many of this kind are left and when it ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub kind: CreditKind,
    pub org: Option<String>,
    pub credit: String,
    pub count: u32,
    pub ends_at: Option<i64>,
}

/// A spend whose request may have been sent: stored before the request, cleared on a final answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub key: SpendKey,
    pub offer: Offer,
}

/// How a spend request (or the read that lists the Reset Credits) ended. Only a *settled* answer
/// (herdr lib/resets.js answerOutcome: a 2xx with a final result) ends a spend; every other answer
/// leaves its key stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Settled: a 2xx saying the reset was applied (or this key already was).
    Done,
    /// Settled: a 2xx with any other final result (no credit, cooldown, not limited, …).
    Refused(String),
    /// Not settled: no answer, a timeout, 429, 5xx, any non-2xx (401/403 included, whatever its
    /// body says) or a 2xx with an unknown or unconfirmed result. The spend may or may not have
    /// happened; only a retry with the same key is safe.
    Unsettled(String),
}

/// The spend lifecycle of one Account. No spend (`None` in [`step`]) shows "Use credit".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spend {
    /// Reading which Reset Credits the Account has (reads only). `request` names the read: only
    /// its own answer ([`SpendEvent::Listed`] with the same `request`) is taken.
    Listing {
        request: u64,
    },
    /// The listed Reset Credits, one row each; `selected` is the row whose Use opened the confirm
    /// step (`None`: only the list shows). Nothing is sent.
    Armed {
        offers: Vec<Offer>,
        selected: Option<usize>,
    },
    /// The listing read failed or found nothing to spend.
    Unavailable {
        reason: String,
    },
    /// The request for this pending spend is in flight (the pending spend is stored).
    Spending {
        pending: Pending,
    },
    /// A settled answer arrived for `pending`; its stored pending spend is being
    /// deleted. Nothing new starts until `SpendEvent::Cleared` ends it (`refused`: the refusal).
    Settling {
        pending: Pending,
        refused: Option<String>,
    },
    /// A settled answer arrived for `pending`, but deleting its stored pending spend failed
    /// (`reason`): not shown as finished, since the record would come back as a held spend. Try
    /// again retries only the delete; nothing is sent again.
    Uncleared {
        pending: Pending,
        refused: Option<String>,
        reason: String,
    },
    Done,
    Refused {
        reason: String,
    },
    /// Not settled: the reset may have gone through. `reason` is shown ("sign in again" for a
    /// refused login); Try again sends the same request.
    Failed {
        pending: Pending,
        reason: String,
    },
    /// A stored pending spend with no request in flight (after Cancel on Failed, or after a
    /// restart): "a previous reset may have gone through", with Try again.
    Held {
        pending: Pending,
    },
}

#[derive(Clone, Debug)]
pub enum SpendEvent {
    /// The user pressed Use credit; `request` is a number the caller never used before for this
    /// Account, so an answer to an earlier (cancelled) read cannot be taken for this one.
    UseCredit { request: u64 },
    /// The Reset Credits the listing read `request` found (or why it found none).
    Listed {
        request: u64,
        result: Result<Vec<Offer>, Answer>,
    },
    /// The user pressed Use on the credit row `offers[i]`: its confirm step opens.
    Select(usize),
    /// The user collapsed the credit list.
    Collapse,
    /// The user pressed Reset now; `fresh` is used only when no pending spend is stored.
    Confirm { fresh: SpendKey },
    /// Cancel, Escape or OK.
    Cancel,
    /// The answer to the spend request.
    Answer(Answer),
    /// Try again.
    Retry,
    /// A pending spend found in the store (at launch).
    Restored(Pending),
    /// The caller finished `Effect::Clear`: the pending spend is deleted (or was not that key's).
    Cleared,
    /// The caller's `Effect::Clear` failed: the pending spend is still stored.
    ClearFailed { reason: String },
}

/// What the caller does after a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    /// List the Account's Reset Credits (reads only, never a spend) and answer with
    /// `SpendEvent::Listed` carrying this `request`.
    List {
        request: u64,
    },
    /// Store `pending` for the Account, then send its spend request. Nothing is sent when the
    /// store write fails.
    Send(Pending),
    /// A settled answer for the spend under this key: delete the Account's stored pending spend if
    /// it is still that key's, then read the Account again.
    Clear(SpendKey),
    /// An unsettled answer: read the Account again (its credits) and keep the pending spend.
    ReadAgain,
}

fn send(pending: Pending) -> (Option<Spend>, Effect) {
    (
        Some(Spend::Spending {
            pending: pending.clone(),
        }),
        Effect::Send(pending),
    )
}

/// The one transition function. `None` state = no spend in progress and none stored.
pub fn step(state: Option<Spend>, event: SpendEvent) -> (Option<Spend>, Effect) {
    use Spend::*;
    use SpendEvent as E;
    match (state, event) {
        // A stored pending spend wins over anything that has sent nothing.
        (
            None | Some(Listing { .. } | Armed { .. } | Unavailable { .. } | Done | Refused { .. }),
            E::Restored(pending),
        ) => (Some(Held { pending }), Effect::None),
        (None | Some(Done | Refused { .. } | Unavailable { .. }), E::UseCredit { request }) => {
            (Some(Listing { request }), Effect::List { request })
        }
        // An answer to another (cancelled, earlier) read changes nothing.
        (Some(Listing { request }), E::Listed { request: from, result }) if from == request => match result {
            Ok(offers) if !offers.is_empty() => (Some(Armed { offers, selected: None }), Effect::None),
            Ok(_) => (
                Some(Unavailable {
                    reason: "no Reset Credit is usable now".into(),
                }),
                Effect::None,
            ),
            Err(Answer::Refused(reason) | Answer::Unsettled(reason)) => (Some(Unavailable { reason }), Effect::None),
            // A listing read never answers Done; ignored as before.
            Err(Answer::Done) => (Some(Listing { request }), Effect::None),
        },
        (Some(Armed { offers, .. }), E::Select(i)) if i < offers.len() => (
            Some(Armed {
                offers,
                selected: Some(i),
            }),
            Effect::None,
        ),
        (
            Some(Armed {
                mut offers,
                selected: Some(i),
            }),
            E::Confirm { fresh },
        ) => send(Pending {
            key: fresh,
            offer: offers.swap_remove(i),
        }),
        // Cancel on a row's confirm step goes back to the list.
        (
            Some(Armed {
                offers,
                selected: Some(_),
            }),
            E::Cancel,
        ) => (Some(Armed { offers, selected: None }), Effect::None),
        // Reset now or Try again on a stored pending spend: the same key and credit.
        (Some(Held { pending }), E::Confirm { .. } | E::Retry) | (Some(Failed { pending, .. }), E::Retry) => {
            send(pending)
        }
        (Some(Listing { .. } | Armed { .. } | Unavailable { .. } | Done | Refused { .. }), E::Cancel | E::Collapse) => {
            (None, Effect::None)
        }
        // Cancel on a spend that may have gone through keeps it stored and reads the credits again.
        (Some(Failed { pending, .. }), E::Cancel) => (Some(Held { pending }), Effect::ReadAgain),
        (Some(Spending { pending }), E::Answer(Answer::Done)) => (
            Some(Settling {
                refused: None,
                pending: pending.clone(),
            }),
            Effect::Clear(pending.key),
        ),
        (Some(Spending { pending }), E::Answer(Answer::Refused(reason))) => (
            Some(Settling {
                refused: Some(reason),
                pending: pending.clone(),
            }),
            Effect::Clear(pending.key),
        ),
        (Some(Settling { refused: None, .. }), E::Cleared) => (Some(Done), Effect::ReadAgain),
        (
            Some(Settling {
                refused: Some(reason), ..
            }),
            E::Cleared,
        ) => (Some(Refused { reason }), Effect::ReadAgain),
        (Some(Settling { pending, refused }), E::ClearFailed { reason }) => (
            Some(Uncleared {
                pending,
                refused,
                reason,
            }),
            Effect::None,
        ),
        (Some(Uncleared { pending, refused, .. }), E::Retry) => (
            Some(Settling {
                pending: pending.clone(),
                refused,
            }),
            Effect::Clear(pending.key),
        ),
        (Some(Spending { pending }), E::Answer(Answer::Unsettled(reason))) => {
            (Some(Failed { pending, reason }), Effect::ReadAgain)
        }
        (state, _) => (state, Effect::None),
    }
}

//! Spending a Reset Credit (spec, "Reset Credits"; ticket #27). The spend lifecycle is one state
//! type, [`Spend`], and one transition function, [`step`]. A spend's idempotency key
//! ([`SpendKey`]: Claude `request_id`, Codex `redeem_request_id`) is fixed when the user
//! confirms, held in the state before any request, and every retry sends the same key, so a retry
//! that the Provider already applied cannot spend a second Reset Credit.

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

/// What a spend request needs besides the key: the Provider's id for the Reset Credit (Claude
/// grant id, Codex credit id) and, for Claude, the organization the grant belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpendTarget {
    pub org: Option<String>,
    pub credit: String,
}

/// How a spend request (or the reads that prepare it) ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The Provider applied the reset (or had already applied this key).
    Done,
    /// The Provider answered and will not reset (no credit, cooldown, login broken, …): final.
    Refused(String),
    /// No usable answer (network, 429, 5xx, an unknown body): the spend may or may not have
    /// happened; a retry with the same key is safe.
    NoAnswer(String),
}

/// The spend lifecycle of one Account's Reset Credit. Cancelled is the absence of a spend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spend {
    /// The confirm panel is open; nothing is sent.
    Armed,
    /// Confirmed: the key is fixed; the Reset Credit to spend is being looked up (reads only).
    Confirmed {
        key: SpendKey,
    },
    /// The spend request with this key and target is in flight.
    Spending {
        key: SpendKey,
        target: SpendTarget,
    },
    Done,
    Refused {
        reason: String,
    },
    /// No answer; Retry reuses `key` (and `target` once one was chosen).
    Failed {
        key: SpendKey,
        target: Option<SpendTarget>,
        reason: String,
    },
}

#[derive(Clone, Debug)]
pub enum SpendEvent {
    /// The user pressed Reset now; `key` is a fresh key, used only when the panel is Armed.
    Confirm(SpendKey),
    /// The user pressed Cancel or Escape. Ignored while a request may be in flight.
    Cancel,
    /// The Reset Credit to spend was found.
    Prepared(SpendTarget),
    Answer(Answer),
    /// The request (or its preparation) took too long.
    Timeout,
    /// The user pressed Try again on a failed spend.
    Retry,
}

/// What the caller does after a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    /// Look up the Reset Credit to spend (reads only, never a spend).
    Prepare,
    /// Send the spend request with exactly this key and target.
    Send {
        key: SpendKey,
        target: SpendTarget,
    },
}

/// The one transition function. `None` state = no spend (cancelled or dismissed).
pub fn step(state: Option<Spend>, event: SpendEvent) -> (Option<Spend>, Effect) {
    use Spend::*;
    use SpendEvent as E;
    let Some(state) = state else {
        return (None, Effect::None);
    };
    match (state, event) {
        (Armed, E::Confirm(key)) => (Some(Confirmed { key }), Effect::Prepare),
        (Armed | Done | Refused { .. } | Failed { .. }, E::Cancel) => (None, Effect::None),
        (Confirmed { key }, E::Prepared(target)) => (
            Some(Spending {
                key: key.clone(),
                target: target.clone(),
            }),
            Effect::Send { key, target },
        ),
        (Confirmed { key }, E::Answer(Answer::NoAnswer(reason))) => (
            Some(Failed {
                key,
                target: None,
                reason,
            }),
            Effect::None,
        ),
        (Confirmed { key }, E::Timeout) => (
            Some(Failed {
                key,
                target: None,
                reason: "timed out".into(),
            }),
            Effect::None,
        ),
        (Confirmed { .. } | Spending { .. }, E::Answer(Answer::Refused(reason))) => {
            (Some(Refused { reason }), Effect::None)
        }
        (Spending { .. }, E::Answer(Answer::Done)) => (Some(Done), Effect::None),
        (Spending { key, target }, E::Answer(Answer::NoAnswer(reason))) => (
            Some(Failed {
                key,
                target: Some(target),
                reason,
            }),
            Effect::None,
        ),
        (Spending { key, target }, E::Timeout) => (
            Some(Failed {
                key,
                target: Some(target),
                reason: "timed out".into(),
            }),
            Effect::None,
        ),
        (Failed { key, target: None, .. }, E::Retry) => (Some(Confirmed { key }), Effect::Prepare),
        (
            Failed {
                key,
                target: Some(target),
                ..
            },
            E::Retry,
        ) => (
            Some(Spending {
                key: key.clone(),
                target: target.clone(),
            }),
            Effect::Send { key, target },
        ),
        (state, _) => (Some(state), Effect::None),
    }
}

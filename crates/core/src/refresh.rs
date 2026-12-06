//! The refresh scheduler (spec, "Refresh scheduler"): each Account's refresh lifecycle as one
//! state type ([`Lifecycle`]) with one transition function ([`step`]), the [`Engine`] that every
//! lifecycle write goes through, one refresh [`round`] over every Provider, and the tightest
//! Usage Window selection the tray shows.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

use crate::account::AccountSource;
use crate::http::HttpTransport;
use crate::provider::{DetectedAccount, Provider, ProviderError, ProviderId};
use crate::snapshot::{AccountSnapshot, AccountStatus, Snapshot};
use crate::usage::{UnixTime, UsageReport, UsageWindow};

/// First backoff step for HTTP 429: 5 minutes.
pub const BACKOFF_BASE_SECS: u64 = 300;
/// Longest backoff: 60 minutes.
pub const BACKOFF_CAP_SECS: u64 = 3600;
/// A popup-open refresh skips an Account read this recently.
pub const POPUP_FRESH_SECS: i64 = 30;

/// What asked for a refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// The refresh interval elapsed (and the read at launch).
    Scheduled,
    /// The popup opened: skips Accounts read in the last 30 seconds.
    PopupOpen,
    /// The user chose Refresh now: retries a broken login too.
    RefreshNow,
}

/// A fingerprint of an Account's login (its token and expiry), never stored or shown. A broken
/// login is retried once the fingerprint changes (the user signed in again).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoginFingerprint(u64);

impl LoginFingerprint {
    pub fn of(account: &DetectedAccount) -> Self {
        let mut h = DefaultHasher::new();
        account.access_token.expose().hash(&mut h);
        account.expires_at.map(|t| t.0).hash(&mut h);
        Self(h.finish())
    }

    /// A fingerprint from a plain number (tests and fakes).
    pub fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

/// One Account's refresh lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lifecycle {
    /// No read running; `last_read` is when the last read finished, if any.
    Idle { last_read: Option<UnixTime> },
    /// A read is in flight. `strikes` counts the HTTP 429 answers in a row before it.
    Reading { strikes: u32, login: LoginFingerprint },
    /// HTTP 429: no read before `until`. `strikes` is the number of 429 answers in a row.
    BackingOff {
        until: UnixTime,
        strikes: u32,
        last_read: UnixTime,
    },
    /// HTTP 401/403 or an expired Detected Account token: no read until the login changes or the
    /// user chooses Refresh now.
    LoginBroken { login: LoginFingerprint, since: UnixTime },
    /// The answer no longer matched what the Provider module expects; read again on the next
    /// scheduled refresh.
    UnexpectedResponse { last_read: UnixTime },
}

/// How a read ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Read,
    RateLimited { retry_after_secs: Option<u64> },
    LoginBroken,
    UnexpectedResponse,
    Network,
}

impl Outcome {
    pub fn of(result: &Result<crate::usage::UsageReport, ProviderError>) -> Self {
        match result {
            Ok(_) => Outcome::Read,
            Err(ProviderError::BackingOff { retry_after_secs, .. }) => Outcome::RateLimited {
                retry_after_secs: *retry_after_secs,
            },
            Err(ProviderError::LoginBroken { .. }) => Outcome::LoginBroken,
            Err(ProviderError::UnexpectedResponse { .. }) => Outcome::UnexpectedResponse,
            Err(ProviderError::Network { .. }) => Outcome::Network,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A refresh asks whether to read this Account now.
    Due {
        trigger: Trigger,
        now: UnixTime,
        login: LoginFingerprint,
    },
    /// The read started by an earlier `Due` ended.
    Finished { outcome: Outcome, now: UnixTime },
}

/// The result of one transition: the next state, and whether to send a read now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub next: Lifecycle,
    pub read: bool,
}

/// Seconds to wait after the `strikes`-th HTTP 429 in a row (strikes >= 1):
/// max(Retry-After, 5 min × 2^(strikes−1)), capped at 60 minutes.
pub fn backoff_secs(strikes: u32, retry_after_secs: Option<u64>) -> u64 {
    let factor = 1u64.checked_shl(strikes.saturating_sub(1)).unwrap_or(u64::MAX);
    BACKOFF_BASE_SECS
        .saturating_mul(factor)
        .max(retry_after_secs.unwrap_or(0))
        .min(BACKOFF_CAP_SECS)
}

/// The refresh lifecycle's transition function: every lifecycle change goes through it.
pub fn step(state: Lifecycle, event: Event) -> Step {
    let stay = Step {
        next: state,
        read: false,
    };
    match event {
        Event::Due { trigger, now, login } => {
            let start = |strikes| Step {
                next: Lifecycle::Reading { strikes, login },
                read: true,
            };
            let fresh = |last: Option<UnixTime>| {
                trigger == Trigger::PopupOpen && last.is_some_and(|t| now.0.saturating_sub(t.0) < POPUP_FRESH_SECS)
            };
            match state {
                // One read in flight per Account: a second refresh joins it.
                Lifecycle::Reading { .. } => stay,
                Lifecycle::Idle { last_read } if fresh(last_read) => stay,
                Lifecycle::Idle { .. } => start(0),
                Lifecycle::UnexpectedResponse { last_read } if fresh(Some(last_read)) => stay,
                Lifecycle::UnexpectedResponse { .. } => start(0),
                Lifecycle::BackingOff { until, strikes, .. } => {
                    if now < until {
                        stay
                    } else {
                        start(strikes)
                    }
                }
                Lifecycle::LoginBroken { login: broken, .. } => {
                    if trigger == Trigger::RefreshNow || login != broken {
                        start(0)
                    } else {
                        stay
                    }
                }
            }
        }
        Event::Finished { outcome, now } => {
            let Lifecycle::Reading { strikes, login } = state else {
                // No read was in flight: nothing to finish.
                return stay;
            };
            let next = match outcome {
                Outcome::Read | Outcome::Network => Lifecycle::Idle { last_read: Some(now) },
                Outcome::UnexpectedResponse => Lifecycle::UnexpectedResponse { last_read: now },
                Outcome::LoginBroken => Lifecycle::LoginBroken { login, since: now },
                Outcome::RateLimited { retry_after_secs } => {
                    let strikes = strikes.saturating_add(1);
                    let wait = i64::try_from(backoff_secs(strikes, retry_after_secs)).unwrap_or(i64::MAX);
                    Lifecycle::BackingOff {
                        until: UnixTime(now.0.saturating_add(wait)),
                        strikes,
                        last_read: now,
                    }
                }
            };
            Step { next, read: false }
        }
    }
}

/// Every Account's lifecycle and latest reading. Lifecycle writes go only through [`Engine::apply`].
#[derive(Debug, Default)]
pub struct Engine {
    lifecycles: BTreeMap<String, Lifecycle>,
    /// The latest AccountSnapshot per Account id.
    latest: BTreeMap<String, AccountSnapshot>,
    /// Counts built Snapshots, so a slower round never replaces a newer Snapshot.
    generation: u64,
}

impl Engine {
    /// Starts from the last stored Snapshot: Accounts a refresh skips keep showing it.
    pub fn new(last: Option<&Snapshot>) -> Self {
        let latest = last
            .map(|s| s.accounts.iter().map(|a| (a.id.clone(), a.clone())).collect())
            .unwrap_or_default();
        Self {
            lifecycles: BTreeMap::new(),
            latest,
            generation: 0,
        }
    }

    pub fn lifecycle(&self, id: &str) -> Lifecycle {
        self.lifecycles
            .get(id)
            .copied()
            .unwrap_or(Lifecycle::Idle { last_read: None })
    }

    /// Applies one event to the Account's lifecycle; true when a read must be sent now.
    pub fn apply(&mut self, id: &str, event: Event) -> bool {
        let s = step(self.lifecycle(id), event);
        self.lifecycles.insert(id.to_owned(), s.next);
        s.read
    }

    /// The next time a backing-off Account will be read again.
    pub fn retry_at(&self, id: &str) -> Option<UnixTime> {
        match self.lifecycle(id) {
            Lifecycle::BackingOff { until, .. } => Some(until),
            _ => None,
        }
    }

    /// When a login-broken Account's login stopped working (the read that got 401/403 finished).
    pub fn login_broken_since(&self, id: &str) -> Option<UnixTime> {
        match self.lifecycle(id) {
            Lifecycle::LoginBroken { since, .. } => Some(since),
            _ => None,
        }
    }

    /// Keeps an Account's latest reading (rounds do this; the app does it for signed-in Accounts).
    pub fn record(&mut self, a: AccountSnapshot) {
        self.latest.insert(a.id.clone(), a);
    }

    /// The latest reading of every Account from `source`.
    pub fn latest_from(&self, source: AccountSource) -> Vec<AccountSnapshot> {
        self.latest.values().filter(|a| a.source == source).cloned().collect()
    }

    /// The Account's latest reading, if any.
    pub fn latest(&self, id: &str) -> Option<&AccountSnapshot> {
        self.latest.get(id)
    }
}

/// A Snapshot built by a round, numbered so the newest wins when two rounds overlap.
#[derive(Clone, Debug)]
pub struct Built {
    pub generation: u64,
    pub snapshot: Snapshot,
}

/// An Account signed in inside Headroom, as a round reads it (the second Account Source of a
/// round). `read` loads the token record, refreshes it when due and reads usage; it runs only when
/// the lifecycle allows a read, outside the engine lock.
pub struct SignedInRead<'a> {
    pub id: String,
    pub provider: ProviderId,
    pub label: String,
    /// The stored login's fingerprint, or why there is no usable stored login (shown as is).
    pub login: Result<LoginFingerprint, ProviderError>,
    pub read: Box<dyn FnOnce() -> Result<UsageReport, ProviderError> + 'a>,
}

/// How a further Account Source (the Proxy Hub) puts its Accounts into the Snapshot; called under
/// the engine lock when the round builds its Snapshot, after every read.
pub type Merge<'a> = Box<dyn FnOnce(&Engine, &mut Snapshot) + 'a>;

/// One refresh: detects every Provider's logins, reads each Detected and each signed-in Account the
/// lifecycle allows (outside the engine lock), runs `more` (further sources), and then, under one
/// lock, numbers the round and builds its Snapshot from every Account's latest reading. A Detected
/// Account with the id of a signed-in one is not read (the in-app sign-in wins). Accounts the round
/// skips keep their latest reading; a skip never writes one. `now` is called per read.
pub fn round<'a>(
    engine: &Mutex<Engine>,
    providers: &[&dyn Provider],
    signed_in: Vec<SignedInRead<'a>>,
    http: &dyn HttpTransport,
    trigger: Trigger,
    now: &dyn Fn() -> UnixTime,
    more: &dyn Fn() -> Option<Merge<'a>>,
) -> Built {
    let lock = || engine.lock().unwrap_or_else(|e| e.into_inner());
    let mut order = Vec::new();
    for provider in providers {
        match provider.detect() {
            Err(e) => {
                let a = AccountSnapshot {
                    id: format!("{}:{}", provider.id().key(), e.source.display()),
                    provider: provider.id(),
                    source: AccountSource::Detected,
                    label: e.source.display().to_string(),
                    status: AccountStatus::Unreadable(e),
                };
                order.push(a.id.clone());
                lock().record(a);
            }
            Ok(found) => {
                for account in found {
                    let id = account_id(provider.id(), &account);
                    if signed_in.iter().any(|s| s.id == id) {
                        continue;
                    }
                    order.push(id.clone());
                    read_account(
                        engine,
                        &id,
                        AccountSource::Detected,
                        *provider,
                        &account,
                        http,
                        trigger,
                        now,
                    );
                }
            }
        }
    }
    for s in signed_in {
        order.push(s.id.clone());
        let snapshot = |status| AccountSnapshot {
            id: s.id.clone(),
            provider: s.provider,
            source: AccountSource::SignedIn,
            label: s.label.clone(),
            status,
        };
        let login = match s.login {
            Ok(login) => login,
            Err(e) => {
                lock().record(snapshot(AccountStatus::Failed(e)));
                continue;
            }
        };
        let due = Event::Due {
            trigger,
            now: now(),
            login,
        };
        if !lock().apply(&s.id, due) {
            continue;
        }
        let result = guarded(s.provider, s.read);
        let outcome = Outcome::of(&result);
        let mut e = lock();
        e.apply(&s.id, Event::Finished { outcome, now: now() });
        e.record(snapshot(status_of(result)));
    }
    let merge = more();
    let mut e = lock();
    e.generation += 1;
    let mut snapshot = Snapshot {
        taken_at: now(),
        accounts: order.iter().filter_map(|id| e.latest.get(id).cloned()).collect(),
    };
    if let Some(merge) = merge {
        merge(&e, &mut snapshot);
    }
    Built {
        generation: e.generation,
        snapshot,
    }
}

fn status_of(result: Result<UsageReport, ProviderError>) -> AccountStatus {
    match result {
        Ok(report) => AccountStatus::Ok(report),
        Err(e) => AccountStatus::Failed(e),
    }
}

/// Runs one read; a read that panics ends as an unexpected response, so the Account's lifecycle
/// still gets its Finished event and never stays Reading.
fn guarded(
    provider: ProviderId,
    read: impl FnOnce() -> Result<UsageReport, ProviderError>,
) -> Result<UsageReport, ProviderError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)).unwrap_or_else(|_| {
        Err(ProviderError::UnexpectedResponse {
            provider,
            url: String::new(),
            reason: "the read panicked".into(),
        })
    })
}

/// Reads one Account if its lifecycle allows it now, through `http` and outside the engine lock,
/// and records the reading as the Account's latest. Detected and Proxy Hub Accounts read here.
#[allow(clippy::too_many_arguments)]
pub fn read_account(
    engine: &Mutex<Engine>,
    id: &str,
    source: AccountSource,
    provider: &dyn Provider,
    account: &DetectedAccount,
    http: &dyn HttpTransport,
    trigger: Trigger,
    now: &dyn Fn() -> UnixTime,
) {
    let lock = || engine.lock().unwrap_or_else(|e| e.into_inner());
    let due = Event::Due {
        trigger,
        now: now(),
        login: LoginFingerprint::of(account),
    };
    if !lock().apply(id, due) {
        return;
    }
    let result = guarded(provider.id(), || provider.read_usage(account, http, now()));
    let outcome = Outcome::of(&result);
    let mut e = lock();
    e.apply(id, Event::Finished { outcome, now: now() });
    e.record(AccountSnapshot {
        id: id.to_owned(),
        provider: provider.id(),
        source,
        label: account.label.clone(),
        status: status_of(result),
    });
}

/// The stable Account id of a Detected Account (`AccountSnapshot.id`).
pub fn account_id(provider: ProviderId, account: &DetectedAccount) -> String {
    let key = account.provider_account_id.as_deref().unwrap_or(&account.label);
    format!("{}:{key}", provider.key())
}

/// The tightest Usage Window among `accounts` with a fresh reading: the highest percent used whose
/// Window Reset has not passed at `now`; ties go to the sooner Window Reset (a window with no
/// reset time counts as later than any with one). Returns the Account and the window.
pub fn tightest<'a>(
    accounts: impl IntoIterator<Item = &'a AccountSnapshot>,
    now: UnixTime,
) -> Option<(&'a AccountSnapshot, &'a UsageWindow)> {
    let mut best: Option<(&AccountSnapshot, &UsageWindow)> = None;
    for a in accounts {
        let AccountStatus::Ok(report) = &a.status else {
            continue;
        };
        for w in report.current_windows(now) {
            let better = match best {
                None => true,
                Some((_, b)) => {
                    let (p, q) = (w.percent_used.value(), b.percent_used.value());
                    p > q || (p == q && reset_key(w) < reset_key(b))
                }
            };
            if better {
                best = Some((a, w));
            }
        }
    }
    best
}

/// The next time `tightest` over `accounts` can change without a new reading: the earliest Window
/// Reset after `now` among the fresh readings' current windows (the tray title is redrawn then).
/// None when no current window has a reset time.
pub fn next_reset_after<'a>(
    accounts: impl IntoIterator<Item = &'a AccountSnapshot>,
    now: UnixTime,
) -> Option<UnixTime> {
    accounts
        .into_iter()
        .filter_map(|a| match &a.status {
            AccountStatus::Ok(report) => Some(report),
            _ => None,
        })
        .flat_map(|report| report.current_windows(now).filter_map(|w| w.resets_at))
        .min()
}

fn reset_key(w: &UsageWindow) -> i64 {
    w.resets_at.map_or(i64::MAX, |t| t.0)
}

/// Tray text for a percent used: `42%`, or `–` when there is no fresh reading.
pub fn tray_text(window: Option<&UsageWindow>) -> String {
    match window {
        Some(w) => format!("{}%", w.percent_used.value().round()),
        None => "–".into(),
    }
}

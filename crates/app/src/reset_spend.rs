//! Spending a Reset Credit from the popup (ticket #27): the inline confirm panel's state per
//! Account and the worker that runs headroom_core::spend's lifecycle. The worker stores each
//! pending spend in the state store before its request and deletes it only on a final answer
//! (`Hooks::store_pending` / `clear_pending`); pending spends found at launch come back through
//! `restore`. Works for Detected, signed-in and Proxy Hub Accounts (`Route`).

use std::sync::{Mutex, OnceLock};

use headroom_core::proxy_hub::{HubTransport, HubUrl, TOKEN_PLACEHOLDER};
use headroom_core::spend::{Answer, CreditKind, Effect, Offer, Pending, Spend, SpendEvent, SpendKey, step};
use headroom_core::{AccountRecord, HttpTransport, ProviderId, Secret, UnixTime};
use headroom_providers::spend as provider_spend;

use crate::view::{CreditRow, Model, SpendView};

/// How requests reach the Provider for one Account.
pub enum Route {
    /// A Detected or signed-in Account: the token goes straight to the Provider.
    Direct { token: Secret },
    /// A Proxy Hub Account: the hub fills in the token (`$TOKEN$`).
    Hub {
        url: HubUrl,
        key: Secret,
        auth_index: String,
    },
}

/// The Provider calls of one Account, chosen once in `resolve`.
pub enum Spender {
    Claude {
        base_url: String,
    },
    /// `account`: the ChatGPT-Account-Id header value.
    Codex {
        base_url: String,
        account: Option<String>,
    },
}

/// What a spend needs to know about the Account at the time it runs.
pub struct Login {
    pub spender: Spender,
    pub route: Route,
}

/// What the app supplies.
pub struct Hooks {
    /// Re-render; `Some(key)` also moves keyboard focus to that element once it shows.
    pub changed: fn(Option<String>),
    /// Reads every Account again (credits and windows).
    pub read_again: fn(),
    pub login: fn(&str) -> Result<Login, String>,
    pub http: fn() -> Box<dyn HttpTransport>,
    pub now: fn() -> UnixTime,
    /// The Account's stored pending spend.
    pub stored: fn(&str) -> Result<Option<Pending>, String>,
    /// Writes the pending spend to the state store; an error means nothing is sent.
    pub store_pending: fn(&str, &Pending) -> Result<(), String>,
    /// Deletes the Account's pending spend if it is still the one under this key.
    pub clear_pending: fn(&str, &SpendKey) -> Result<(), String>,
}

static HOOKS: OnceLock<Hooks> = OnceLock::new();

struct Entry {
    id: String,
    state: Spend,
    /// When Use credit last opened this Account's panel (a counter): Escape takes the newest.
    opened: u64,
}

static OPENED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

static SPENDS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

pub fn set_hooks(hooks: Hooks) {
    let _ = HOOKS.set(hooks);
}

fn hooks() -> &'static Hooks {
    HOOKS
        .get()
        .unwrap_or_else(|| unreachable!("reset_spend::set_hooks runs in main before the popup"))
}

fn lock() -> std::sync::MutexGuard<'static, Vec<Entry>> {
    SPENDS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Applies one event to the Account's spend through `step`, the only write path.
fn apply(id: &str, event: SpendEvent) -> Effect {
    let mut all = lock();
    let pos = all.iter().position(|e| e.id == id);
    let state = pos.map(|i| all[i].state.clone());
    let (next, effect) = step(state, event);
    match (pos, next) {
        (Some(i), Some(s)) => all[i].state = s,
        (Some(i), None) => {
            all.remove(i);
        }
        (None, Some(s)) => all.push(Entry {
            id: id.to_owned(),
            state: s,
            opened: 0,
        }),
        (None, None) => {}
    }
    effect
}

fn state(id: &str) -> Option<Spend> {
    lock().iter().find(|e| e.id == id).map(|e| e.state.clone())
}

/// At launch: every pending spend the state store holds shows as "may have gone through".
pub fn restore(pending: Vec<(String, Pending)>) {
    for (id, p) in pending {
        eprintln!("headroom: pending Reset Credit spend on {id} (key {})", p.key.as_str());
        apply(&id, SpendEvent::Restored(p));
    }
}

/// A pending spend in the store wins over the panel (a second app run, or a restore that failed).
fn restore_stored(id: &str) {
    match (hooks().stored)(id) {
        Ok(Some(p)) => {
            apply(id, SpendEvent::Restored(p));
        }
        Ok(None) => {}
        Err(e) => eprintln!("headroom: {e}"),
    }
}

/// Expanding "N reset credits ▸": lists the Account's Reset Credits one by one (reads only).
pub fn use_credit(id: &str) {
    restore_stored(id);
    let n = OPENED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    // The open counter is never reused, so it also names this listing read.
    let effect = apply(id, SpendEvent::UseCredit { request: n });
    if let Some(e) = lock().iter_mut().find(|e| e.id == id) {
        e.opened = n;
    }
    run(id, effect);
}

/// Use on credit row `i`: opens that credit's confirm step.
pub fn select(id: &str, i: usize) {
    apply(id, SpendEvent::Select(i));
    (hooks().changed)(Some(format!("acct-{id}-cancel")));
}

/// Collapses the expanded credit list (a spend that may have gone through stays).
pub fn collapse(id: &str) {
    let effect = apply(id, SpendEvent::Collapse);
    run(id, effect);
}

/// Cancel, Escape or OK. A spend that may have gone through stays stored.
pub fn cancel(id: &str) {
    let effect = apply(id, SpendEvent::Cancel);
    run(id, effect);
}

/// Escape in the popup: cancels the newest open panel among the Accounts on screen (`shown`).
/// False when none takes it (the popup closes).
pub fn escape(shown: &[String]) -> bool {
    let open = escape_target(&lock(), shown).map(str::to_owned);
    match open {
        Some(id) => {
            cancel(&id);
            true
        }
        None => false,
    }
}

/// The panel Escape cancels: the newest opened among `shown` that is not sending or holding a
/// spend that may have gone through.
fn escape_target<'a>(all: &'a [Entry], shown: &[String]) -> Option<&'a str> {
    all.iter()
        .filter(|e| {
            shown.contains(&e.id)
                && !matches!(
                    e.state,
                    Spend::Spending { .. } | Spend::Settling { .. } | Spend::Uncleared { .. } | Spend::Held { .. }
                )
        })
        .max_by_key(|e| e.opened)
        .map(|e| e.id.as_str())
}

/// Reset now: a stored pending spend is sent again; otherwise a fresh key for the chosen credit.
pub fn confirm(id: &str) {
    restore_stored(id);
    let effect = apply(
        id,
        SpendEvent::Confirm {
            fresh: SpendKey::fresh(),
        },
    );
    run(id, effect);
}

/// Try again: the stored key and credit.
pub fn retry(id: &str) {
    let effect = apply(id, SpendEvent::Retry);
    run(id, effect);
}

fn focus_key(id: &str) -> Option<String> {
    match state(id) {
        Some(Spend::Armed { selected: Some(_), .. }) => Some(format!("acct-{id}-cancel")),
        Some(Spend::Armed { selected: None, .. }) => Some(format!("acct-{id}-use-0")),
        Some(Spend::Failed { .. } | Spend::Uncleared { .. } | Spend::Held { .. }) => {
            Some(format!("acct-{id}-try-again"))
        }
        _ => None,
    }
}

fn run(id: &str, effect: Effect) {
    let h = hooks();
    (h.changed)(None);
    if effect == Effect::None {
        return;
    }
    let id = id.to_owned();
    std::thread::spawn(move || {
        let mut effect = effect;
        loop {
            let event = match &effect {
                Effect::None => break,
                Effect::ReadAgain => {
                    (h.read_again)();
                    break;
                }
                // A failed delete is not a clean finish: the record stays and Try again retries
                // only the delete (review chunk B closure P2 reset_spend.rs:235).
                Effect::Clear(key) => match (h.clear_pending)(&id, key) {
                    Ok(()) => SpendEvent::Cleared,
                    Err(e) => {
                        eprintln!("headroom: clearing the pending spend of {id}: {e}");
                        SpendEvent::ClearFailed { reason: e }
                    }
                },
                Effect::List { request } => SpendEvent::Listed {
                    request: *request,
                    result: list(&id),
                },
                Effect::Send(p) => SpendEvent::Answer(match (h.store_pending)(&id, p) {
                    // Nothing was sent: Failed, and Try again stores and sends the same spend.
                    Err(e) => Answer::Unsettled(format!("not sent, the spend could not be stored ({e})")),
                    Ok(()) => {
                        eprintln!("headroom: spending a Reset Credit on {id} (key {})", p.key.as_str());
                        send(&id, p)
                    }
                }),
            };
            effect = apply(&id, event);
            (h.changed)(focus_key(&id));
        }
    });
}

/// The login's transport: the hub relay for a Proxy Hub Account, else `inner` itself.
fn with_transport<T>(login: &Login, inner: &dyn HttpTransport, f: impl FnOnce(&Secret, &dyn HttpTransport) -> T) -> T {
    match &login.route {
        Route::Direct { token } => f(token, inner),
        Route::Hub { url, key, auth_index } => {
            let hub = HubTransport {
                hub: url,
                key,
                auth_index,
                inner,
            };
            f(&Secret::new(TOKEN_PLACEHOLDER), &hub)
        }
    }
}

fn list(id: &str) -> Result<Vec<Offer>, Answer> {
    let h = hooks();
    let login = (h.login)(id).map_err(Answer::Refused)?;
    let inner = (h.http)();
    with_transport(&login, inner.as_ref(), |token, http| match &login.spender {
        Spender::Claude { base_url } => provider_spend::claude::list(base_url, token, http, (h.now)()),
        Spender::Codex { base_url, account } => {
            provider_spend::codex::list(base_url, token, account.as_deref(), http, (h.now)())
        }
    })
}

fn send(id: &str, p: &Pending) -> Answer {
    let h = hooks();
    let login = match (h.login)(id) {
        Ok(l) => l,
        // Nothing was sent; the pending spend stays stored for Try again.
        Err(e) => return Answer::Unsettled(e),
    };
    let inner = (h.http)();
    with_transport(&login, inner.as_ref(), |token, http| match &login.spender {
        Spender::Claude { base_url } => provider_spend::claude::spend(base_url, token, p, http),
        Spender::Codex { base_url, account } => {
            provider_spend::codex::spend(base_url, token, account.as_deref(), p, http)
        }
    })
}

/// The kind's name in the panel.
pub fn kind_name(kind: CreditKind) -> &'static str {
    match kind {
        CreditKind::Session => "5-hour",
        CreditKind::Weekly => "weekly",
        CreditKind::Fable => "Fable",
        CreditKind::Full => "full",
    }
}

/// The confirm question (docs/design.md, Reset credit; spec line 237): the Account, the kind and
/// the windows it refills, and the Reset Credit (its count of that kind and when it expires).
pub fn question(provider: ProviderId, label: &str, o: &Offer) -> String {
    let kind = kind_name(o.kind);
    let spend = if o.count <= 1 {
        format!("Spend your last {kind} reset credit")
    } else {
        format!("Spend 1 of {} {kind} reset credits", o.count)
    };
    let expires = o
        .ends_at
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .map(|t| format!(" (expires {})", t.with_timezone(&chrono::Local).format("%b %-d")))
        .unwrap_or_default();
    let what = match o.kind {
        CreditKind::Session => "5-hour limit",
        CreditKind::Weekly => "weekly limit",
        CreditKind::Fable => "weekly limit by what Fable used",
        CreditKind::Full => "5-hour and weekly limits",
    };
    format!("{spend}{expires} to refill {} {label} {what} now?", provider.name())
}

/// Puts each Account's spend into the popup model.
pub fn decorate(model: &mut Model) {
    let h24 = headroom::clock::uses_24h();
    let privacy = model.prefs.privacy_mode;
    let all = lock();
    for section in &mut model.sections {
        let provider = section.provider;
        for a in &mut section.accounts {
            let Some(e) = all.iter().find(|e| e.id == a.id) else {
                continue;
            };
            let q = |o: &Offer| question(provider, &a.label, o);
            // A Provider's refusal or settle code can name the login: Privacy Mode masks the
            // Account's id, its login part and any e-mail in it (review chunk B closure P1
            // view/model.rs:209, reset_spend.rs:365).
            let names = [a.id.as_str(), a.id.split_once(':').map_or("", |(_, who)| who)];
            let private = |t: &str| headroom::privacy::redact_text(t, &names, privacy);
            a.spend = Some(match &e.state {
                Spend::Listing { .. } => SpendView::Listing,
                Spend::Armed { offers, selected } => SpendView::Credits {
                    rows: offers
                        .iter()
                        .map(|o| CreditRow {
                            kind: kind_name(o.kind).to_owned(),
                            expires: o
                                .ends_at
                                .and_then(|t| headroom::limits::expiry_label(UnixTime(t), &chrono::Local, h24)),
                        })
                        .collect(),
                    confirm: selected.and_then(|i| Some((i, q(offers.get(i)?)))),
                },
                Spend::Spending { pending } | Spend::Settling { pending, .. } => SpendView::Resetting {
                    question: q(&pending.offer),
                },
                Spend::Failed { pending, reason } => SpendView::Failed {
                    question: q(&pending.offer),
                    error: private(&format!(
                        "Not confirmed ({reason}). The reset may have gone through; Try again sends the same request, so it cannot spend twice."
                    )),
                },
                Spend::Uncleared {
                    pending,
                    refused,
                    reason,
                } => SpendView::Failed {
                    question: q(&pending.offer),
                    error: private(&match refused {
                        None => format!(
                            "Reset credit spent, but its record could not be cleared ({reason}). Try again clears it; nothing is sent again."
                        ),
                        Some(r) => format!(
                            "Reset refused ({r}), but its record could not be cleared ({reason}). Try again clears it; nothing is sent again."
                        ),
                    }),
                },
                Spend::Held { pending } => SpendView::Held {
                    text: format!(
                        "A previous reset may have gone through ({} reset credit). Try again sends the same request, so it cannot spend twice.",
                        kind_name(pending.offer.kind)
                    ),
                },
                Spend::Unavailable { reason } => SpendView::Refused {
                    text: private(&format!("Can't use a reset credit: {reason}.")),
                },
                Spend::Done => SpendView::Done {
                    text: "Reset credit spent. Limits refilled.".into(),
                },
                Spend::Refused { reason } => SpendView::Refused {
                    text: private(&format!("Reset refused: {reason}.")),
                },
            });
        }
    }
}

/// Finds how to reach the Provider for Account `id`, in the merge order (signed in > Proxy Hub >
/// Detected). The caller copies `records` and the hub setting out of the state store, so no
/// store lock is held across the network calls here. A broken hub setting only matters to hub
/// Accounts. A signed-in token goes through the shared single-flight refresh first.
#[allow(clippy::too_many_arguments)]
pub fn resolve(
    id: &str,
    claude: &headroom_providers::ClaudeProvider,
    codex: &headroom_providers::CodexProvider,
    records: &[AccountRecord],
    hub: Result<Option<(HubUrl, Secret)>, String>,
    secrets: &dyn headroom_core::SecretStore,
    http: &dyn HttpTransport,
    now: UnixTime,
) -> Result<Login, String> {
    use headroom_core::token_refresh::SignedInAccount;
    use headroom_core::{AccountSource, Provider, proxy_hub};
    use headroom_providers::{codex_sign_in, oauth};
    let provider = id
        .split_once(':')
        .and_then(|(p, _)| ProviderId::from_key(p))
        .ok_or_else(|| format!("Account id {id:?} names no Provider"))?;
    let spender = |account: Option<String>| match provider {
        ProviderId::Claude => Ok(Spender::Claude {
            base_url: claude.base_url().to_owned(),
        }),
        ProviderId::Codex => Ok(Spender::Codex {
            base_url: codex.base_url().to_owned(),
            account,
        }),
        other => Err(format!("{} has no Reset Credits", other.name())),
    };
    if let Some(record) = records
        .iter()
        .find(|r| r.id.as_str() == id && r.source == AccountSource::SignedIn)
        && let Some(account) = SignedInAccount::new(record)
    {
        let refresh = |r: &headroom_core::TokenRecord| match provider {
            ProviderId::Claude => oauth::refresh(&oauth::claude_client(), r, http, now),
            _ => codex_sign_in::refresh(&codex_sign_in::codex_client(), r, http, now),
        };
        let token = headroom::signed_in::refresher()
            .current(&account, secrets, now, &refresh)
            .map_err(|e| format!("{e}; sign in again with Add account → {}", provider.name()))?;
        return Ok(Login {
            spender: spender(token.provider_account_id)?,
            route: Route::Direct {
                token: token.access_token,
            },
        });
    }
    match hub {
        Ok(Some((url, key))) => {
            if let Ok(listed) = proxy_hub::list_accounts(&url, &key, http)
                && let Some(h) = listed
                    .into_iter()
                    .find(|h| h.id() == id && h.provider == provider && !h.disabled)
            {
                return Ok(Login {
                    spender: spender(h.provider_account_id.clone())?,
                    route: Route::Hub {
                        url,
                        key,
                        auth_index: h.auth_index,
                    },
                });
            }
        }
        Ok(None) => {}
        Err(e) => eprintln!("headroom: Proxy Hub setting unreadable, looking for {id} elsewhere: {e}"),
    }
    let detected = match provider {
        ProviderId::Claude => claude.detect(),
        _ => codex.detect(),
    }
    .map_err(|e| e.to_string())?;
    let d = detected
        .into_iter()
        .find(|d| headroom_core::refresh::account_id(provider, d) == id)
        .ok_or_else(|| format!("the login of {id} is no longer on this machine"))?;
    Ok(Login {
        spender: spender(d.provider_account_id)?,
        route: Route::Direct { token: d.access_token },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, state: Spend, opened: u64) -> Entry {
        Entry {
            id: id.into(),
            state,
            opened,
        }
    }

    // Requirement (docs/design.md "Escape cancels"; review-spend-closure P2): Escape cancels the
    // panel on screen, the newest one opened, never a hidden Account's leftover result or a
    // panel holding a spend that may have gone through.
    #[test]
    fn escape_cancels_the_newest_panel_on_screen() {
        let armed = || Spend::Armed {
            offers: Vec::new(),
            selected: None,
        };
        let all = [
            entry("codex:hidden", Spend::Done, 9),
            entry("claude:a", armed(), 1),
            entry("codex:b", armed(), 2),
            entry("codex:held", Spend::Listing { request: 1 }, 0),
        ];
        let shown = ["claude:a".to_owned(), "codex:b".to_owned()];
        assert_eq!(escape_target(&all, &shown), Some("codex:b"));
        assert_eq!(escape_target(&all, &shown[..1]), Some("claude:a"));
        assert_eq!(
            escape_target(&all[..1], &shown),
            None,
            "a hidden Account's result took Escape"
        );
    }
}

//! Spending a Reset Credit from the popup (ticket #27): the inline confirm panel's state per
//! Account and the worker that runs headroom_core::spend's lifecycle. The idempotency key is put
//! into the Account's state (Confirmed) before any request leaves, and every retry takes it from
//! there. Works for Detected, signed-in and Proxy Hub Accounts (`Route`).

use std::sync::{Mutex, OnceLock};

use headroom_core::proxy_hub::{HubTransport, HubUrl};
use headroom_core::spend::{Answer, Effect, Spend, SpendEvent, SpendKey, SpendTarget, step};
use headroom_core::{HttpTransport, ProviderId, Secret, UnixTime};
use headroom_providers::spend as provider_spend;

use crate::view::{AccountView, Model, SpendView};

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

/// What a spend needs to know about the Account at the time it runs.
pub struct Login {
    pub provider: ProviderId,
    pub route: Route,
    /// Codex: the ChatGPT-Account-Id header value.
    pub chatgpt_account: Option<String>,
    /// Provider origins (`https://api.anthropic.com`, `https://chatgpt.com`, or a test server).
    pub base_url: String,
}

/// What the app supplies: a re-render, a read of every Account, and the Account's login.
pub struct Hooks {
    pub changed: fn(),
    pub read_again: fn(),
    pub login: fn(&str) -> Result<Login, String>,
    pub http: fn() -> Box<dyn HttpTransport>,
    pub now: fn() -> UnixTime,
}

static HOOKS: OnceLock<Hooks> = OnceLock::new();

struct Entry {
    id: String,
    state: Spend,
}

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

/// Applies one event to the Account's spend through `step`, the only write path, and returns
/// the effect to run. An Account with no spend takes only `use_credit`.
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
        }),
        (None, None) => {}
    }
    effect
}

/// "Use credit": opens the confirm panel. Nothing is sent.
pub fn use_credit(id: &str) {
    let mut all = lock();
    if !all.iter().any(|e| e.id == id) {
        all.push(Entry {
            id: id.to_owned(),
            state: Spend::Armed,
        });
    }
    drop(all);
    (hooks().changed)();
}

/// Cancel, Escape or OK on a finished spend.
pub fn cancel(id: &str) {
    apply(id, SpendEvent::Cancel);
    (hooks().changed)();
}

/// Reset now: fixes a fresh key in the Account's state, then looks up the Reset Credit.
pub fn confirm(id: &str) {
    let effect = apply(id, SpendEvent::Confirm(SpendKey::fresh()));
    run(id, effect);
}

/// Try again on a failed spend: the same key (and Reset Credit, once one was chosen).
pub fn retry(id: &str) {
    let effect = apply(id, SpendEvent::Retry);
    run(id, effect);
}

fn run(id: &str, effect: Effect) {
    (hooks().changed)();
    if effect == Effect::None {
        return;
    }
    let id = id.to_owned();
    std::thread::spawn(move || {
        let mut effect = effect;
        loop {
            let event = match &effect {
                Effect::None => break,
                Effect::Prepare => match prepare(&id) {
                    Ok(target) => SpendEvent::Prepared(target),
                    Err(a) => SpendEvent::Answer(a),
                },
                Effect::Send { key, target } => {
                    eprintln!("headroom: spending a Reset Credit on {id} (key {})", key.as_str());
                    SpendEvent::Answer(send(&id, target, key))
                }
            };
            let done = matches!(event, SpendEvent::Answer(Answer::Done));
            effect = apply(&id, event);
            (hooks().changed)();
            if done {
                (hooks().read_again)();
            }
        }
    });
}

fn transport<'a>(login: &'a Login, inner: &'a dyn HttpTransport) -> (Secret, Box<dyn HttpTransport + 'a>) {
    match &login.route {
        Route::Direct { token } => (token.clone(), Box::new(Pass(inner))),
        Route::Hub { url, key, auth_index } => (
            Secret::new(headroom_core::proxy_hub::TOKEN_PLACEHOLDER),
            Box::new(HubTransport {
                hub: url,
                key,
                auth_index,
                inner,
            }),
        ),
    }
}

struct Pass<'a>(&'a dyn HttpTransport);

impl HttpTransport for Pass<'_> {
    fn send(
        &self,
        r: &headroom_core::HttpRequest,
    ) -> Result<headroom_core::HttpResponse, headroom_core::TransportError> {
        self.0.send(r)
    }
}

fn prepare(id: &str) -> Result<SpendTarget, Answer> {
    let h = hooks();
    let login = (h.login)(id).map_err(Answer::Refused)?;
    let inner = (h.http)();
    let (token, http) = transport(&login, inner.as_ref());
    match login.provider {
        ProviderId::Claude => provider_spend::claude::prepare(&login.base_url, &token, http.as_ref(), (h.now)()),
        ProviderId::Codex => provider_spend::codex::prepare(
            &login.base_url,
            &token,
            login.chatgpt_account.as_deref(),
            http.as_ref(),
            (h.now)(),
        ),
        other => Err(Answer::Refused(format!("{} has no Reset Credits", other.name()))),
    }
}

fn send(id: &str, target: &SpendTarget, key: &SpendKey) -> Answer {
    let h = hooks();
    let login = match (h.login)(id) {
        Ok(l) => l,
        // The key and target stay in Failed: Try again sends the same ones.
        Err(e) => return Answer::NoAnswer(e),
    };
    let inner = (h.http)();
    let (token, http) = transport(&login, inner.as_ref());
    match login.provider {
        ProviderId::Claude => provider_spend::claude::spend(&login.base_url, &token, target, key, http.as_ref()),
        ProviderId::Codex => provider_spend::codex::spend(
            &login.base_url,
            &token,
            login.chatgpt_account.as_deref(),
            target,
            key,
            http.as_ref(),
        ),
        other => Answer::Refused(format!("{} has no Reset Credits", other.name())),
    }
}

/// The confirm question (docs/design.md, Reset credit).
pub fn question(provider: ProviderId, a: &AccountView, credits: u32) -> String {
    let spend = if credits <= 1 {
        "Spend your last reset credit".to_owned()
    } else {
        format!("Spend 1 of {credits} reset credits")
    };
    let mut names: Vec<String> = a.limits.iter().map(|l| l.label.to_lowercase()).collect();
    names.dedup();
    let what = match names.len() {
        0 => "limits".to_owned(),
        1 => format!("{} limit", names[0]),
        n => format!("{} and {} limits", names[..n - 1].join(", "), names[n - 1]),
    };
    format!("{spend} to refill {} {} {what} now?", provider.name(), a.label)
}

/// Puts each Account's spend into the popup model.
pub fn decorate(model: &mut Model) {
    let all = lock();
    for section in &mut model.sections {
        let provider = section.provider;
        for a in &mut section.accounts {
            let Some(e) = all.iter().find(|e| e.id == a.id) else {
                continue;
            };
            let q = question(provider, a, a.reset_credits.unwrap_or(1));
            a.spend = Some(match &e.state {
                Spend::Armed => SpendView::Armed { question: q },
                Spend::Confirmed { .. } | Spend::Spending { .. } => SpendView::Resetting { question: q },
                Spend::Failed { reason, .. } => SpendView::Failed {
                    question: q,
                    error: format!("The reset did not go through: {reason}. Try again sends the same request."),
                },
                Spend::Done => SpendView::Done {
                    text: "Reset credit spent. Limits refilled.".into(),
                },
                Spend::Refused { reason } => SpendView::Refused {
                    text: format!("Reset refused: {reason}."),
                },
            });
        }
    }
}

/// Finds how to reach the Provider for Account `id`, in the merge order (signed in > Proxy Hub >
/// Detected). A signed-in token goes through the shared single-flight refresh first.
pub fn resolve(
    id: &str,
    claude: &headroom_providers::ClaudeProvider,
    codex: &headroom_providers::CodexProvider,
    store: Option<&headroom_core::Store>,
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
    let base_url = match provider {
        ProviderId::Claude => claude.usage_url().split("/api/").next().unwrap_or_default().to_owned(),
        ProviderId::Codex => codex
            .usage_url()
            .split("/backend-api/")
            .next()
            .unwrap_or_default()
            .to_owned(),
        other => return Err(format!("{} has no Reset Credits", other.name())),
    };
    let login = |route, chatgpt_account| Login {
        provider,
        route,
        chatgpt_account,
        base_url: base_url.clone(),
    };
    if let Some(store) = store {
        let records = store.accounts().map_err(|e| e.to_string())?;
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
            return Ok(login(
                Route::Direct {
                    token: token.access_token,
                },
                token.provider_account_id,
            ));
        }
        if let Some((url, key)) = proxy_hub::configured(store, secrets)?
            && let Ok(listed) = proxy_hub::list_accounts(&url, &key, http)
            && let Some(h) = listed
                .into_iter()
                .find(|h| h.id() == id && h.provider == provider && !h.disabled)
        {
            let chatgpt = h.provider_account_id.clone();
            return Ok(login(
                Route::Hub {
                    url,
                    key,
                    auth_index: h.auth_index,
                },
                chatgpt,
            ));
        }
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
    Ok(login(Route::Direct { token: d.access_token }, d.provider_account_id))
}

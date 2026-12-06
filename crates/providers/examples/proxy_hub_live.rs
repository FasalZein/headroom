//! Live, read-only Proxy Hub check (ticket #17): lists a CLIProxyAPI's Accounts and reads each
//! enabled one's usage through the Claude, Codex and Grok modules. Spends nothing (GET reads only).
//!
//!   HEADROOM_HUB_KEY_FILE=<file with the management key> cargo run -p headroom-providers \
//!     --example proxy_hub_live [-- <hub url, default http://127.0.0.1:8317>]
//!
//! Prints Provider, disabled flag, status and Usage Windows; e-mails redacted, never a key or token.

use std::sync::Mutex;

use headroom_core::proxy_hub::{self, DEFAULT_HUB_URL, HubUrl};
use headroom_core::refresh::{Engine, Trigger};
use headroom_core::{AccountStatus, Provider, Secret, UnixTime};
use headroom_providers::{ClaudeProvider, CodexProvider, DirectTransport, GrokProvider};

fn redact(label: &str) -> String {
    match label.split_once('@') {
        Some((user, _)) => format!("{}…@…", user.chars().next().unwrap_or('?')),
        None => label.chars().take(3).collect::<String>() + "…",
    }
}

fn main() {
    let url = std::env::args().nth(1).unwrap_or_else(|| DEFAULT_HUB_URL.into());
    let hub = HubUrl::parse(&url).unwrap_or_else(|e| panic!("{e}"));
    let file = std::env::var("HEADROOM_HUB_KEY_FILE").expect("HEADROOM_HUB_KEY_FILE names the key file");
    let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("cannot read {file}: {e}"));
    let key = Secret::new(text.lines().next().unwrap_or_default().trim());
    let now = || {
        UnixTime(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64,
        )
    };
    let (claude, codex, grok) = (
        ClaudeProvider::from_env(),
        CodexProvider::from_env(),
        GrokProvider::from_env(),
    );
    let providers: [&dyn Provider; 3] = [&claude, &codex, &grok];
    let engine = Mutex::new(Engine::new(None));
    let round = proxy_hub::round(
        &engine,
        &hub,
        &key,
        &providers,
        &DirectTransport::new(),
        Trigger::RefreshNow,
        &now,
    );
    println!("hub {hub}: {:?}", round.hub.as_ref().map_err(|e| e.to_string()));
    for a in &round.accounts {
        let id =
            a.id.split_once(':')
                .map_or(a.id.clone(), |(p, rest)| format!("{p}:{}", redact(rest)));
        println!("{} {:?} {id} [{}]", a.provider.name(), a.source, redact(&a.label));
        match &a.status {
            AccountStatus::Ok(r) => {
                println!(
                    "  ok, subscription {:?}, reset credits {:?}",
                    r.subscription, r.reset_credits
                );
                for w in &r.windows {
                    println!(
                        "  {} {}: {:.1}% resets {:?}",
                        w.id,
                        w.label,
                        w.percent_used.value(),
                        w.resets_at.map(|t| t.0)
                    );
                }
            }
            other => println!("  {other:?}"),
        }
    }
}

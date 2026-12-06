//! The Proxy Hub in a refresh round: reads the connected hub's Accounts through the refresh
//! lifecycle (headroom_core::proxy_hub::round) and puts them into the round's Snapshot.

use std::sync::Mutex;

use headroom_core::proxy_hub::{self, HubUrl};
use headroom_core::refresh::{Engine, Merge, Trigger};
use headroom_core::{HttpTransport, Provider, Secret, Snapshot, UnixTime};

/// The hub as the app found it at the start of a round: `configured`'s answer.
pub type Configured = Result<Option<(HubUrl, Secret)>, String>;

/// Reads the hub's Accounts (when a hub is connected) as the last source of a refresh round, and
/// returns how the round merges them into its Snapshot after the Detected and signed-in Accounts
/// (spec, "Account identity"). The merge runs under the round's build lock and takes each Account's
/// latest reading then, so a slower round never shows an older one.
pub fn reads<'a>(
    hub: Configured,
    engine: &Mutex<Engine>,
    providers: &[&dyn Provider],
    http: &dyn HttpTransport,
    trigger: Trigger,
    now: &dyn Fn() -> UnixTime,
) -> Option<Merge<'a>> {
    let (url, key) = match hub {
        Ok(None) => return None,
        Ok(Some(hub)) => hub,
        Err(e) => {
            eprintln!("headroom: {e}");
            return None;
        }
    };
    let round = proxy_hub::round(engine, &url, &key, providers, http, trigger, now);
    match &round.hub {
        Ok(()) => eprintln!("headroom: Proxy Hub {url}: {} Accounts", round.accounts.len()),
        Err(e) => eprintln!("headroom: {e}"),
    }
    let listed = round.hub.is_ok();
    Some(Box::new(move |engine: &Engine, snapshot: &mut Snapshot| {
        let accounts = round
            .accounts
            .into_iter()
            .map(|a| match engine.latest(&a.id) {
                Some(latest) if listed => latest.clone(),
                _ => a,
            })
            .collect();
        proxy_hub::merge(snapshot, accounts);
    }))
}

/// Test builds only: connects the hub named by `HEADROOM_TEST_PROXY_HUB_URL` with the key in
/// `HEADROOM_TEST_PROXY_HUB_KEY` at launch, through the same settings API the Add account sheet
/// will call (end-to-end runs pair it with `RUNE_CREDENTIALS=memory`).
#[cfg(feature = "test-endpoints")]
pub fn connect_from_env(store: &headroom_core::Store, http: &dyn HttpTransport) {
    let (Ok(url), Ok(key)) = (
        std::env::var("HEADROOM_TEST_PROXY_HUB_URL"),
        std::env::var("HEADROOM_TEST_PROXY_HUB_KEY"),
    ) else {
        return;
    };
    match proxy_hub::connect(&url, &Secret::new(key), http, &crate::keychain::system_store(), store) {
        Ok(listed) => eprintln!("headroom: Proxy Hub connected: {} Accounts", listed.len()),
        Err(e) => eprintln!("headroom: {e}"),
    }
}

//! Notifications (spec, "Notifications"): core's notification rules after every read, checked
//! against the notification ledger in the state store, posted through rune-notify. A click opens
//! the popup at the Account the notification is about.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

use chrono::{Datelike, Local};
use headroom::keychain::BUNDLE_ID;
use headroom_core::notify::{Alert, Notifier, Rules, unsent};
use headroom_core::{CivilDate, Snapshot, Store, UnixTime};

/// The user-info key a notification carries its Account id under.
const ACCOUNT: &str = "account";

/// Gives the process its notification identity (Windows), asks for permission (macOS, without
/// posting) and routes clicks to `open_account` with the Account id.
pub fn install(open_account: impl Fn(String) + Send + Sync + 'static) {
    if let Err(e) = rune_notify::register(&rune_notify::Identity::new(BUNDLE_ID, "Headroom")) {
        eprintln!("headroom: notifications: cannot register the app identity: {e}");
    }
    rune_notify::on_click(move |click| match click.get(ACCOUNT) {
        Some(id) => {
            eprintln!("headroom: notification clicked for {id}");
            open_account(id.to_owned());
        }
        None => eprintln!("headroom: notification clicked without an Account: {}", click.id),
    });
    if cfg!(target_os = "macos") {
        rune_notify::request_permission(|p| eprintln!("headroom: notification permission {p:?}"));
    }
}

/// Evaluates the rules for the Snapshot just published (`shown`: without hidden Accounts) and
/// posts each event the ledger did not hold yet.
pub fn after_read(notifier: &Mutex<Notifier>, store: &Store, shown: &Snapshot) {
    let settings = match store.settings() {
        Ok(s) => s,
        Err(e) => return eprintln!("headroom: notifications skipped: {e}"),
    };
    let renewals = match store.renewals() {
        Ok(r) => r,
        Err(e) => return eprintln!("headroom: notifications skipped: {e}"),
    };
    let Some(today) = local_today() else {
        return eprintln!("headroom: notifications skipped: the local date is out of range");
    };
    let alerts = notifier.lock().unwrap_or_else(|e| e.into_inner()).observe(
        shown,
        &renewals,
        &Rules::from_settings(&settings),
        today,
    );
    match unsent(store, alerts, now()) {
        Ok(fresh) => fresh.iter().for_each(post),
        Err(e) => eprintln!("headroom: notifications skipped: {e}"),
    }
}

fn post(a: &Alert) {
    // Windows toast tags are at most 64 characters: the id is a hash of the ledger key.
    let mut h = DefaultHasher::new();
    a.key.hash(&mut h);
    let n = rune_notify::Notification::new(format!("headroom-{:016x}", h.finish()), a.title())
        .body(a.body())
        .info(ACCOUNT, a.account_id.clone());
    let posted = rune_notify::post(&n);
    eprintln!(
        "headroom: notification {} ({}): {} / {}",
        a.key,
        if posted {
            "posted"
        } else {
            "not posted: this process cannot post"
        },
        a.title(),
        a.body()
    );
}

fn local_today() -> Option<CivilDate> {
    let d = Local::now().date_naive();
    CivilDate::new(d.year(), u8::try_from(d.month()).ok()?, u8::try_from(d.day()).ok()?).ok()
}

fn now() -> UnixTime {
    UnixTime(Local::now().timestamp())
}

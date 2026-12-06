//! Notifications (spec, "Notifications"): core's notification rules after every read, checked
//! against the notification ledger in the state store, posted through rune-notify. A click opens
//! the popup at the Account the notification is about.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

use chrono::Local;
use headroom::keychain::BUNDLE_ID;
use headroom_core::notify::{Alert, Notifier, Rules, notify_each};
use headroom_core::{Snapshot, Store, UnixTime};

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
            eprintln!("headroom: notification clicked for an Account");
            open_account(id.to_owned());
        }
        None => eprintln!("headroom: notification clicked without an Account: {}", click.id),
    });
    if cfg!(target_os = "macos") {
        rune_notify::request_permission(|p| eprintln!("headroom: notification permission {p:?}"));
    }
}

/// The notification rules' memory at launch: the last readings from the state store's history.
pub fn notifier_at_launch(store: Option<&Store>) -> Notifier {
    let Some(store) = store else {
        return Notifier::default();
    };
    Notifier::from_store(store).unwrap_or_else(|e| {
        eprintln!("headroom: notifications start without the last readings: {e}");
        Notifier::default()
    })
}

/// Evaluates the rules for the Snapshot just published (`shown`: without hidden Accounts) and
/// posts each event the ledger did not hold yet. Hidden Accounts get no notification of any kind.
pub fn after_read(notifier: &Mutex<Notifier>, store: &Store, shown: &Snapshot) {
    let settings = match store.settings() {
        Ok(s) => s,
        Err(e) => return eprintln!("headroom: notifications skipped: {e}"),
    };
    // Privacy Mode hides names in banners too; unreadable preferences post nothing identifying.
    let privacy = store.display_prefs().map_or_else(
        |e| {
            eprintln!("headroom: notifications: display preferences unreadable, banners stay private: {e}");
            true
        },
        |p| p.privacy_mode,
    );
    let alerts = notifier
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .observe(shown, &Rules::from_settings(&settings));
    if let Err(e) = notify_each(store, alerts, now(), &mut |a: &Alert| post(a, privacy)) {
        eprintln!("headroom: notifications stopped: {e}");
    }
}

/// The banner's (title, body): the Account name in the body and e-mails anywhere (a provider's
/// window label can hold one) are hidden while Privacy Mode is on. The Account id rides along
/// only as the click's routing info, never as shown text.
pub(crate) fn banner(a: &Alert, privacy: bool) -> (String, String) {
    if !privacy {
        return (a.title(), a.body());
    }
    // The body is built from a masked identity (a name of any length, review P1 privacy.rs:58);
    // provider-supplied text (window labels) is then sanitized separately.
    let names: Vec<&str> = vec![a.label.as_str(), a.account_id.as_str()];
    let mut masked = a.clone();
    masked.label = headroom::privacy::MASK.into();
    let hide = |t: String| headroom::privacy::redact_text(&t, &names, true);
    (hide(masked.title()), hide(masked.body()))
}

fn post(a: &Alert, privacy: bool) {
    // Windows toast tags are at most 64 characters: the id is a hash of the ledger key.
    let mut h = DefaultHasher::new();
    a.key.text().hash(&mut h);
    let tag = format!("headroom-{:016x}", h.finish());
    let (title, body) = banner(a, privacy);
    let n = rune_notify::Notification::new(tag.clone(), title.clone())
        .body(body.clone())
        .info(ACCOUNT, a.account_id.clone());
    let posted = rune_notify::post(&n);
    // Test builds (fake Accounts only): the ledger key, post's return and the banner text, which
    // e2e-notify and e2e-pace-alerts check (whether the OS shows it is the permission line).
    #[cfg(feature = "test-endpoints")]
    eprintln!(
        "headroom: test notification {} posted={posted} title={title:?} body={body:?}",
        a.key.text()
    );
    #[cfg(not(feature = "test-endpoints"))]
    let _ = (&title, &body);
    // The log names the tag and the kind, not the ledger key, label or body (they can hold the
    // Account's name or e-mail).
    eprintln!(
        "headroom: notification {tag} {} ({})",
        kind_name(a),
        if posted {
            "posted"
        } else {
            "not posted: this process cannot post"
        },
    );
}

fn kind_name(a: &Alert) -> &'static str {
    use headroom_core::notify::AlertKind as K;
    match a.kind {
        K::Threshold { .. } => "threshold",
        K::WindowReset { .. } => "window reset",
        K::LoginBroken => "login broken",
        K::BurningFast { .. } => "burning fast",
        K::UseItOrLoseIt { .. } => "use it or lose it",
    }
}

fn now() -> UnixTime {
    UnixTime(Local::now().timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;
    use headroom_core::notify::{AlertKind, LedgerKey};
    use headroom_core::{Percent, ProviderId};
    use hegel::TestCase;
    use hegel::generators as gs;

    // Requirement (owner decision: Privacy Mode hides names/e-mails in notification banners; review
    // P1 notices.rs:67): with Privacy Mode on, no banner text holds the Account's name or any
    // e-mail; off, the body names the Account.
    #[hegel::test(test_cases = 300)]
    fn banners_hide_names_under_privacy_mode(tc: TestCase) {
        let privacy = tc.draw(gs::booleans());
        let user = tc.draw(gs::text().alphabet("abcdefghij").min_size(3).max_size(8));
        let label = format!("{user}@example.com");
        let window = tc.draw(gs::sampled_from(vec!["Weekly".to_owned(), format!("Scope of {label}")]));
        let pct = Percent::clamped(80.0).expect("finite");
        let kind = tc.draw(gs::sampled_from(vec![
            AlertKind::Threshold {
                window: window.clone(),
                threshold: pct,
                percent_used: pct,
            },
            AlertKind::WindowReset { window: window.clone() },
            AlertKind::LoginBroken,
            AlertKind::BurningFast { window: window.clone() },
            AlertKind::UseItOrLoseIt {
                window: window.clone(),
                percent_left: pct,
            },
        ]));
        let a = Alert {
            key: LedgerKey::Exact("k".into()),
            account_id: format!("claude:{label}"),
            provider: ProviderId::Claude,
            label: label.clone(),
            kind,
        };
        let (title, body) = banner(&a, privacy);
        let text = format!("{title} {body}");
        if privacy {
            assert!(!text.contains(&user), "{text}");
            assert!(!text.contains('@'), "{text}");
        } else {
            assert!(body.contains(&label), "{body}");
        }
    }

    // Requirement (Privacy Mode hides names in banners; review P1 privacy.rs:58): an Account renamed
    // to a one- or two-character, non-e-mail name ("Li") never appears in any banner body while
    // Privacy Mode is on; the body starts with the mask instead of the name, for every alert kind.
    #[hegel::test(test_cases = 300)]
    fn banners_hide_short_plain_names(tc: TestCase) {
        let label = tc.draw(gs::text().alphabet("ABCLiQZ").min_size(1).max_size(2));
        let pct = Percent::clamped(80.0).expect("finite");
        let window = "Weekly".to_owned();
        let kind = tc.draw(gs::sampled_from(vec![
            AlertKind::Threshold {
                window: window.clone(),
                threshold: pct,
                percent_used: pct,
            },
            AlertKind::WindowReset { window: window.clone() },
            AlertKind::LoginBroken,
            AlertKind::BurningFast { window: window.clone() },
            AlertKind::UseItOrLoseIt {
                window: window.clone(),
                percent_left: pct,
            },
        ]));
        let a = Alert {
            key: LedgerKey::Exact("k".into()),
            account_id: "openrouter:k1".into(),
            provider: ProviderId::Claude,
            label: label.clone(),
            kind,
        };
        let (_, body) = banner(&a, true);
        assert!(
            body.starts_with(&format!("{}:", headroom::privacy::MASK)),
            "{label:?} -> {body}"
        );
        assert!(!body.starts_with(&format!("{label}:")), "{label:?} -> {body}");
        let (_, off) = banner(&a, false);
        assert!(off.starts_with(&format!("{label}:")), "{off}");
    }
}

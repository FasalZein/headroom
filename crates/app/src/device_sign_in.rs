//! Amp, Muse Code and OpenCode Accounts signed in inside Headroom: tray menu Add account → <Provider>
//! runs the Provider's device-code sign-in (code in the popup and beside the tray icon), the token
//! record goes to the keychain and the Account to the state store. They are read like every other
//! signed-in Account (`headroom::signed_in::reads`).

use headroom::keychain::system_store;
use headroom_core::{AccountId, AccountKey, AccountRecord, AccountSource, ProviderId, SecretStore};
use headroom_providers::device_account::{SignInError, SignedIn};
use headroom_providers::device_code::{DeviceCode, SystemClock};
use headroom_providers::{AmpProvider, DirectTransport, MuseProvider};

use super::{Trigger, ctx, lock, opencode, start_round};

pub(crate) fn amp() -> AmpProvider {
    let provider = AmpProvider::new();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_AMP_BASE_URL") {
        Ok(url) => provider.with_base_url(url),
        Err(_) => provider,
    };
    provider
}

pub(crate) fn muse() -> MuseProvider {
    let provider = MuseProvider::new();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_MUSE_BASE_URL") {
        Ok(url) => provider.with_base_url(url),
        Err(_) => provider,
    };
    provider
}

/// Tray menu item ids, one per device-code Provider.
pub(crate) const ITEMS: [(&str, ProviderId); 3] = [
    ("add:amp", ProviderId::Amp),
    ("add:muse", ProviderId::Muse),
    ("add:opencode", ProviderId::OpenCode),
];

/// Runs the device-code sign-in of `provider` (Amp, Muse Code or OpenCode) off the UI thread.
pub(crate) fn sign_in(provider: ProviderId) {
    let app = ctx().app.clone();
    let name = provider.name();
    let set_tray_title = |title: &str| {
        if let Some((_, t)) = lock(&ctx().trays).first() {
            t.set_title(title);
        }
    };
    app.update(move |s, _| s.sign_in = crate::sign_in_line(format!("{name}: starting sign-in…")));
    app.open();
    std::thread::spawn(move || {
        let http = DirectTransport::new();
        let shown = app.clone();
        let mut show = |code: &DeviceCode| {
            let line = format!("{name}: enter {} at {}", code.user_code, code.verification_uri);
            let link = code.link().to_owned();
            eprintln!("headroom: {line}");
            set_tray_title(&code.user_code);
            shown.update(move |s, tx| {
                s.sign_in = crate::sign_in_line(line);
                if let Err(e) = tx.open_url(&link) {
                    eprintln!("headroom: cannot open {link}: {e}");
                }
            });
            shown.open();
        };
        let result: Result<SignedIn, SignInError> = match provider {
            ProviderId::Amp => amp().sign_in(&http, &SystemClock, &mut show),
            ProviderId::Muse => muse().sign_in(&http, &SystemClock, &mut show),
            _ => opencode().sign_in(&http, &SystemClock, &mut show),
        };
        set_tray_title("");
        let line = match result {
            Err(e) => format!("{e}. No Account was added."),
            Ok(signed) => match save(&signed) {
                Ok(id) => {
                    eprintln!("headroom: signed in {id}");
                    format!("{name}: added {}", signed.label)
                }
                Err(e) => format!("{name}: signed in, but not saved: {e}"),
            },
        };
        eprintln!("headroom: {line}");
        app.update(move |s, _| s.sign_in = crate::sign_in_line(line));
        app.open();
        start_round(Trigger::RefreshNow);
    });
}

/// Writes the token record to the keychain, then the Account to the state store.
fn save(signed: &SignedIn) -> Result<AccountId, String> {
    let account_id = signed
        .record
        .provider_account_id
        .as_deref()
        .ok_or("the sign-in returned no account id")?;
    let id = AccountId::new(format!("{}:{account_id}", signed.provider.key()));
    let key = AccountKey::for_account(&id).map_err(|e| e.to_string())?;
    system_store()
        .write(&key, &signed.record.encode())
        .map_err(|e| e.to_string())?;
    let guard = lock(&ctx().store);
    let store = guard.as_ref().ok_or("no state store")?;
    store
        .save_account(&AccountRecord {
            id: id.clone(),
            provider: signed.provider,
            source: AccountSource::SignedIn,
            label: signed.label.clone(),
            hidden: false,
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

//! Grok (xAI) Accounts signed in inside Headroom: tray menu Add account → Grok runs the auth.x.ai
//! device-code sign-in (code in the popup and beside the tray icon), the token record goes to the
//! keychain and the Account to the state store. Signed-in tokens are refreshed 60 s before expiry;
//! Detected Accounts (~/.grok/auth.json) never come here.

use headroom::keychain::system_store;
use headroom_core::{AccountId, AccountKey, AccountRecord, AccountSource, ProviderId, SecretStore};
use headroom_providers::device_code::SystemClock;
use headroom_providers::{DirectTransport, GrokProvider, grok};

use super::{Trigger, ctx, lock, start_round};

pub(crate) fn sign_in_grok() {
    let app = ctx().app.clone();
    let set_tray_title = |title: &str| {
        if let Some((_, t)) = lock(&ctx().trays).first() {
            t.set_title(title);
        }
    };
    app.update(|s, _| s.sign_in = crate::sign_in_line("Grok: starting sign-in…"));
    app.open();
    std::thread::spawn(move || {
        let http = DirectTransport::new();
        let shown = app.clone();
        let result = GrokProvider::from_env().sign_in(&http, &SystemClock, &mut |code| {
            let line = format!("Grok: enter {} at {}", code.user_code, code.verification_uri);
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
        });
        set_tray_title("");
        let line = match result {
            Err(e) => format!("{e}. No Account was added."),
            Ok(signed) => match save(&signed) {
                Ok(id) => {
                    eprintln!("headroom: signed in {id}");
                    format!("Grok: added {}", signed.label)
                }
                Err(e) => format!("Grok: signed in, but not saved: {e}"),
            },
        };
        eprintln!("headroom: {line}");
        app.update(move |s, _| s.sign_in = crate::sign_in_line(line));
        app.open();
        start_round(Trigger::RefreshNow);
    });
}

fn save(signed: &grok::SignedIn) -> Result<AccountId, String> {
    let account_id = signed
        .record
        .provider_account_id
        .as_deref()
        .ok_or("the sign-in returned no account id")?;
    let id = AccountId::new(format!("{}:{account_id}", ProviderId::Grok.key()));
    let key = AccountKey::for_account(&id).map_err(|e| e.to_string())?;
    system_store()
        .write(&key, &signed.record.encode())
        .map_err(|e| e.to_string())?;
    let guard = lock(&ctx().store);
    let store = guard.as_ref().ok_or("no state store")?;
    store
        .save_account(&AccountRecord {
            id: id.clone(),
            provider: ProviderId::Grok,
            source: AccountSource::SignedIn,
            label: signed.label.clone(),
            hidden: false,
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

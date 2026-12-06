//! Adding Accounts: the browser and device-code sign-in flows, the API-key sign-in, and the sign-in progress line.

use super::*;

/// Providers whose sign-in the tray menu starts; the popup's Sign in runs the same flow.
pub(super) const SIGN_IN: [ProviderId; 5] = [
    ProviderId::Claude,
    ProviderId::Codex,
    ProviderId::Cursor,
    ProviderId::Copilot,
    ProviderId::Grok,
];

pub(super) fn sign_in(p: ProviderId) {
    match p {
        ProviderId::Claude => add_claude_account(),
        ProviderId::Codex => add_codex_account(),
        ProviderId::Cursor => sign_in_cursor(),
        ProviderId::Copilot => sign_in_copilot(),
        ProviderId::Grok => grok_sign_in::sign_in_grok(),
        ProviderId::Devin => add_devin_account(),
        p if device_sign_in::ITEMS.iter().any(|(_, q)| *q == p) => device_sign_in::sign_in(p),
        other => eprintln!("headroom: {}: no in-app sign-in", other.name()),
    }
}

/// Tray menu Add account → Devin: browser sign-in off the UI thread, then a refresh.
pub(super) fn add_devin_account() {
    let app = ctx().app.clone();
    std::thread::spawn(move || {
        let sign_in = match headroom_providers::devin::BrowserSignIn::start() {
            Ok(s) => s,
            Err(e) => return eprintln!("headroom: Devin sign-in: {e}"),
        };
        #[cfg(feature = "test-endpoints")]
        let sign_in = match std::env::var("HEADROOM_DEVIN_TOKEN_URL") {
            Ok(url) => sign_in.with_token_url(url),
            Err(_) => sign_in,
        };
        let open = move |url: String| {
            app.update(move |_, tx| {
                if let Err(e) = tx.open_url(&url) {
                    eprintln!("headroom: cannot open the browser for sign-in: {e}");
                }
            })
        };
        let (http, secrets) = (DirectTransport::new(), system_store());
        let wait = Duration::from_secs(300);
        match headroom::devin::sign_in_devin(sign_in, &devin(), &http, &secrets, wait, open) {
            Ok(account) => {
                if let Some(store) = lock(&ctx().store).as_ref()
                    && let Err(e) = store.save_account(&account)
                {
                    eprintln!("headroom: Devin account not saved: {e}");
                }
                eprintln!("headroom: Devin account signed in: {}", account.id);
                start_round(Trigger::RefreshNow);
            }
            Err(e) => eprintln!("headroom: Devin sign-in failed: {e}"),
        }
    });
}

/// Opens `url` in the default browser.
pub(super) fn open_in_browser(url: &str) -> std::io::Result<()> {
    let mut cmd = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    cmd.arg(url).spawn().map(drop)
}

/// The Cursor (Grok Build) browser sign-in from the tray menu (until the Settings window lands):
/// opens cursor.com, polls every 2 seconds for up to 5 minutes, and stores the token record in the
/// OS keychain under the Account `cursor:<user id>`.
pub(super) fn sign_in_cursor() {
    std::thread::spawn(|| {
        let sign_in = match BrowserSignIn::start() {
            Ok(s) => s,
            Err(e) => return eprintln!("headroom: {e}"),
        };
        if let Err(e) = open_in_browser(&sign_in.login_url()) {
            return eprintln!("headroom: Cursor sign-in: cannot open the browser: {e}");
        }
        let http = DirectTransport::new();
        for _ in 0..150 {
            match sign_in.poll(&http) {
                PollOutcome::Pending => std::thread::sleep(std::time::Duration::from_secs(2)),
                PollOutcome::Failed(e) => return eprintln!("headroom: {e}"),
                PollOutcome::Complete(record) => {
                    let Some(user) = record.provider_account_id.clone() else {
                        return eprintln!("headroom: Cursor sign-in: no user id in the token");
                    };
                    let id = AccountId::new(format!("cursor:{user}"));
                    let result = headroom_core::AccountKey::for_account(&id)
                        .map_err(|e| e.to_string())
                        .and_then(|key| {
                            use headroom_core::SecretStore;
                            headroom::keychain::system_store()
                                .write(&key, &record.encode())
                                .map_err(|e| e.to_string())
                        });
                    let result = result.and_then(|()| match lock(&ctx().store).as_ref() {
                        Some(store) => store
                            .save_account(&AccountRecord {
                                id: id.clone(),
                                provider: ProviderId::Cursor,
                                source: AccountSource::SignedIn,
                                label: format!("{} {user}", ProviderId::Cursor.name()),
                                hidden: false,
                            })
                            .map_err(|e| e.to_string()),
                        None => Err("no state store".into()),
                    });
                    return match result {
                        Ok(()) => {
                            eprintln!("headroom: Cursor sign-in: Account {id} stored");
                            start_round(Trigger::RefreshNow);
                        }
                        Err(e) => eprintln!("headroom: Cursor sign-in: cannot store Account {id}: {e}"),
                    };
                }
            }
        }
        eprintln!("headroom: Cursor sign-in timed out after 5 minutes");
    });
}

/// Tray menu Add account → Claude: browser sign-in off the UI thread, then a refresh.
pub(super) fn add_claude_account() {
    let app = ctx().app.clone();
    std::thread::spawn(move || {
        let opener = app.clone();
        let result =
            headroom::signed_in::sign_in_claude(&claude(), &DirectTransport::new(), &system_store(), now(), |url| {
                opener.update(move |_, tx| {
                    if let Err(e) = tx.open_url(&url) {
                        eprintln!("headroom: cannot open the browser for sign-in: {e}");
                    }
                })
            });
        match result {
            Ok(account) => {
                if let Some(store) = lock(&ctx().store).as_ref()
                    && let Err(e) = store.save_account(&account)
                {
                    eprintln!("headroom: Claude account not saved: {e}");
                }
                eprintln!("headroom: Claude account signed in: {}", account.id);
                start_round(Trigger::RefreshNow);
            }
            Err(e) => eprintln!("headroom: Claude sign-in failed: {e}"),
        }
    });
}

/// Tray menu Add account → Codex: browser sign-in at auth.openai.com, or the device code in the
/// popup when port 1455 is taken; then the Account is saved and a refresh runs.
pub(super) fn add_codex_account() {
    struct Ui(AppHandle<Popup>);
    impl headroom::codex_signed_in::SignInUi for Ui {
        fn open(&mut self, url: &str) {
            let url = url.to_owned();
            self.0.update(move |_, tx| {
                if let Err(e) = tx.open_url(&url) {
                    eprintln!("headroom: cannot open the browser for sign-in: {e}");
                }
            });
        }
        fn device_code(&mut self, why: &str, code: &headroom_providers::device_code::DeviceCode) {
            let line = format!("Codex: enter {} at {}", code.user_code, code.verification_uri);
            eprintln!("headroom: Codex browser sign-in not available ({why}); {line}");
            let link = code.link().to_owned();
            self.0.update(move |s, tx| {
                s.sign_in = crate::sign_in_line(line);
                if let Err(e) = tx.open_url(&link) {
                    eprintln!("headroom: cannot open {link}: {e}");
                }
            });
            self.0.open();
        }
    }
    let app = ctx().app.clone();
    std::thread::spawn(move || {
        let endpoints = headroom::codex_signed_in::Endpoints::default();
        let mut ui = Ui(app.clone());
        let result = headroom::codex_signed_in::sign_in_codex(
            &endpoints,
            &DirectTransport::new(),
            &SystemClock,
            &system_store(),
            &mut ui,
        )
        .and_then(|account| {
            let guard = lock(&ctx().store);
            let store = guard.as_ref().ok_or("no state store")?;
            store.save_account(&account).map_err(|e| e.to_string())?;
            Ok(account)
        });
        let line = match result {
            Ok(account) => {
                eprintln!("headroom: Codex account signed in: {}", account.id);
                format!("Codex: added {}", account.label)
            }
            Err(e) => format!("Codex sign-in failed: {e}. No Account was added."),
        };
        eprintln!("headroom: {line}");
        app.update(move |s, _| s.sign_in = crate::sign_in_line(line));
        start_round(Trigger::RefreshNow);
    });
}

/// Tray menu → Add account → GitHub Copilot: a device-code sign-in on github.com. The code shows
/// in the popup and beside the tray icon, the browser opens the link, and once approved the token
/// goes to the keychain and the Account to the state store. An expired code adds nothing.
pub(super) fn sign_in_copilot() {
    let app = ctx().app.clone();
    let set_tray_title = show_in_tray;
    app.update(|s, _| s.sign_in = crate::sign_in_line("GitHub Copilot: starting sign-in…"));
    app.open();
    std::thread::spawn(move || {
        let host = GitHubHost::GitHub;
        let http = DirectTransport::new();
        let shown = app.clone();
        let title = set_tray_title;
        let result = CopilotProvider::from_env().sign_in(&host, &http, &SystemClock, &mut |code| {
            let line = format!("GitHub Copilot: enter {} at {}", code.user_code, code.verification_uri);
            let link = code.link().to_owned();
            eprintln!("headroom: {line}");
            title(&code.user_code);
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
            Ok(signed) => match save_signed_in(&signed) {
                Ok(id) => {
                    eprintln!("headroom: signed in {id}");
                    format!("GitHub Copilot: added {}", signed.label)
                }
                Err(e) => format!("GitHub Copilot: signed in, but not saved: {e}"),
            },
        };
        eprintln!("headroom: {line}");
        app.update(move |s, _| s.sign_in = crate::sign_in_line(line));
        app.open();
        start_round(Trigger::RefreshNow);
    });
}

/// Writes the token record to the keychain, then the Account to the state store.
pub(super) fn save_signed_in(signed: &copilot::SignedIn) -> Result<AccountId, String> {
    let account_id = signed
        .record
        .provider_account_id
        .as_deref()
        .ok_or("the sign-in returned no account id")?;
    let id = AccountId::new(format!("{}:{account_id}", ProviderId::Copilot.key()));
    let key = AccountKey::for_account(&id).map_err(|e| e.to_string())?;
    system_store()
        .write(&key, &signed.record.encode())
        .map_err(|e| e.to_string())?;
    let guard = lock(&ctx().store);
    let store = guard.as_ref().ok_or("no state store")?;
    store
        .save_account(&AccountRecord {
            id: id.clone(),
            provider: ProviderId::Copilot,
            source: AccountSource::SignedIn,
            label: signed.label.clone(),
            hidden: false,
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

/// Settings → Add account → an API-key Provider: reads usage once with the key, then keeps it in
/// the keychain and the Account in the state store (core `sign_in_with_api_key`).
pub(super) fn sign_in_api_key(p: ProviderId, key: headroom_core::Secret, target: Option<AccountId>) {
    std::thread::spawn(move || {
        let (openrouter, ollama, zai) = (
            openrouter(),
            headroom_providers::OllamaProvider::new(),
            headroom_providers::ZaiProvider::new(),
        );
        let provider: &dyn headroom_core::ApiKeyProvider = match p {
            ProviderId::OpenRouter => &openrouter,
            ProviderId::Ollama => &ollama,
            ProviderId::Zai => &zai,
            other => return eprintln!("headroom: {}: no API-key sign-in", other.name()),
        };
        // The read and the keychain write run without the store lock; only the add takes it.
        // Replace key…: a key that reads as another Account is refused before anything is written.
        let result = headroom_core::sign_in_with_api_key_for(
            provider,
            key,
            &DirectTransport::new(),
            &system_store(),
            now(),
            target.as_ref(),
            |account| match lock(&ctx().store).as_ref() {
                Some(store) => store.add_account_if_new(account),
                None => Err(headroom_core::StoreError::BadValue {
                    column: "store",
                    value: "no state store".into(),
                }),
            },
        )
        .map(|s| s.account.id.to_string())
        .map_err(|e| e.to_string());
        let line = match result {
            Ok(id) => format!("Added {id}"),
            Err(e) => e,
        };
        eprintln!("headroom: {line}");
        settings::refresh(Some(line));
        start_round(Trigger::RefreshNow);
    });
}

/// A sign-in's progress line (device code, waiting, done): the popup shows it, and so does the
/// Settings window's Add account sheet when it is open.
pub(super) fn sign_in_line(line: impl Into<String>) -> Option<String> {
    let line = line.into();
    settings::sign_in_status(line.clone());
    Some(line)
}

//! Codex / ChatGPT Accounts signed in inside Headroom (ticket #12): browser OAuth at
//! auth.openai.com with the device-code fallback (tray menu Add account → Codex, until the
//! Settings window exists), the token record in the OS keychain. Its refresh runs through headroom_core::token_refresh
//! (signed_in::reads), single flight per Account, because OpenAI rotates refresh tokens. Detected
//! Accounts (the Codex CLI's auth.json) never come here.

use std::time::Duration;

use headroom_core::{AccountId, AccountKey, AccountRecord, AccountSource, HttpTransport, ProviderId, SecretStore};
use headroom_providers::codex_sign_in::{self, DeviceEndpoints};
use headroom_providers::device_code::{Clock, DeviceCode};
use headroom_providers::oauth::{OAuthClient, PendingSignIn};

/// How the user is told to sign in again after a broken login.
pub const RELOGIN: &str = "sign in again with Add account → Codex";
/// How long the browser flow waits for the redirect.
const BROWSER_WAIT: Duration = Duration::from_secs(300);

/// Where the sign-in talks to; `Endpoints::default()` is auth.openai.com.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub client: OAuthClient,
    pub device: DeviceEndpoints,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            client: codex_sign_in::codex_client(),
            device: DeviceEndpoints::default(),
        }
    }
}

/// What the user sees during a sign-in.
pub trait SignInUi {
    /// The browser flow started: open this authorize URL.
    fn open(&mut self, url: &str);
    /// The browser flow is not available (`why`); the device-code flow shows this code.
    fn device_code(&mut self, why: &str, code: &DeviceCode);
}

/// Runs one Codex sign-in: the browser flow when the loopback port can be bound, else the device
/// code flow. Stores the token record in `secrets` under the Account `codex:<chatgpt account id>`
/// and returns the Account for the caller to save in the state store.
pub fn sign_in_codex(
    endpoints: &Endpoints,
    http: &dyn HttpTransport,
    clock: &dyn Clock,
    secrets: &dyn SecretStore,
    ui: &mut dyn SignInUi,
) -> Result<AccountRecord, String> {
    let record = match PendingSignIn::start(endpoints.client.clone()) {
        Ok(pending) => {
            ui.open(&pending.authorize_url());
            let code = pending.wait_for_code(BROWSER_WAIT)?;
            pending.exchange(&code, http, clock.now())?
        }
        Err(why) => codex_sign_in::device_sign_in(http, clock, &endpoints.client, &endpoints.device, &mut |code| {
            ui.device_code(&why, code)
        })?,
    };
    let login = codex_sign_in::identify(record)?;
    let account = AccountRecord {
        id: AccountId::new(format!("{}:{}", ProviderId::Codex.key(), login.account_id)),
        provider: ProviderId::Codex,
        source: AccountSource::SignedIn,
        label: login.label,
        hidden: false,
    };
    let entry = AccountKey::for_account(&account.id).map_err(|e| e.to_string())?;
    secrets
        .write(&entry, &login.record.encode())
        .map_err(|e| e.to_string())?;
    Ok(account)
}

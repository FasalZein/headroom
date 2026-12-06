//! Headroom: a tray app showing each Account's Usage Windows.
//!
//! Tray items show the tightest Usage Window as text (Pinned providers or Tightest limit mode, from
//! the state store's settings); clicking one opens a borderless popup under it (Linux, where
//! `Tray::rect()` is None: the top-right screen corner). The refresh scheduler (core
//! `refresh`) reads every Account at launch, every refresh interval (Rune poll wake-ups), on popup
//! open and on Refresh now; requests run off the UI thread.

// Windows release builds are GUI-subsystem: no console window opens behind the tray app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod grok_sign_in;
mod notices;
mod place;
mod view;

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use headroom::hairline;
use headroom::keychain::{BUNDLE_ID, system_store};
use headroom_core::refresh::{self, Built, Engine, Trigger};
use headroom_core::{
    AccountId, AccountKey, AccountRecord, AccountSnapshot, AccountSource, AccountStatus, ApiKeyProvider,
    DetectedAccount, Pinned, Provider, ProviderId, SecretStore, Snapshot, Store, TokenRecord, TrayMode, UnixTime,
};
use headroom_providers::copilot::{self, GitHubHost};
use headroom_providers::cursor::{BrowserSignIn, PollOutcome};
use headroom_providers::device_code::SystemClock;
use headroom_providers::{
    ClaudeProvider, CodexProvider, CopilotProvider, CursorProvider, DevinProvider, DirectTransport, GrokProvider,
    OllamaProvider, OpenCodeProvider, OpenRouterProvider, ZaiProvider,
};
use rune::{
    Align, App, AppHandle, AppSpec, Cx, DisplayTarget, El, OverlayPlacement, ResizeAnchor, ScreenEdge, Tray, TrayEvent,
    TrayIcon, TrayItem, TraySpec, Tx, WindowOptions,
};

const POPUP_WIDTH: f32 = 360.0;
/// The popup's height in points before its content is laid out (the AppSpec size).
const POPUP_HEIGHT: f32 = 200.0;
/// Every Provider module this build has, in the order they were added to Headroom.
const PROVIDERS: [ProviderId; 9] = [
    ProviderId::Codex,
    ProviderId::Claude,
    ProviderId::Cursor,
    ProviderId::Copilot,
    ProviderId::Ollama,
    ProviderId::OpenRouter,
    ProviderId::Zai,
    ProviderId::Grok,
    ProviderId::Devin,
];

struct Popup {
    /// The last Snapshot: loaded from the state store at launch, replaced by each read.
    snapshot: Option<Snapshot>,
    /// Refresh rounds running; the Snapshot shown is the previous one while any runs.
    reading: u32,
    /// Accounts the user hid (state store); left out of the popup and the tray text.
    hidden: Vec<AccountId>,
    /// The state of a running or finished in-app sign-in, shown at the top of the popup.
    sign_in: Option<String>,
    /// Accounts backing off after HTTP 429, with the time of their next read.
    retry_at: Vec<(String, UnixTime)>,
    /// The next scheduled refresh; None until the first poll, which reads at launch.
    next_due: Option<Instant>,
    /// The refresh interval from settings.
    interval: Duration,
    /// Each Account's last successful reading, shown dimmed while its reads fail.
    last_ok: Vec<view::LastOk>,
    /// The Account a clicked notification is about: listed first in its Provider.
    focus: Option<String>,
}

/// What the tray item shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrayTarget {
    /// The tightest Usage Window across this Provider's shown Accounts.
    Provider(ProviderId),
    /// The tightest Usage Window across every shown Account.
    Tightest,
}

/// Shared by the tray callbacks, the poll hook and the refresh threads; set once in main.
struct Ctx {
    app: AppHandle<Popup>,
    store: Mutex<Option<Store>>,
    engine: Mutex<Engine>,
    trays: Mutex<Vec<(TrayTarget, Tray)>>,
    /// The generation of the last published Snapshot: an older round never replaces it.
    published: Mutex<u64>,
    /// The notification rules' memory of the last readings (core `notify`).
    notifier: Mutex<headroom_core::notify::Notifier>,
}

static CTX: OnceLock<Ctx> = OnceLock::new();

/// What the state store held at launch, for `AppSpec::init` (a plain fn).
static AT_LAUNCH: OnceLock<(Option<Snapshot>, Vec<AccountId>, Duration)> = OnceLock::new();

fn ctx() -> &'static Ctx {
    CTX.get()
        .unwrap_or_else(|| unreachable!("CTX is set in main before the app runs"))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn init() -> Popup {
    let (snapshot, hidden, interval) = AT_LAUNCH
        .get()
        .cloned()
        .unwrap_or_else(|| (None, Vec::new(), Duration::from_secs(300)));
    let mut last_ok = Vec::new();
    if let Some(s) = &snapshot {
        view::remember_ok(&mut last_ok, s);
    }
    Popup {
        last_ok,
        snapshot,
        reading: 0,
        hidden,
        sign_in: None,
        retry_at: Vec::new(),
        next_due: None,
        interval,
        focus: None,
    }
}

/// The scheduler's timer: a Rune poll wake-up per refresh interval, no timer thread.
fn poll(s: &mut Popup, _: f64, tx: &mut Tx) -> bool {
    let now = Instant::now();
    let due = match s.next_due {
        None => true,
        Some(at) => now >= at,
    };
    let next = if due {
        start_round(Trigger::Scheduled);
        now + s.interval
    } else {
        s.next_due.unwrap_or(now + s.interval)
    };
    s.next_due = Some(next);
    tx.wake_after(next.saturating_duration_since(now));
    false
}

/// Opens the state store in the OS app data directory (RUNE_DIRS_ROOT moves it, for tests).
fn open_store() -> Option<Store> {
    let Some(dirs) = rune::dirs::AppDirs::new(BUNDLE_ID) else {
        eprintln!("headroom: no app data directory; state is not kept");
        return None;
    };
    let path = dirs.data().join("state.sqlite3");
    match Store::open(&path) {
        Ok(store) => {
            eprintln!("headroom: state store {}", path.display());
            Some(store)
        }
        Err(e) => {
            eprintln!("headroom: {e} ({}); state is not kept", path.display());
            None
        }
    }
}

fn hidden_ids(store: &Store) -> Vec<AccountId> {
    match store.accounts() {
        Ok(accounts) => accounts.into_iter().filter(|a| a.hidden).map(|a| a.id).collect(),
        Err(e) => {
            eprintln!("headroom: {e}");
            Vec::new()
        }
    }
}

fn now() -> UnixTime {
    UnixTime(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    )
}

fn view(s: &Popup, cx: &mut Cx<Popup>) -> El {
    let (dark, vibrancy) = appearance(cx.system_dark());
    let shown = s.snapshot.as_ref().map(|snap| {
        let shown = view::without_hidden(snap, &s.hidden);
        match &s.focus {
            Some(id) => view::focused_first(shown, id),
            None => shown,
        }
    });
    let retry_at = |id: &str| s.retry_at.iter().find(|(a, _)| a == id).map(|(_, t)| *t);
    let model = view::model(&view::Input {
        snapshot: shown.as_ref(),
        last_ok: &s.last_ok,
        retry_at: &retry_at,
        reading: s.reading > 0,
        interval_secs: s.interval.as_secs(),
        order: &PROVIDERS,
        now: now(),
    });
    let actions = view::Actions {
        refresh: || start_round(Trigger::RefreshNow),
        // The Dashboard (#24) and Settings windows are separate tickets; until they land the
        // buttons close the popup and say so in the log.
        dashboard: || eprintln!("headroom: Dashboard requested; the Dashboard window is not built yet"),
        settings: || eprintln!("headroom: Settings requested; the Settings window is not built yet"),
    };
    view::popup::<Popup>(
        &model,
        s.sign_in.as_deref(),
        &hairline::Ink::of(dark),
        vibrancy,
        &actions,
    )
}

/// Light or dark, and whether the popup sits over macOS vibrancy. Test-endpoint builds take
/// HEADROOM_APPEARANCE=light|dark (opaque, for screenshots of both modes on one machine).
fn appearance(system_dark: bool) -> (bool, bool) {
    #[cfg(feature = "test-endpoints")]
    match std::env::var("HEADROOM_APPEARANCE").as_deref() {
        Ok("dark") => return (true, false),
        Ok("light") => return (false, false),
        _ => {}
    }
    (system_dark, cfg!(target_os = "macos"))
}

fn codex() -> CodexProvider {
    let provider = CodexProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_CODEX_BASE_URL") {
        Ok(url) => provider.with_base_url(url),
        Err(_) => provider,
    };
    provider
}

fn cursor() -> CursorProvider {
    let provider = CursorProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_CURSOR_BASE_URL") {
        Ok(url) => provider.with_base_urls(url.clone(), url),
        Err(_) => provider,
    };
    provider
}

fn openrouter() -> OpenRouterProvider {
    let provider = OpenRouterProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_OPENROUTER_BASE_URL") {
        Ok(url) => provider.with_base_url(url),
        Err(_) => provider,
    };
    provider
}

fn grok() -> GrokProvider {
    let provider = GrokProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_GROK_BILLING_URL") {
        Ok(url) => provider.with_billing_url(url),
        Err(_) => provider,
    };
    provider
}

fn opencode() -> OpenCodeProvider {
    let provider = OpenCodeProvider::new();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_OPENCODE_BASE_URL") {
        Ok(url) => provider.with_base_url(url),
        Err(_) => provider,
    };
    provider
}

fn claude() -> ClaudeProvider {
    let provider = ClaudeProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_CLAUDE_BASE_URL") {
        Ok(url) => provider.with_base_url(url),
        Err(_) => provider,
    };
    provider
}

fn devin() -> DevinProvider {
    let provider = DevinProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_DEVIN_BASE_URL") {
        Ok(url) => provider.with_server(url),
        Err(_) => provider,
    };
    provider
}

/// Tray menu Add account → Devin: browser sign-in off the UI thread, then a refresh.
fn add_devin_account() {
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
fn open_in_browser(url: &str) -> std::io::Result<()> {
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
fn sign_in_cursor() {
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
                    return match result {
                        Ok(()) => eprintln!("headroom: Cursor sign-in: Account {id} stored in the keychain"),
                        Err(e) => eprintln!("headroom: Cursor sign-in: cannot store Account {id}: {e}"),
                    };
                }
            }
        }
        eprintln!("headroom: Cursor sign-in timed out after 5 minutes");
    });
}

/// Tray menu Add account → Claude: browser sign-in off the UI thread, then a refresh.
fn add_claude_account() {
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
fn add_codex_account() {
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
                s.sign_in = Some(line);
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
        app.update(move |s, _| s.sign_in = Some(line));
        start_round(Trigger::RefreshNow);
    });
}

/// The Usage Feed file in the OS app data directory (docs/usage-feed.md). `RUNE_DIRS_ROOT` moves
/// it, for isolated runs.
fn feed_path() -> Option<std::path::PathBuf> {
    rune::dirs::AppDirs::new(BUNDLE_ID).map(|d| headroom_feed::path_in(d.data()))
}

/// Writes the Usage Feed for `snapshot`; a failure is logged and the popup keeps working.
fn write_feed(snapshot: &Snapshot) {
    let Some(path) = feed_path() else {
        eprintln!("headroom: usage feed not written: no home folder to put the app data directory in");
        return;
    };
    let result = headroom_feed::Feed::from_snapshot(snapshot, now())
        .map_err(|e| e.to_string())
        .and_then(|feed| headroom_feed::write(&path, &feed).map_err(|e| e.to_string()));
    match result {
        Ok(()) => eprintln!("headroom: usage feed written to {}", path.display()),
        Err(e) => eprintln!("headroom: usage feed not written: {e}"),
    }
}

/// Starts one refresh round off the UI thread. Each Account's lifecycle decides whether it is
/// read: a second round joins a read already in flight instead of sending another.
fn start_round(trigger: Trigger) {
    let c = ctx();
    eprintln!("headroom: refresh ({trigger:?})");
    c.app.update(|s, _| s.reading += 1);
    std::thread::spawn(move || {
        let codex = codex();
        let cursor = cursor();
        let copilot = CopilotProvider::from_env();
        let openrouter = openrouter();
        let claude = claude();
        let grok = grok();
        let opencode = opencode();
        let devin = devin();
        let providers: [&dyn Provider; 8] = [
            &codex,
            &cursor,
            &copilot,
            &openrouter,
            &claude,
            &grok,
            &opencode,
            &devin,
        ];
        let http = DirectTransport::new();
        let mut built = refresh::round(&c.engine, &providers, &http, trigger, &now);
        let signed_in = lock(&c.store).as_ref().map(signed_in_accounts).unwrap_or_default();
        read_signed_in(&mut built.snapshot, &signed_in, &http, trigger);
        // Claude in-app sign-ins (token refresh included) are read on every round, outside the
        // refresh lifecycle: follow-up for the scheduler.
        let claude_signed =
            headroom::signed_in::read_claude_accounts(&signed_in, &claude, &http, &system_store(), now());
        // The same Account through two Account Sources shows once, the in-app sign-in first.
        built
            .snapshot
            .accounts
            .retain(|a| !claude_signed.iter().any(|s| s.id == a.id));
        built.snapshot.accounts.extend(claude_signed);
        publish(built);
    });
}

/// Hands a round's Snapshot to the Usage Feed, the state store, the tray text and the popup,
/// unless a newer round already published.
fn publish(built: Built) {
    let c = ctx();
    let mut published = lock(&c.published);
    if built.generation <= *published {
        c.app.update(|s, _| s.reading = s.reading.saturating_sub(1));
        return;
    }
    *published = built.generation;
    let snapshot = built.snapshot;
    for a in &snapshot.accounts {
        eprintln!(
            "headroom: {} account {}: {}",
            a.provider.name(),
            a.id,
            status_word(&a.status)
        );
    }
    write_feed(&snapshot);
    let mut hidden = Vec::new();
    if let Some(store) = lock(&c.store).as_ref() {
        match store.record_read(&snapshot) {
            Ok(()) => eprintln!("headroom: stored Snapshot taken at {}", snapshot.taken_at.0),
            Err(e) => eprintln!("headroom: {e}"),
        }
        hidden = hidden_ids(store);
        notices::after_read(&c.notifier, store, &view::without_hidden(&snapshot, &hidden));
    }
    let retry_at: Vec<(String, UnixTime)> = {
        let engine = lock(&c.engine);
        snapshot
            .accounts
            .iter()
            .filter_map(|a| engine.retry_at(&a.id).map(|t| (a.id.clone(), t)))
            .collect()
    };
    let shown = view::without_hidden(&snapshot, &hidden);
    for (target, tray) in lock(&c.trays).iter() {
        let title = tray_title(*target, &shown, now());
        eprintln!("headroom: tray {target:?} title {title}");
        tray.set_title(title);
    }
    c.app.update(move |s, _| {
        view::remember_ok(&mut s.last_ok, &snapshot);
        s.snapshot = Some(snapshot);
        s.reading = s.reading.saturating_sub(1);
        s.hidden = hidden;
        s.retry_at = retry_at;
    });
}

/// The tray text for one item: the tightest Usage Window's percent used among the shown Accounts
/// it covers.
fn tray_title(target: TrayTarget, shown: &Snapshot, now: UnixTime) -> String {
    let accounts = shown.accounts.iter().filter(|a| match target {
        TrayTarget::Provider(p) => a.provider == p,
        TrayTarget::Tightest => true,
    });
    refresh::tray_text(refresh::tightest(accounts, now).map(|(_, w)| w))
}

/// Accounts signed in inside Headroom, from the state store.
fn signed_in_accounts(store: &Store) -> Vec<AccountRecord> {
    match store.accounts() {
        Ok(accounts) => accounts
            .into_iter()
            .filter(|a| a.source == AccountSource::SignedIn)
            .collect(),
        Err(e) => {
            eprintln!("headroom: {e}");
            Vec::new()
        }
    }
}

/// Reads each Account signed in inside Headroom with its keychain token, and puts it in the
/// Snapshot in place of a Detected Account with the same id (the in-app sign-in wins, spec).
/// Each read goes through the same refresh lifecycle as Detected Accounts (one read in flight,
/// backoff, login broken); a skipped Account keeps its latest reading.
fn read_signed_in(snapshot: &mut Snapshot, accounts: &[AccountRecord], http: &DirectTransport, trigger: Trigger) {
    let engine = &ctx().engine;
    for account in accounts {
        let id = account.id.as_str();
        let status = match account.provider {
            ProviderId::Codex
            | ProviderId::Copilot
            | ProviderId::Ollama
            | ProviderId::OpenRouter
            | ProviderId::Zai
            | ProviderId::Grok
            | ProviderId::Devin => {
                let record = match account.provider {
                    // Codex in-app sign-ins refresh their token (ticket #12).
                    ProviderId::Codex => headroom::codex_signed_in::current_record(
                        &account.id,
                        &headroom_providers::codex_sign_in::codex_client(),
                        http,
                        &system_store(),
                        now(),
                    )
                    .map_err(|e| format!("{e}; {}", headroom::codex_signed_in::RELOGIN)),
                    ProviderId::Grok => {
                        keychain_record(&account.id).and_then(|r| grok_sign_in::fresh_record(&account.id, r, http))
                    }
                    _ => keychain_record(&account.id),
                };
                match record {
                    Ok(record) => {
                        let login = DetectedAccount {
                            provider: account.provider,
                            label: account.label.clone(),
                            provider_account_id: record.provider_account_id.clone(),
                            source: format!("keychain:{BUNDLE_ID}/{}", account.id).into(),
                            access_token: record.access_token,
                            expires_at: record.expires_at,
                        };
                        let due = refresh::Event::Due {
                            trigger,
                            now: now(),
                            login: refresh::LoginFingerprint::of(&login),
                        };
                        if !lock(engine).apply(id, due) {
                            match lock(engine).latest(id) {
                                Some(a) => a.status.clone(),
                                None => continue,
                            }
                        } else {
                            let result = match account.provider {
                                ProviderId::Codex => {
                                    codex().read_with(&login, http, now(), headroom::codex_signed_in::RELOGIN)
                                }
                                ProviderId::Copilot => copilot::read_usage(&login, http, now()),
                                ProviderId::Grok => grok().read_usage(&login, http, now()),
                                ProviderId::Devin => devin().read_usage(&login, http, now()),
                                other => {
                                    let provider: Box<dyn ApiKeyProvider> = match other {
                                        ProviderId::Ollama => Box::new(OllamaProvider::new()),
                                        ProviderId::OpenRouter => Box::new(OpenRouterProvider::with_env_key(None)),
                                        _ => Box::new(ZaiProvider::new()),
                                    };
                                    provider
                                        .read_with_key(&login.access_token, http, now())
                                        .map(|r| r.report)
                                }
                            };
                            let outcome = refresh::Outcome::of(&result);
                            lock(engine).apply(id, refresh::Event::Finished { outcome, now: now() });
                            match result {
                                Ok(report) => AccountStatus::Ok(report),
                                Err(e) => AccountStatus::Failed(e),
                            }
                        }
                    }
                    Err(reason) => AccountStatus::Failed(headroom_core::ProviderError::LoginBroken {
                        provider: account.provider,
                        reason,
                    }),
                }
            }
            // Read by headroom::signed_in::read_claude_accounts (token refresh included).
            ProviderId::Claude => continue,
            other => {
                eprintln!(
                    "headroom: {}: no in-app sign-in reader yet; {} skipped",
                    other.name(),
                    account.id
                );
                continue;
            }
        };
        let a = AccountSnapshot {
            id: id.to_owned(),
            provider: account.provider,
            source: AccountSource::SignedIn,
            label: account.label.clone(),
            status,
        };
        lock(engine).record(a.clone());
        snapshot.put_signed_in(a);
    }
}

fn keychain_record(id: &AccountId) -> Result<TokenRecord, String> {
    let key = AccountKey::for_account(id).map_err(|e| e.to_string())?;
    let stored = system_store()
        .read(&key)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no keychain entry for {id}; sign in again"))?;
    TokenRecord::decode(&stored).map_err(|e| e.to_string())
}

/// Tray menu → Add account → GitHub Copilot: a device-code sign-in on github.com. The code shows
/// in the popup and beside the tray icon, the browser opens the link, and once approved the token
/// goes to the keychain and the Account to the state store. An expired code adds nothing.
fn sign_in_copilot() {
    let app = ctx().app.clone();
    let set_tray_title = |title: &str| {
        if let Some((_, t)) = lock(&ctx().trays).first() {
            t.set_title(title);
        }
    };
    app.update(|s, _| s.sign_in = Some("GitHub Copilot: starting sign-in…".into()));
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
                s.sign_in = Some(line);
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
        app.update(move |s, _| s.sign_in = Some(line));
        app.open();
        start_round(Trigger::RefreshNow);
    });
}

/// Writes the token record to the keychain, then the Account to the state store.
fn save_signed_in(signed: &copilot::SignedIn) -> Result<AccountId, String> {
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

fn status_word(status: &headroom_core::AccountStatus) -> String {
    match status {
        headroom_core::AccountStatus::Ok(r) => format!(
            "ok, {} Usage Windows ({})",
            r.windows.len(),
            r.windows
                .iter()
                .map(|w| format!("{} {}%", w.id, w.percent_used.value()))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        headroom_core::AccountStatus::Failed(e) => format!("{e}"),
        headroom_core::AccountStatus::Unreadable(e) => format!("{e}"),
    }
}

fn open_popup(app: &AppHandle<Popup>, rect: Option<[i32; 4]>, scale: f32) {
    match rect {
        Some(rect) => {
            let icon = place::Rect::from_xywh(rect);
            let displays: Vec<(place::Rect, f32)> = rune::displays()
                .iter()
                .map(|d| {
                    let r = place::Rect {
                        x: d.position.0,
                        y: d.position.1,
                        w: i32::try_from(d.size.0).unwrap_or(i32::MAX),
                        h: i32::try_from(d.size.1).unwrap_or(i32::MAX),
                    };
                    (r, d.scale as f32)
                })
                .collect();
            let bounds: Vec<place::Rect> = displays.iter().map(|(r, _)| *r).collect();
            let px = |points: f32, scale: f32| (points * scale).round() as i32;
            match place::display_of(icon, &bounds) {
                Some(display) => {
                    let scale = displays.iter().find(|(r, _)| *r == display).map_or(scale, |(_, s)| *s);
                    let p = place::near_icon(
                        icon,
                        display,
                        (px(POPUP_WIDTH, scale), px(POPUP_HEIGHT, scale)),
                        px(4.0, scale),
                    );
                    // Content-fit resizes keep the edge next to the icon fixed.
                    let anchor = match p.side {
                        place::Side::Below => ResizeAnchor::Top,
                        place::Side::Above => ResizeAnchor::Bottom,
                    };
                    app.update(move |_, tx| tx.set_resize_anchor(anchor));
                    eprintln!("headroom: popup {:?} of the tray icon on display {display:?}", p.side);
                    app.set_position(p.origin);
                }
                None => {
                    eprintln!(
                        "headroom: no display holds the tray icon ({} displays known)",
                        bounds.len()
                    );
                    app.set_position(place::below_icon(icon, px(POPUP_WIDTH, scale), px(4.0, scale)));
                }
            }
        }
        None => app.place(
            DisplayTarget::Primary,
            OverlayPlacement::Edge {
                edge: ScreenEdge::Top,
                margin: 8.0,
                align: Align::End,
                inset: 8.0,
            },
        ),
    }
    eprintln!("headroom: popup opened, tray rect {rect:?}");
    app.open();
    start_round(Trigger::PopupOpen);
}

/// Placeholder art: a 44×44 ring, a macOS template image.
fn tray_icon() -> TrayIcon {
    const SIZE: u32 = 44;
    let c = (SIZE as f32 - 1.0) * 0.5;
    let mut px = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            let a = ((2.0 - (d - 14.0).abs()).clamp(0.0, 1.0) * 255.0).round() as u8;
            let i = ((y * SIZE + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[0, 0, 0, a]);
        }
    }
    TrayIcon::rgba(SIZE, SIZE, px).template(true)
}

fn main() {
    // Self-check for release builds: prints the version and exits before any window or tray exists,
    // so CI can run it from inside Headroom.app.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("headroom {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let store = open_store();
    let settings = match &store {
        Some(s) => s.settings().unwrap_or_else(|e| {
            eprintln!("headroom: {e}; using default settings");
            headroom_core::Settings::default()
        }),
        None => headroom_core::Settings::default(),
    };
    let last = store.as_ref().and_then(|s| {
        s.last_snapshot().unwrap_or_else(|e| {
            eprintln!("headroom: {e}");
            None
        })
    });
    if let Some(snap) = &last {
        eprintln!("headroom: loaded last Snapshot taken at {}", snap.taken_at.0);
    }
    let hidden = store.as_ref().map(hidden_ids).unwrap_or_default();
    let targets = tray_targets(&settings, store.as_ref());
    let interval = Duration::from_secs(u64::from(settings.refresh_interval.secs()));
    eprintln!(
        "headroom: refresh every {}s, tray mode {:?}, items {targets:?}",
        interval.as_secs(),
        settings.tray_mode
    );
    let engine = Engine::new(last.as_ref());
    let notifier = headroom_core::notify::Notifier::new(last.as_ref());
    AT_LAUNCH
        .set((last, hidden, interval))
        .unwrap_or_else(|_| unreachable!("AT_LAUNCH is set once, in main"));
    let scale = rune::primary_display_scale().unwrap_or(1.0);
    let options = if cfg!(target_os = "macos") {
        WindowOptions::launcher_panel()
    } else {
        WindowOptions {
            visible: false,
            borderless: true,
            resizable: false,
            ..Default::default()
        }
        .into()
    };
    let spec = AppSpec::<Popup> {
        scenes: &[("empty", |s| {
            s.snapshot = Some(Snapshot {
                taken_at: UnixTime(0),
                accounts: Vec::new(),
            })
        })],
        poll: Some(poll),
        ..AppSpec::new("Headroom", (POPUP_WIDTH, 200.0), init, view)
    };
    let app = App::new(spec)
        .app_id(BUNDLE_ID)
        .windowless()
        .keep_running()
        .accessory()
        .fit_content_height()
        .configured_options(options)
        .on_focus(|_, focused, tx| {
            if !focused {
                tx.close_window();
            }
        });
    if CTX
        .set(Ctx {
            app: app.handle(),
            store: Mutex::new(store),
            engine: Mutex::new(engine),
            trays: Mutex::new(Vec::new()),
            published: Mutex::new(0),
            notifier: Mutex::new(notifier),
        })
        .is_err()
    {
        unreachable!("CTX is set once, in main");
    }
    for (i, target) in targets.into_iter().enumerate() {
        let id = match target {
            TrayTarget::Provider(p) => format!("{BUNDLE_ID}.{}", p.key()),
            TrayTarget::Tightest => format!("{BUNDLE_ID}.tightest"),
        };
        let spec = TraySpec::new(id, "Headroom", tray_icon())
            .tooltip(match target {
                TrayTarget::Provider(p) => format!("Headroom · {}", p.name()),
                TrayTarget::Tightest => "Headroom · tightest limit".into(),
            })
            .menu(vec![
                TrayItem::action("open", "Open Headroom"),
                TrayItem::action("refresh", "Refresh now"),
                TrayItem::Separator,
                TrayItem::action("add-claude", "Add account: Claude"),
                TrayItem::action("add:codex", "Add account: Codex"),
                TrayItem::action("signin-cursor", "Add account: Grok Build (Cursor)"),
                TrayItem::action("add:copilot", "Add account: GitHub Copilot"),
                TrayItem::action("add:grok", "Add account: Grok"),
                TrayItem::action("add:devin", "Add account: Devin"),
                TrayItem::Separator,
                TrayItem::action("quit", "Quit"),
            ]);
        let tray = Tray::new(spec, move |event| {
            let c = ctx();
            match event {
                TrayEvent::Menu(id) if id == "quit" => c.app.quit(),
                TrayEvent::Menu(id) if id == "refresh" => start_round(Trigger::RefreshNow),
                TrayEvent::Menu(id) if id == "signin-cursor" => sign_in_cursor(),
                TrayEvent::Menu(id) if id == "add:copilot" => sign_in_copilot(),
                TrayEvent::Menu(id) if id == "add:grok" => grok_sign_in::sign_in_grok(),
                TrayEvent::Menu(id) if id == "add-claude" => add_claude_account(),
                TrayEvent::Menu(id) if id == "add:codex" => add_codex_account(),
                TrayEvent::Menu(id) if id == "add:devin" => add_devin_account(),
                TrayEvent::Activate { .. } | TrayEvent::Menu(_) => {
                    let rect = lock(&c.trays).get(i).and_then(|(_, t)| t.rect());
                    open_popup(&c.app, rect, scale);
                }
                _ => {}
            }
        });
        match tray {
            Ok(tray) => {
                eprintln!("headroom: tray item {target:?} shown, rect {:?}", tray.rect());
                // Until the first read: no fresh reading (docs/design.md, First fetch).
                tray.set_title("–");
                lock(&ctx().trays).push((target, tray));
            }
            Err(e) => eprintln!("headroom: tray unavailable: {e}"),
        }
    }
    notices::install(move |id| {
        let c = ctx();
        c.app.update(move |s, _| s.focus = Some(id));
        let rect = lock(&c.trays).first().and_then(|(_, t)| t.rect());
        open_popup(&c.app, rect, scale);
    });
    // The first poll reads at launch, so the Usage Feed exists before the popup first opens.
    app.handle().wake();
    app.run();
    lock(&ctx().trays).clear();
}

/// The tray items for the settings: one per pinned Provider (the first 2 Providers added unless
/// chosen), or one Tightest limit item.
fn tray_targets(settings: &headroom_core::Settings, store: Option<&Store>) -> Vec<TrayTarget> {
    match settings.tray_mode {
        TrayMode::TightestLimit => vec![TrayTarget::Tightest],
        TrayMode::PinnedProviders => {
            let pinned: Vec<ProviderId> = match &settings.pinned {
                Pinned::Chosen(p) => p.providers().to_vec(),
                Pinned::FirstAdded => {
                    let added = store
                        .map(|s| {
                            s.providers_in_added_order().unwrap_or_else(|e| {
                                eprintln!("headroom: {e}");
                                Vec::new()
                            })
                        })
                        .unwrap_or_default();
                    // Before any Account is stored, every Provider module stands in, in order.
                    let source = if added.is_empty() { PROVIDERS.to_vec() } else { added };
                    source.into_iter().take(2).collect()
                }
            };
            pinned.into_iter().map(TrayTarget::Provider).collect()
        }
    }
}

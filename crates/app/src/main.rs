//! Headroom: a tray app showing each Account's Usage Windows.
//!
//! Tray items show the tightest Usage Window as text (Pinned providers or Tightest limit mode, from
//! the state store's settings); clicking one opens a borderless popup under it (Linux, where
//! `Tray::rect()` is None: the top-right screen corner). The refresh scheduler (core
//! `refresh`) reads every Account at launch, every refresh interval (Rune poll wake-ups), on popup
//! open and on Refresh now; requests run off the UI thread.

// Windows release builds are GUI-subsystem: no console window opens behind the tray app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod dashboard;
mod device_sign_in;
mod grok_sign_in;
mod notices;
mod place;
mod reset_spend;
mod settings;
mod ui_thread;
mod view;

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use headroom::hairline;
use headroom::keychain::{BUNDLE_ID, system_store};
use headroom_core::refresh::{self, Built, Engine, Trigger};
use headroom_core::{
    AccountId, AccountKey, AccountRecord, AccountSource, Provider, ProviderId, SecretStore, Snapshot, Store, TrayMode,
    UnixTime,
};
use headroom_providers::copilot::{self, GitHubHost};
use headroom_providers::cursor::{BrowserSignIn, PollOutcome};
use headroom_providers::device_code::SystemClock;
use headroom_providers::{
    ClaudeProvider, CodexProvider, CopilotProvider, CursorProvider, DevinProvider, DirectTransport, GrokProvider,
    OpenCodeProvider, OpenRouterProvider,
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
    /// The next Window Reset among the shown readings: the poll redraws the tray titles then, as the
    /// tightest window can change without a new reading (core `refresh::next_reset_after`).
    title_due: Option<Instant>,
    /// Each Account's last successful reading, shown dimmed while its reads fail.
    last_ok: Vec<view::LastOk>,
    /// The Account a clicked notification is about: listed first in its Provider.
    focus: Option<String>,
    /// Whether the popup has had focus since it last opened: a blur closes it only after that.
    popup_focus: PopupFocus,
    /// Login-broken Accounts with the time their login stopped working.
    broken_since: Vec<(String, UnixTime)>,
    /// Each Account's next Renewal Date (state store).
    renewals: Vec<(String, headroom_core::CivilDate)>,
    /// Each Account's Renewal Date schedule (state store), for the calendar's repeats.
    schedules: Vec<(String, headroom_core::RenewalSchedule)>,
    /// Usage history samples of the last 31 days (state store), for the Dashboard charts.
    history: headroom::history::Index,
    /// The Dashboard limit row whose drawer is open: Account id and Usage Window index.
    dash_selected: Option<(String, usize)>,
    /// The Dashboard's history range.
    dash_range: headroom::history::Range,
    /// JetBrains Mono registered (first poll).
    fonts_added: bool,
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
        title_due: None,
        focus: None,
        popup_focus: PopupFocus::Opened,
        broken_since: Vec::new(),
        renewals: Vec::new(),
        schedules: Vec::new(),
        history: headroom::history::Index::new(),
        dash_selected: None,
        dash_range: headroom::history::Range::default(),
        fonts_added: false,
    }
}

/// The scheduler's timer: a Rune poll wake-up per refresh interval, no timer thread.
fn poll(s: &mut Popup, _: f64, tx: &mut Tx) -> bool {
    if !s.fonts_added {
        s.fonts_added = true;
        for font in hairline::FONTS {
            eprintln!("headroom: font families {:?}", tx.add_font(font));
        }
        // Test builds: HEADROOM_TEST_SETTINGS=accounts|alerts|general|add opens Settings at launch.
        #[cfg(feature = "test-endpoints")]
        if let Ok(page) = std::env::var("HEADROOM_TEST_SETTINGS") {
            settings::open_page(tx, &page);
        }
    }
    let now = Instant::now();
    if s.title_due.is_some_and(|at| now >= at) {
        let shown = s.snapshot.as_ref().map(|snap| view::without_hidden(snap, &s.hidden));
        s.title_due = shown.as_ref().and_then(set_tray_titles);
    }
    if let Some(at) = s.title_due {
        tx.wake_after(at.saturating_duration_since(now));
    }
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
    hairline::focus_ring(cx, &hairline::Ink::of(dark));
    let shown = s.snapshot.as_ref().map(|snap| {
        let shown = in_user_order(view::without_hidden(snap, &s.hidden));
        match &s.focus {
            Some(id) => view::focused_first(shown, id),
            None => shown,
        }
    });
    let mut model = model_of(s, shown.as_ref());
    reset_spend::decorate(&mut model);
    let actions = view::Actions {
        refresh: || start_round(Trigger::RefreshNow),
        sign_in,
        dashboard: open_dashboard,
        // The Settings window is a separate ticket; until it lands the button closes the popup
        // and says so in the log.
        settings: open_settings,
        add_account: open_add_account,
        credit: CREDIT,
        escape: reset_spend::escape,
    };
    view::popup::<Popup>(
        &model,
        s.sign_in.as_deref(),
        &hairline::Ink::of(dark),
        vibrancy,
        view::list_cap(),
        &actions,
    )
}

/// The Reset Credit panel's actions, in the popup and in the Dashboard drawer.
const CREDIT: view::CreditActions = view::CreditActions {
    use_credit: reset_spend::use_credit,
    cancel: reset_spend::cancel,
    confirm: reset_spend::confirm,
    retry: reset_spend::retry,
    select: reset_spend::select,
};

/// The Dashboard window's view: the same model as the popup (no notification focus), plus metrics.
fn dashboard_view(s: &Popup, cx: &mut Cx<Popup>) -> El {
    let (dark, _) = appearance(cx.system_dark());
    hairline::focus_ring(cx, &hairline::Ink::of(dark));
    let shown = s
        .snapshot
        .as_ref()
        .map(|snap| in_user_order(view::without_hidden(snap, &s.hidden)));
    let mut model = model_of(s, shown.as_ref());
    // The drawer shows the same Reset Credit panel as the popup (one stored spend per Account).
    reset_spend::decorate(&mut model);
    let input = dashboard::Input {
        model: &model,
        shown: shown.as_ref(),
        renewals: &s.renewals,
        schedules: &s.schedules,
        now: now(),
        today: view::today(),
        h24: headroom::clock::uses_24h(),
        history: &s.history,
        selected: s.dash_selected.as_ref().map(|(a, i)| (a.as_str(), *i)),
        range: s.dash_range,
    };
    let actions = dashboard::Actions {
        refresh: || start_round(Trigger::RefreshNow),
        sign_in,
        select: |sel| ctx().app.update(move |s, _| s.dash_selected = sel),
        set_range: |r| ctx().app.update(move |s, _| s.dash_range = r),
        add_account: open_add_account,
        credit: CREDIT,
        escape: reset_spend::escape,
    };
    dashboard::window::<Popup>(&input, &hairline::Ink::of(dark), &actions)
}

/// The open Dashboard window, cleared when it closes.
static DASHBOARD: Mutex<Option<rune::WindowHandle>> = Mutex::new(None);

/// Opens the Dashboard (popup button, tray menu), or brings the open one to the front.
fn open_dashboard() {
    let mut open = lock(&DASHBOARD);
    if let Some(h) = open.as_ref() {
        h.focus();
        return;
    }
    let spec = rune::SharedWindowSpec::new("dashboard", "Headroom", dashboard::SIZE, dashboard_view)
        .min_size(dashboard::MIN_SIZE)
        // A standard titled window (the app's popup uses none).
        .chrome(rune::Chrome {
            full_size_content: false,
            ..Default::default()
        })
        .on_close(|_, _| *lock(&DASHBOARD) = None);
    let h = ctx().app.open_shared_window(spec);
    h.focus();
    eprintln!("headroom: Dashboard opened");
    *open = Some(h);
    drop(open);
    start_round(Trigger::PopupOpen);
}

/// The popup's model for the shown Snapshot; the Dashboard draws the same one.
fn model_of(s: &Popup, shown: Option<&Snapshot>) -> view::Model {
    let retry_at = |id: &str| s.retry_at.iter().find(|(a, _)| a == id).map(|(_, t)| *t);
    let broken_since = |id: &str| s.broken_since.iter().find(|(a, _)| a == id).map(|(_, t)| *t);
    // Provider sections in the order of their first Account in the user's order, then the rest.
    let mut order: Vec<ProviderId> = Vec::new();
    for p in shown
        .iter()
        .flat_map(|snap| snap.accounts.iter().map(|a| a.provider))
        .chain(PROVIDERS)
    {
        if !order.contains(&p) {
            order.push(p);
        }
    }
    view::model(&view::Input {
        snapshot: shown,
        last_ok: &s.last_ok,
        retry_at: &retry_at,
        broken_since: &broken_since,
        reading: s.reading > 0,
        interval_secs: s.interval.as_secs(),
        order: &order,
        now: now(),
        renewals: &s.renewals,
        today: view::today(),
        h24: headroom::clock::uses_24h(),
        sign_in: &SIGN_IN,
        thresholds: *lock(&THRESHOLDS),
    })
}

/// The user's Account order (Settings drag; state store), read at launch and after each change.
static ACCOUNT_ORDER: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The user's warn and critical thresholds (Settings → Alerts), read at launch and after each change.
static THRESHOLDS: Mutex<headroom_core::AlertThresholds> = Mutex::new(headroom_core::AlertThresholds::DEFAULT);

/// The chosen appearance (settings): 0 System, 1 Light, 2 Dark.
static APPEARANCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Reads the Account order and the appearance from the store into the statics the views read.
fn load_view_settings(store: &Store) {
    match store.accounts() {
        Ok(a) => *lock(&ACCOUNT_ORDER) = a.into_iter().map(|a| a.id.to_string()).collect(),
        Err(e) => eprintln!("headroom: {e}"),
    }
    match store.settings() {
        Ok(s) => {
            *lock(&THRESHOLDS) = headroom_core::AlertThresholds::from_percents(&s.thresholds)
                .unwrap_or(headroom_core::AlertThresholds::DEFAULT);
            let v = match s.appearance {
                headroom_core::Appearance::System => 0,
                headroom_core::Appearance::Light => 1,
                headroom_core::Appearance::Dark => 2,
            };
            APPEARANCE.store(v, std::sync::atomic::Ordering::Relaxed);
        }
        Err(e) => eprintln!("headroom: {e}"),
    }
}

/// The Snapshot's Accounts in the user's order; Accounts the order does not name keep theirs, last.
fn in_user_order(mut snap: Snapshot) -> Snapshot {
    let order = lock(&ACCOUNT_ORDER);
    snap.accounts
        .sort_by_key(|a| order.iter().position(|id| *id == a.id).unwrap_or(usize::MAX));
    snap
}

/// Providers whose sign-in the tray menu starts; the popup's Sign in runs the same flow.
const SIGN_IN: [ProviderId; 5] = [
    ProviderId::Claude,
    ProviderId::Codex,
    ProviderId::Cursor,
    ProviderId::Copilot,
    ProviderId::Grok,
];

fn sign_in(p: ProviderId) {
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

/// Light or dark, and whether the popup sits over macOS vibrancy. Test-endpoint builds take
/// HEADROOM_APPEARANCE=light|dark (opaque, for screenshots of both modes on one machine).
fn appearance(system_dark: bool) -> (bool, bool) {
    #[cfg(feature = "test-endpoints")]
    match std::env::var("HEADROOM_APPEARANCE").as_deref() {
        Ok("dark") => return (true, false),
        Ok("light") => return (false, false),
        _ => {}
    }
    let chosen = match APPEARANCE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => headroom_core::Appearance::Light,
        2 => headroom_core::Appearance::Dark,
        _ => headroom_core::Appearance::System,
    };
    let dark = chosen.is_dark(system_dark);
    // The popover material follows the system appearance: a forced other one draws opaque.
    (dark, cfg!(target_os = "macos") && dark == system_dark)
}

/// The Reset Credit worker's view of the app (reset_spend). The store lock is held only to copy
/// or write rows, never across a network call or a keychain read.
fn spend_hooks() -> reset_spend::Hooks {
    fn with_store<T>(f: impl FnOnce(&Store) -> Result<T, headroom_core::StoreError>) -> Result<T, String> {
        match lock(&ctx().store).as_ref() {
            Some(s) => f(s).map_err(|e| e.to_string()),
            None => Err("no state store".into()),
        }
    }
    reset_spend::Hooks {
        changed: |focus| {
            ctx().app.update(move |_, tx| {
                if let Some(k) = focus {
                    tx.focus_when_shown(k, true);
                }
            })
        },
        read_again: || start_round(Trigger::RefreshNow),
        login: |id| {
            let records = with_store(Store::accounts)?;
            // The hub URL under the store lock; its key from the keychain after the lock is dropped.
            let hub = with_store(Store::proxy_hub).and_then(|h| headroom_core::proxy_hub::with_key(h, &system_store()));
            let http = DirectTransport::new();
            reset_spend::resolve(id, &claude(), &codex(), &records, hub, &system_store(), &http, now())
        },
        http: || Box::new(DirectTransport::new()),
        now,
        stored: |id| {
            with_store(Store::pending_spends).map(|all| all.into_iter().find(|(a, _)| a.as_str() == id).map(|(_, p)| p))
        },
        store_pending: |id, p| with_store(|s| s.put_pending_spend(&AccountId::new(id), p)),
        clear_pending: |id| with_store(|s| s.clear_pending_spend(&AccountId::new(id))),
    }
}

/// Test-endpoints builds: HEADROOM_TEST_KEEP_POPUP=1 keeps the popup open when it loses focus, so
/// an e2e run that clicks inside it survives other windows (or a locked screen) taking focus.
fn keep_popup_open() -> bool {
    #[cfg(feature = "test-endpoints")]
    if std::env::var("HEADROOM_TEST_KEEP_POPUP").is_ok_and(|v| v == "1") {
        return true;
    }
    false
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

pub(crate) fn opencode() -> OpenCodeProvider {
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

/// The Usage Feed file in the OS app data directory (docs/usage-feed.md). `RUNE_DIRS_ROOT` moves
/// it, for isolated runs.
fn feed_path() -> Option<std::path::PathBuf> {
    rune::dirs::AppDirs::new(BUNDLE_ID).map(|d| headroom_feed::path_in(d.data()))
}

/// Writes the Usage Feed for `snapshot` with the state store's Renewal Dates and last successful
/// reads (`stored`); a failure is logged and the popup keeps working.
fn write_feed(snapshot: &Snapshot, stored: &headroom_feed::Stored) {
    let Some(path) = feed_path() else {
        eprintln!("headroom: usage feed not written: no home folder to put the app data directory in");
        return;
    };
    let result = headroom_feed::Feed::with_store(snapshot, stored, now())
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
        let signed_in = lock(&c.store).as_ref().map(signed_in_accounts).unwrap_or_default();
        let (amp, muse) = (device_sign_in::amp(), device_sign_in::muse());
        let signed_openrouter = OpenRouterProvider::with_env_key(None);
        #[cfg(feature = "test-endpoints")]
        let signed_openrouter = match std::env::var("HEADROOM_OPENROUTER_BASE_URL") {
            Ok(url) => signed_openrouter.with_base_url(url),
            Err(_) => signed_openrouter,
        };
        let readers = headroom::signed_in::Readers {
            claude: &claude,
            cursor: &cursor,
            openrouter: &signed_openrouter,
            codex: &codex,
            amp: &amp,
            grok: &grok,
            devin: &devin,
            muse: &muse,
            opencode: &opencode,
        };
        let secrets = system_store();
        let refresher = headroom::signed_in::refresher();
        let signed = headroom::signed_in::reads(&signed_in, &readers, &http, &secrets, refresher, &now);
        let relayed: [&dyn Provider; 3] = [&claude, &codex, &grok];
        let hub = || {
            // The hub row under the store lock, its key after it is dropped (a keychain read can
            // wait on a prompt, and the UI thread takes the same lock).
            let row = lock(&c.store)
                .as_ref()
                .map_or(Ok(None), |s| s.proxy_hub().map_err(|e| e.to_string()));
            let hub = row.and_then(|h| headroom_core::proxy_hub::with_key(h, &system_store()));
            headroom::hub::reads(hub, &c.engine, &relayed, &http, trigger, &now)
        };
        let built = refresh::round(&c.engine, &providers, signed, &http, trigger, &now, &hub);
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
    let mut snapshot = built.snapshot;
    // Stored labels (Rename) everywhere, and no signed-in Account removed while this round read
    // it (record_read leaves those out of the store too).
    if let Some(store) = lock(&c.store).as_ref() {
        match store.accounts() {
            Ok(stored) => snapshot = view::as_stored(snapshot, &stored),
            Err(e) => eprintln!("headroom: {e}"),
        }
    }
    for a in &snapshot.accounts {
        eprintln!(
            "headroom: {} account {}: {}",
            a.provider.name(),
            a.id,
            status_word(&a.status)
        );
    }
    let mut hidden = Vec::new();
    let mut renewals = Vec::new();
    let mut schedules = Vec::new();
    let mut stored = headroom_feed::Stored::default();
    if let Some(store) = lock(&c.store).as_ref() {
        // The read is stored first, so the feed's last successful read times include this one.
        match store.record_read(&snapshot) {
            Ok(()) => eprintln!("headroom: stored Snapshot taken at {}", snapshot.taken_at.0),
            Err(e) => eprintln!("headroom: {e}"),
        }
        stored.renewals = view::next_renewals(store, view::today());
        stored.last_reads = match store.last_reads() {
            Ok(reads) => reads.into_iter().map(|(id, at)| (id.as_str().to_owned(), at)).collect(),
            Err(e) => {
                eprintln!("headroom: {e}");
                Vec::new()
            }
        };
    }
    if let Some(store) = lock(&c.store).as_ref() {
        hidden = hidden_ids(store);
    }
    // Hidden Accounts stay out of the Usage Feed as out of the popup and the tray.
    write_feed(&view::without_hidden(&snapshot, &hidden), &stored);
    if let Some(store) = lock(&c.store).as_ref() {
        hidden = hidden_ids(store);
        notices::after_read(&c.notifier, store, &view::without_hidden(&snapshot, &hidden));
        renewals = stored.renewals.clone();
        schedules = store
            .renewals()
            .map(|rs| {
                rs.into_iter()
                    .map(|r| (r.account_id.as_str().to_owned(), r.schedule))
                    .collect()
            })
            .unwrap_or_else(|e| {
                eprintln!("headroom: {e}");
                Vec::new()
            });
    }
    // The charts look back 30 days at most (the longest range). SQL filters the samples; the
    // store lock is held for that query alone and the index is built after it is released.
    let since = UnixTime(snapshot.taken_at.0 - 31 * 86_400);
    let samples = lock(&c.store).as_ref().map(|store| store.history_since(since));
    let history = match samples {
        Some(Ok(h)) => headroom::history::index(h.iter()),
        Some(Err(e)) => {
            eprintln!("headroom: {e}");
            headroom::history::Index::new()
        }
        None => headroom::history::Index::new(),
    };
    type Times = Vec<(String, UnixTime)>;
    let (retry_at, broken_since): (Times, Times) = {
        let engine = lock(&c.engine);
        let at = |f: &dyn Fn(&str) -> Option<UnixTime>| {
            snapshot
                .accounts
                .iter()
                .filter_map(|a| f(&a.id).map(|t| (a.id.clone(), t)))
                .collect()
        };
        (at(&|id| engine.retry_at(id)), at(&|id| engine.login_broken_since(id)))
    };
    let shown = view::without_hidden(&snapshot, &hidden);
    ui_thread::update(&c.app, move |s, tx, ui| {
        // An Account added, removed or hidden can change the Pinned providers items: rebuild
        // them here (Tray::new needs the UI thread), then draw their titles.
        sync_trays(ui);
        s.title_due = set_tray_titles(&shown);
        if let Some(at) = s.title_due {
            tx.wake_after(at.saturating_duration_since(Instant::now()));
        }
        view::remember_ok(&mut s.last_ok, &snapshot);
        s.snapshot = Some(snapshot);
        s.reading = s.reading.saturating_sub(1);
        s.hidden = hidden;
        s.retry_at = retry_at;
        s.broken_since = broken_since;
        s.renewals = renewals;
        s.schedules = schedules;
        s.history = history;
    });
    settings::refresh(None);
}

/// Sets every tray item's title from `shown` (the Snapshot without hidden Accounts) and returns
/// when to draw them again: one second after the next Window Reset, when the tightest window can
/// change with no new reading.
fn set_tray_titles(shown: &Snapshot) -> Option<Instant> {
    let at = now();
    for (target, tray) in lock(&ctx().trays).iter() {
        let title = tray_title(*target, shown, at);
        eprintln!("headroom: tray {target:?} title {title}");
        tray.set_title(title);
    }
    refresh::next_reset_after(&shown.accounts, at)
        .map(|reset| Instant::now() + Duration::from_secs(u64::try_from(reset.0 - at.0).unwrap_or(0) + 1))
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
        headroom_core::AccountStatus::Disabled { reason } => format!("disabled: {reason}"),
    }
}

/// The popup's focus since it last opened. On X11 with no activation token a window manager may
/// map the popup without focus and report it unfocused; that blur must not close it, or the popup
/// unmaps as soon as it maps (seen under openbox, #19). A blur after it had focus closes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupFocus {
    /// Opened, not focused yet.
    Opened,
    /// Has had focus since it opened.
    Focused,
}

impl PopupFocus {
    /// Applies a native focus transition; true when the popup must close (a blur after focus).
    fn on_focus(&mut self, focused: bool) -> bool {
        match (focused, *self) {
            (true, _) => {
                *self = PopupFocus::Focused;
                false
            }
            (false, PopupFocus::Focused) => true,
            (false, PopupFocus::Opened) => false,
        }
    }
}

/// Opens the popup. `token`: the activation token the tray host forwarded with the click
/// (`ProvideXdgActivationToken`), so the window manager lets the popup take focus.
fn open_popup(app: &AppHandle<Popup>, rect: Option<[i32; 4]>, scale: f32, token: Option<String>) {
    app.update(|s, _| s.popup_focus = PopupFocus::Opened);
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
    eprintln!(
        "headroom: popup opened, tray rect {rect:?}, activation token {}",
        if token.is_some() { "forwarded" } else { "none" }
    );
    match token {
        Some(token) => app.activate(token),
        None => {
            app.open();
            // No token: ask for focus too (X11 _NET_ACTIVE_WINDOW); a blur before focus keeps it open.
            app.focus();
        }
    }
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
    #[cfg(feature = "test-endpoints")]
    if let Some(s) = &store {
        headroom::hub::connect_from_env(s, &DirectTransport::new());
    }
    let settings = match &store {
        Some(s) => s.settings().unwrap_or_else(|e| {
            eprintln!("headroom: {e}; using default settings");
            headroom_core::Settings::default()
        }),
        None => headroom_core::Settings::default(),
    };
    let last = store.as_ref().and_then(|s| {
        let last = s.last_snapshot().unwrap_or_else(|e| {
            eprintln!("headroom: {e}");
            None
        })?;
        match s.accounts() {
            Ok(stored) => Some(view::as_stored(last, &stored)),
            Err(e) => {
                eprintln!("headroom: {e}");
                Some(last)
            }
        }
    });
    if let Some(snap) = &last {
        eprintln!("headroom: loaded last Snapshot taken at {}", snap.taken_at.0);
    }
    let hidden = store.as_ref().map(hidden_ids).unwrap_or_default();
    if let Some(s) = &store {
        load_view_settings(s);
    }
    let targets = tray_targets(&settings, store.as_ref());
    let interval = Duration::from_secs(u64::from(settings.refresh_interval.secs()));
    eprintln!(
        "headroom: refresh every {}s, tray mode {:?}, items {targets:?}",
        interval.as_secs(),
        settings.tray_mode
    );
    let engine = Engine::new(last.as_ref());
    let notifier = notices::notifier_at_launch(store.as_ref());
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
        .on_focus(|s, focused, tx| {
            let close = s.popup_focus.on_focus(focused);
            eprintln!("headroom: popup focus {focused}, {:?}, close {close}", s.popup_focus);
            if close && !keep_popup_open() {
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
    reset_spend::set_hooks(spend_hooks());
    match lock(&ctx().store).as_ref().map(Store::pending_spends) {
        Some(Ok(p)) => reset_spend::restore(p.into_iter().map(|(a, p)| (a.as_str().to_owned(), p)).collect()),
        Some(Err(e)) => eprintln!("headroom: {e}"),
        None => {}
    }
    SCALE
        .set(scale)
        .unwrap_or_else(|_| unreachable!("SCALE is set once, in main"));
    build_trays(targets, ui_thread::UiThread::at_launch());
    notices::install(move |id| {
        let c = ctx();
        c.app.update(move |s, _| s.focus = Some(id));
        let rect = lock(&c.trays).first().and_then(|(_, t)| t.rect());
        open_popup(&c.app, rect, scale, None);
    });
    // Test builds: open the Dashboard at launch (dark-mode e2e runs, where the opaque test popup
    // never fades in).
    #[cfg(feature = "test-endpoints")]
    if std::env::var("HEADROOM_OPEN_DASHBOARD").as_deref() == Ok("1") {
        open_dashboard();
    }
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
            // A Provider whose Accounts are all hidden has nothing to show in the tray.
            let added = store
                .map(|s| {
                    let shown: Vec<ProviderId> = s
                        .accounts()
                        .map(|a| a.into_iter().filter(|a| !a.hidden).map(|a| a.provider).collect())
                        .unwrap_or_else(|e| {
                            eprintln!("headroom: {e}");
                            Vec::new()
                        });
                    let mut added = s.providers_in_added_order().unwrap_or_else(|e| {
                        eprintln!("headroom: {e}");
                        Vec::new()
                    });
                    added.retain(|p| shown.contains(p));
                    added
                })
                .unwrap_or_default();
            let pinned = settings.pinned.resolve(&added);
            // No Account yet: one meter item, empty (docs/design.md, Tray).
            if pinned.is_empty() {
                return vec![TrayTarget::Tightest];
            }
            pinned.into_iter().map(TrayTarget::Provider).collect()
        }
    }
}

/// The primary display scale, read once at launch.
static SCALE: OnceLock<f32> = OnceLock::new();

fn scale() -> f32 {
    SCALE.get().copied().unwrap_or(1.0)
}

/// Creates one tray item per target (Pinned providers or Tightest limit), replacing any shown.
fn build_trays(targets: Vec<TrayTarget>, _ui: ui_thread::UiThread) {
    lock(&ctx().trays).clear();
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
            .menu(
                [
                    TrayItem::action("open", "Open Headroom"),
                    TrayItem::action("dashboard", "Open Dashboard"),
                    TrayItem::action("settings", "Settings…"),
                    TrayItem::action("refresh", "Refresh now"),
                    TrayItem::Separator,
                    TrayItem::action("quit", "Quit"),
                ]
                .into_iter()
                .collect(),
            );
        let tray = Tray::new(spec, move |event| {
            let c = ctx();
            match event {
                TrayEvent::Menu(id) if id == "quit" => c.app.quit(),
                TrayEvent::Menu(id) if id == "refresh" => start_round(Trigger::RefreshNow),
                TrayEvent::Menu(id) if id == "dashboard" => open_dashboard(),
                TrayEvent::Menu(id) if id == "settings" => open_settings(),
                TrayEvent::Activate { token } => {
                    let rect = lock(&c.trays).get(i).and_then(|(_, t)| t.rect());
                    open_popup(&c.app, rect, scale(), token);
                }
                TrayEvent::Menu(_) => {
                    let rect = lock(&c.trays).get(i).and_then(|(_, t)| t.rect());
                    open_popup(&c.app, rect, scale(), None);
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
}

/// Opens the Settings window (tray menu Settings…, the popup's Settings button).
fn open_settings() {
    ctx().app.update(|_, tx| settings::open(tx, settings::Tab::Accounts));
}

/// Opens Settings with the Add account sheet (the no-accounts state's button).
fn open_add_account() {
    ctx()
        .app
        .update(|_, tx| settings::open_with(tx, settings::Tab::Accounts, true));
}

/// After the Settings window saved a change: applies the refresh interval and the tray mode at
/// once (no restart) and publishes again, so hidden Accounts, labels, thresholds and Renewal
/// Dates reach the popup, the tray text, notifications and the Usage Feed.
fn settings_changed() {
    let c = ctx();
    let settings = match lock(&c.store).as_ref().map(Store::settings) {
        Some(Ok(s)) => s,
        Some(Err(e)) => return eprintln!("headroom: {e}"),
        None => return,
    };
    if let Some(store) = lock(&c.store).as_ref() {
        load_view_settings(store);
    }
    let interval = Duration::from_secs(u64::from(settings.refresh_interval.secs()));
    // The update also redraws the popup and the Dashboard in the new appearance and order.
    c.app.update(move |s, tx| {
        if s.interval != interval {
            eprintln!("headroom: refresh every {}s", interval.as_secs());
            s.interval = interval;
            s.next_due = Some(Instant::now() + interval);
            tx.wake_after(interval);
        }
    });
    // Tray::new needs the UI thread; settings changes can come from a worker (Proxy Hub connect).
    ui_thread::update(&c.app, |_, _, ui| sync_trays(ui));
    start_round(Trigger::RefreshNow);
}

/// Rebuilds the tray items when the settings or the stored Accounts call for other ones (tray
/// mode, pinned Providers, an Account added, removed or hidden). Runs on the UI thread.
fn sync_trays(ui: ui_thread::UiThread) {
    let c = ctx();
    let targets = {
        let store = lock(&c.store);
        let settings = match store.as_ref().map(Store::settings) {
            Some(Ok(s)) => s,
            Some(Err(e)) => return eprintln!("headroom: {e}"),
            None => return,
        };
        tray_targets(&settings, store.as_ref())
    };
    let shown: Vec<TrayTarget> = lock(&c.trays).iter().map(|(t, _)| *t).collect();
    if shown != targets {
        eprintln!("headroom: tray items {targets:?}");
        build_trays(targets, ui);
    }
}

/// Settings → Add account → an API-key Provider: reads usage once with the key, then keeps it in
/// the keychain and the Account in the state store (core `sign_in_with_api_key`).
fn sign_in_api_key(p: ProviderId, key: headroom_core::Secret) {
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
        let result = headroom_core::sign_in_with_api_key_then(
            provider,
            key,
            &DirectTransport::new(),
            &system_store(),
            now(),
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
fn sign_in_line(line: impl Into<String>) -> Option<String> {
    let line = line.into();
    settings::sign_in_status(line.clone());
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Requirement (docs/design.md, Tray: "No accounts: one meter item, empty"): with no Account
    // stored, the default Pinned providers mode shows one item, not two stand-in Providers.
    // Requirement (#19, Linux popup): after the popup opens, a blur closes it only when a focus came
    // before it; a blur while it was never focused (X11 map without focus) keeps it open.
    #[hegel::test(test_cases = 300)]
    fn popup_closes_only_on_blur_after_focus(tc: hegel::TestCase) {
        let events: Vec<bool> = tc.draw(hegel::generators::vecs(hegel::generators::booleans()).max_size(12));
        let mut state = PopupFocus::Opened;
        let mut seen_focus = false;
        for focused in events {
            let close = state.on_focus(focused);
            assert_eq!(
                close,
                !focused && seen_focus,
                "event {focused} after focus seen {seen_focus}"
            );
            seen_focus |= focused;
            if close {
                break;
            }
        }
    }

    #[test]
    fn no_accounts_one_tray_item() {
        assert_eq!(
            tray_targets(&headroom_core::Settings::default(), None),
            vec![TrayTarget::Tightest]
        );
    }

    // Requirement (#6 report, docs/design.md Tray): in the default Pinned providers mode the items
    // follow the stored Accounts: the first 2 Providers added, leaving out a Provider whose Accounts
    // are all hidden (a hidden Account leaves the tray).
    #[test]
    fn first_added_tray_items_follow_added_and_hidden_accounts() {
        let dir = std::env::temp_dir().join(format!("headroom-tray-targets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("state.sqlite3")).unwrap();
        let settings = headroom_core::Settings::default();
        let add = |id: &str, provider| {
            store
                .add_account_if_new(&AccountRecord {
                    id: AccountId::new(id),
                    provider,
                    source: AccountSource::Detected,
                    label: id.into(),
                    hidden: false,
                })
                .unwrap()
        };
        add("claude:a", ProviderId::Claude);
        assert_eq!(
            tray_targets(&settings, Some(&store)),
            vec![TrayTarget::Provider(ProviderId::Claude)]
        );
        add("codex:b", ProviderId::Codex);
        add("grok:c", ProviderId::Grok);
        assert_eq!(
            tray_targets(&settings, Some(&store)),
            vec![
                TrayTarget::Provider(ProviderId::Claude),
                TrayTarget::Provider(ProviderId::Codex)
            ]
        );
        store.set_hidden(&AccountId::new("claude:a"), true).unwrap();
        assert_eq!(
            tray_targets(&settings, Some(&store)),
            vec![
                TrayTarget::Provider(ProviderId::Codex),
                TrayTarget::Provider(ProviderId::Grok)
            ]
        );
        // Windows refuses to delete a database file that is still open (os error 32).
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

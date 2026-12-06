//! Headroom: a tray app showing each Account's Usage Windows.
//!
//! One tray item shows the Pinned Accounts' percentages as text (the tightest limit when none is
//! pinned); clicking it opens a borderless popup under it (Linux, where
//! `Tray::rect()` is None: the top-right screen corner). The refresh scheduler (core
//! `refresh`) reads every Account at launch, every refresh interval (Rune poll wake-ups), on popup
//! open and on Refresh now; requests run off the UI thread.

// Windows release builds are GUI-subsystem: no console window opens behind the tray app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod dashboard;
mod device_sign_in;
mod grok_sign_in;
mod hotkey;
mod instance;
mod notices;
mod place;
mod reset_spend;
mod settings;
mod share;
mod ui_thread;
mod updates;
mod view;

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use headroom::hairline;
use headroom::keychain::{BUNDLE_ID, system_store};
use headroom_core::refresh::{self, Built, Engine, Trigger};
use headroom_core::{
    AccountId, AccountKey, AccountRecord, AccountSource, Provider, ProviderId, SecretStore, Snapshot, Store, UnixTime,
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

mod add_account;
mod round;
mod tray;
mod windows;
use self::add_account::*;
use self::round::*;
use self::tray::*;
use self::windows::*;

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
    /// The Pinned Accounts in pin order (state store): the tray title's percentages.
    pinned: Vec<AccountId>,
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
    /// The tab the segmented control picked since the popup opened; None: the Default Tab.
    tab: Option<headroom_core::display::DefaultTab>,
    /// Usage history samples of the last 31 days (state store), for the Dashboard charts.
    history: headroom::history::Index,
    /// The Dashboard limit row whose drawer is open: (Account id, window id), so a hide or a refresh that moves
    /// rows never retargets the drawer.
    dash_selected: Option<(String, String)>,
    /// The Dashboard's history range.
    dash_range: headroom::history::Range,
    /// A pop-up menu drawn in the window where the platform has no native menus (Linux), and
    /// whether the Dashboard (not the popup) asked for it.
    menu: Option<(bool, rune::PopupMenuRequest)>,
    /// The Dashboard's own in-window menu (its shared window gets no on_popup_menu requests).
    dash_menu: Option<dashboard::Menu>,
    /// Share screenshot / Priority copy requests and their outcome line.
    shares: share::Shares,
    /// JetBrains Mono registered (first poll).
    fonts_added: bool,
}

/// Shared by the tray callbacks, the poll hook and the refresh threads; set once in main.
struct Ctx {
    app: AppHandle<Popup>,
    store: Mutex<Option<Store>>,
    engine: Mutex<Engine>,
    /// The one tray item (None until built, or when the platform has no tray).
    tray: Mutex<Option<Tray>>,
    /// The generation of the last published Snapshot: an older round never replaces it.
    published: Mutex<u64>,
    /// The notification rules' memory of the last readings (core `notify`).
    notifier: Mutex<headroom_core::notify::Notifier>,
}

static CTX: OnceLock<Ctx> = OnceLock::new();

/// What the state store held at launch, for `AppSpec::init` (a plain fn).
static AT_LAUNCH: OnceLock<Launch> = OnceLock::new();

/// The stored state the popup starts from.
#[derive(Clone)]
struct Launch {
    last: Option<Snapshot>,
    hidden: Vec<AccountId>,
    pinned: Vec<AccountId>,
    interval: Duration,
}

fn ctx() -> &'static Ctx {
    CTX.get()
        .unwrap_or_else(|| unreachable!("CTX is set in main before the app runs"))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn init() -> Popup {
    let Launch {
        last: snapshot,
        hidden,
        pinned,
        interval,
    } = AT_LAUNCH.get().cloned().unwrap_or_else(|| Launch {
        last: None,
        hidden: Vec::new(),
        pinned: Vec::new(),
        interval: Duration::from_secs(300),
    });
    let mut last_ok = Vec::new();
    if let Some(s) = &snapshot {
        view::remember_ok(&mut last_ok, s);
    }
    Popup {
        last_ok,
        snapshot,
        reading: 0,
        hidden,
        pinned,
        sign_in: None,
        retry_at: Vec::new(),
        next_due: None,
        interval,
        title_due: None,
        focus: None,
        popup_focus: PopupFocus::Opened,
        broken_since: Vec::new(),
        tab: None,
        history: headroom::history::Index::new(),
        dash_selected: None,
        dash_range: headroom::history::Range::default(),
        menu: None,
        dash_menu: None,
        shares: share::Shares::default(),
        fonts_added: false,
    }
}

/// The scheduler's timer: a Rune poll wake-up per refresh interval, no timer thread.
fn poll(s: &mut Popup, _: f64, tx: &mut Tx) -> bool {
    if !s.fonts_added {
        s.fonts_added = true;
        // Registration needs the running app: the first poll is the first moment it runs.
        hotkey::apply_stored();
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
        s.title_due = shown.as_ref().and_then(|shown| set_tray_titles(shown, &s.pinned));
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

/// The Pinned Accounts in pin order, or none when the store cannot say.
fn pinned_ids(store: &Store) -> Vec<AccountId> {
    store.pinned_accounts().unwrap_or_else(|e| {
        eprintln!("headroom: {e}");
        Vec::new()
    })
}

fn now() -> UnixTime {
    UnixTime(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    )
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

fn main() {
    // Self-check for release builds: prints the version and exits before any window or tray exists,
    // so CI can run it from inside Headroom.app.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("headroom {}", updates::current());
        return;
    }
    // The update helper (ADR 0005): waits for the app to exit, installs, relaunches on success. No window.
    if std::env::args_os().nth(1).is_some_and(|a| a == "--update-helper") {
        let args: Vec<std::ffi::OsString> = std::env::args_os().skip(2).collect();
        std::process::exit(updates::helper_main(&args));
    }
    // One Headroom per user (ADR 0005): a packaged second launch hands off to the running one (rune: Windows,
    // Linux; Launch Services on macOS), which opens its popup. Any second process on the same app data (another
    // copy, a direct start) exits: one updater owns the store's preferences and the install.
    if updates::packaged() && !rune::single_instance(BUNDLE_ID) {
        return;
    }
    let _instance = match rune::dirs::AppDirs::new(BUNDLE_ID).map(|d| instance::claim(d.data())) {
        Some(Ok(lock)) => Some(lock),
        Some(Err(e)) => {
            eprintln!("headroom: {e}; exiting");
            return;
        }
        None => None,
    };
    // The 12/24-hour setting is read once here (macOS runs /usr/bin/defaults), not from the first
    // view function that formats a time.
    let h24 = headroom::clock::system_24h();
    eprintln!("headroom: the system clock uses {} hours", if h24 { 24 } else { 12 });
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
    let pinned = store.as_ref().map(pinned_ids).unwrap_or_default();
    let interval = Duration::from_secs(u64::from(settings.refresh_interval.secs()));
    eprintln!("headroom: refresh every {}s, pinned {pinned:?}", interval.as_secs());
    let engine = Engine::new(last.as_ref());
    let notifier = notices::notifier_at_launch(store.as_ref());
    AT_LAUNCH
        .set(Launch {
            last,
            hidden,
            pinned,
            interval,
        })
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
        .tab_visits_controls(true)
        .on_popup_menu(|s: &mut Popup, req, tx| {
            let dashboard = tx.window_key() == Some("dashboard");
            eprintln!(
                "headroom: in-window menu open (dashboard {dashboard}, {} entries)",
                req.menu().entries().len()
            );
            s.menu = Some((dashboard, req));
        })
        .on_reopen(|_, _, _| {
            // A second launch of the app: show the popup of this one.
            if let (Some(c), Some(scale)) = (CTX.get(), SCALE.get()) {
                open_popup(&c.app, tray_rect(), *scale, None);
            }
            true
        })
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
            tray: Mutex::new(None),
            published: Mutex::new(0),
            notifier: Mutex::new(notifier),
        })
        .is_err()
    {
        unreachable!("CTX is set once, in main");
    }
    // Test builds: render one Settings page offscreen (Rune --snap) and exit; no tray, no window.
    #[cfg(feature = "test-endpoints")]
    if let Ok(page) = std::env::var("HEADROOM_SNAP_SETTINGS") {
        settings::snap(&page);
        return;
    }
    #[cfg(feature = "test-endpoints")]
    if let Ok(path) = std::env::var("HEADROOM_SNAP_SHARE") {
        windows::snap_share(std::path::Path::new(&path));
        return;
    }
    #[cfg(feature = "test-endpoints")]
    if let Ok(state) = std::env::var("HEADROOM_SNAP_POPUP") {
        windows::snap_popup(&state);
        return;
    }
    #[cfg(feature = "test-endpoints")]
    if let Ok(state) = std::env::var("HEADROOM_SNAP_DASHBOARD") {
        windows::snap_dashboard(&state);
        return;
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
    build_tray(ui_thread::UiThread::at_launch());
    let open_at = move |id: String| {
        let c = ctx();
        open_popup(&c.app, tray_rect(), scale, None);
        // After open_popup, which resets the tab to the Default Tab for ordinary opens.
        c.app.update(move |s, _| at_account(s, id));
    };
    // Test builds: HEADROOM_TEST_NOTIFY_CLICK=<file>: an Account id written to that file is
    // handled as a click on a notification about it (CI cannot click a banner), through the same
    // handler as a real click.
    #[cfg(feature = "test-endpoints")]
    if let Ok(path) = std::env::var("HEADROOM_TEST_NOTIFY_CLICK") {
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(300));
                if let Ok(id) = std::fs::read_to_string(&path) {
                    let _ = std::fs::remove_file(&path);
                    eprintln!("headroom: test notification click");
                    open_at(id.trim().to_owned());
                }
            }
        });
    }
    notices::install(open_at);
    // Test builds: open the Dashboard at launch (dark-mode e2e runs, where the opaque test popup
    // never fades in).
    #[cfg(feature = "test-endpoints")]
    if std::env::var("HEADROOM_OPEN_DASHBOARD").as_deref() == Ok("1") {
        open_dashboard();
    }
    // Test builds: open the popup at launch (Linux e2e runs without a tray host to click).
    #[cfg(feature = "test-endpoints")]
    if std::env::var("HEADROOM_OPEN_POPUP").as_deref() == Ok("1") {
        open_popup(&ctx().app, tray_rect(), SCALE.get().copied().unwrap_or(1.0), None);
    }
    updates::start();
    // The first poll reads at launch, so the Usage Feed exists before the popup first opens.
    app.handle().wake();
    app.run();
    *lock(&ctx().tray) = None;
}

/// After the Settings window saved a change: applies the refresh interval and the Pinned Accounts at
/// once (no restart) and publishes again, so hidden Accounts, labels and thresholds reach
/// the popup, the tray text, notifications and the Usage Feed.
fn settings_changed() {
    let c = ctx();
    let settings = match lock(&c.store).as_ref().map(Store::settings) {
        Some(Ok(s)) => s,
        Some(Err(e)) => return eprintln!("headroom: {e}"),
        None => return,
    };
    let pinned = match lock(&c.store).as_ref() {
        Some(store) => {
            load_view_settings(store);
            pinned_ids(store)
        }
        None => Vec::new(),
    };
    let interval = Duration::from_secs(u64::from(settings.refresh_interval.secs()));
    // The update also redraws the popup and the Dashboard in the new appearance and order.
    c.app.update(move |s, tx| {
        // A pin or unpin shows in the tray title at once, before the round's reads finish.
        s.pinned = pinned;
        let shown = s.snapshot.as_ref().map(|snap| view::without_hidden(snap, &s.hidden));
        s.title_due = shown.as_ref().and_then(|shown| set_tray_titles(shown, &s.pinned));
        if s.interval != interval {
            eprintln!("headroom: refresh every {}s", interval.as_secs());
            s.interval = interval;
            s.next_due = Some(Instant::now() + interval);
            tx.wake_after(interval);
        }
    });
    start_round(Trigger::RefreshNow);
}

#[cfg(test)]
mod tests {
    use super::*;
    use headroom_core::{AccountSnapshot, AccountSource, AccountStatus, Percent, UsageReport, UsageWindow};

    // Requirement (review P1 windows.rs:611; spec "Clicking a notification opens the popup ... at the
    // relevant Account"): after a notification click the popup shows All usage with that Account
    // first, whatever the Default Tab and wherever the Account stood.
    #[hegel::test(test_cases = 200)]
    fn a_notification_opens_all_usage_at_its_account(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let providers = [ProviderId::Claude, ProviderId::Codex, ProviderId::Cursor];
        let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(5));
        let accounts: Vec<AccountSnapshot> = (0..n)
            .map(|i| {
                let provider = providers[tc.draw(gs::integers::<usize>().min_value(0).max_value(2))];
                AccountSnapshot {
                    id: format!("{}:a{i}", provider.key()),
                    provider,
                    source: AccountSource::Detected,
                    label: format!("a{i}"),
                    status: AccountStatus::Ok(UsageReport {
                        reset_credits: None,
                        subscription: None,
                        balances: Vec::new(),
                        windows: vec![UsageWindow {
                            id: "w".into(),
                            label: "Weekly".into(),
                            percent_used: Percent::clamped(10.0).expect("finite"),
                            resets_at: None,
                            duration_secs: None,
                        }],
                    }),
                }
            })
            .collect();
        let pick = accounts[tc.draw(gs::integers::<usize>().min_value(0).max_value(n - 1))]
            .id
            .clone();
        let mut s = init();
        s.snapshot = Some(headroom_core::Snapshot {
            taken_at: UnixTime(1_800_000_000),
            accounts,
        });
        s.tab = None; // what open_popup leaves
        at_account(&mut s, pick.clone());
        let model = popup_model(&s, popup_listed(&s).as_ref());
        assert_eq!(model.tab, headroom_core::display::DefaultTab::AllUsage);
        assert_eq!(model.sections[0].accounts[0].id, pick);
    }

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
}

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
        println!("headroom {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // The 12/24-hour setting is read once here (macOS runs /usr/bin/defaults), not from the first
    // view function that formats a time.
    let h24 = headroom::clock::uses_24h();
    eprintln!("headroom: clock times use {} hours", if h24 { 24 } else { 12 });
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

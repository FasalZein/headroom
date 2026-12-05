//! Headroom: a tray app showing each Account's Usage Windows.
//!
//! Walking skeleton: a tray icon (placeholder art); clicking it opens a borderless popup under
//! the icon (Linux, where `Tray::rect()` is None: the top-right screen corner) that reads the
//! Codex Detected Account's usage and lists it.

// Windows release builds are GUI-subsystem: no console window opens behind the tray app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod place;
mod view;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use headroom::keychain::{BUNDLE_ID, system_store};
use headroom_core::{
    AccountId, AccountKey, AccountRecord, AccountSnapshot, AccountSource, AccountStatus, ApiKeyProvider,
    DetectedAccount, Provider, ProviderId, SecretStore, Snapshot, Store, TokenRecord, UnixTime,
};
use headroom_providers::copilot::{self, GitHubHost};
use headroom_providers::cursor::{BrowserSignIn, PollOutcome};
use headroom_providers::device_code::SystemClock;
use headroom_providers::{
    ClaudeProvider, CodexProvider, CopilotProvider, CursorProvider, DirectTransport, OllamaProvider,
    OpenRouterProvider, ZaiProvider,
};
use rune::tok::{self, space, type_};
use rune::{
    Align, App, AppHandle, AppSpec, Cx, DisplayTarget, El, OverlayPlacement, ResizeAnchor, ScreenEdge, Tray, TrayEvent,
    TrayIcon, TrayItem, TraySpec, WindowOptions, col, text,
};

const POPUP_WIDTH: f32 = 360.0;
/// The popup's height in points before its content is laid out (the AppSpec size).
const POPUP_HEIGHT: f32 = 200.0;

struct Popup {
    /// The last Snapshot: loaded from the state store at launch, replaced by each read.
    snapshot: Option<Snapshot>,
    /// A read is running; the Snapshot shown is the previous one.
    reading: bool,
    /// Accounts the user hid (state store); left out of the popup.
    hidden: Vec<AccountId>,
    /// The state of a running or finished in-app sign-in, shown at the top of the popup.
    sign_in: Option<String>,
}

/// What the state store held at launch, for `AppSpec::init` (a plain fn).
static AT_LAUNCH: OnceLock<(Option<Snapshot>, Vec<AccountId>)> = OnceLock::new();

type SharedStore = Arc<Mutex<Option<Store>>>;

fn init() -> Popup {
    let (snapshot, hidden) = AT_LAUNCH.get().cloned().unwrap_or_default();
    Popup {
        snapshot,
        reading: false,
        hidden,
        sign_in: None,
    }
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
    let t = tok::theme(cx.system_dark());
    let mut list = col()
        .key("popup")
        .w_full()
        .fill(t.bg)
        .px(space::S3)
        .py(space::S3)
        .gap(space::S2)
        .child(text("Headroom").key("title").font(type_::TITLE).color(t.text));
    if let Some(line) = &s.sign_in {
        list = list.child(text(line.clone()).key("sign-in").font(type_::BODY).color(t.text));
    }
    if let Some(line) = view::last_read_line(s.snapshot.as_ref(), s.reading) {
        list = list.child(text(line).key("last-read").font(type_::BODY).color(t.text));
    }
    let shown = s.snapshot.as_ref().map(|snap| view::without_hidden(snap, &s.hidden));
    for (i, line) in view::lines(shown.as_ref(), now()).into_iter().enumerate() {
        list = list.child(text(line).key(format!("line-{i}")).font(type_::BODY).color(t.text));
    }
    list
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

fn claude() -> ClaudeProvider {
    let provider = ClaudeProvider::from_env();
    #[cfg(feature = "test-endpoints")]
    let provider = match std::env::var("HEADROOM_CLAUDE_BASE_URL") {
        Ok(url) => provider.with_base_url(url),
        Err(_) => provider,
    };
    provider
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
fn add_claude_account(app: AppHandle<Popup>, store: SharedStore) {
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
                if let Some(store) = store.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
                    && let Err(e) = store.save_account(&account)
                {
                    eprintln!("headroom: Claude account not saved: {e}");
                }
                eprintln!("headroom: Claude account signed in: {}", account.id);
                refresh(app, store);
            }
            Err(e) => eprintln!("headroom: Claude sign-in failed: {e}"),
        }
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

/// Reads every Account off the UI thread, writes the Usage Feed and hands the Snapshot to the popup.
/// Stores it in the state store; the previous Snapshot stays shown, marked as reading, until then.
fn refresh(app: AppHandle<Popup>, store: SharedStore) {
    app.update(|s, _| s.reading = true);
    std::thread::spawn(move || {
        let codex = codex();
        let cursor = cursor();
        let copilot = CopilotProvider::from_env();
        let openrouter = openrouter();
        let claude = claude();
        let providers: [&dyn Provider; 5] = [&codex, &cursor, &copilot, &openrouter, &claude];
        let http = DirectTransport::new();
        let mut snapshot = Snapshot::read_all(&providers, &http, now());
        let signed_in = store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(signed_in_accounts)
            .unwrap_or_default();
        read_signed_in(&mut snapshot, &signed_in, &http);
        let claude_signed =
            headroom::signed_in::read_claude_accounts(&signed_in, &claude, &http, &system_store(), now());
        // The same Account through two Account Sources shows once, the in-app sign-in first.
        snapshot
            .accounts
            .retain(|a| !claude_signed.iter().any(|s| s.id == a.id));
        snapshot.accounts.extend(claude_signed);
        for a in &snapshot.accounts {
            eprintln!("headroom: {} account: {}", a.provider.name(), status_word(&a.status));
        }
        write_feed(&snapshot);
        let mut hidden = Vec::new();
        if let Some(store) = store.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            match store.record_read(&snapshot) {
                Ok(()) => eprintln!("headroom: stored Snapshot taken at {}", snapshot.taken_at.0),
                Err(e) => eprintln!("headroom: {e}"),
            }
            hidden = hidden_ids(store);
        }
        app.update(move |s, _| {
            s.snapshot = Some(snapshot);
            s.reading = false;
            s.hidden = hidden;
        });
    });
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
fn read_signed_in(snapshot: &mut Snapshot, accounts: &[AccountRecord], http: &DirectTransport) {
    for account in accounts {
        let status = match account.provider {
            ProviderId::Copilot => match keychain_record(&account.id) {
                Ok(record) => {
                    let login = DetectedAccount {
                        provider: ProviderId::Copilot,
                        label: account.label.clone(),
                        provider_account_id: record.provider_account_id.clone(),
                        source: format!("keychain:{BUNDLE_ID}/{}", account.id).into(),
                        access_token: record.access_token,
                        expires_at: record.expires_at,
                    };
                    match copilot::read_usage(&login, http, now()) {
                        Ok(report) => AccountStatus::Ok(report),
                        Err(e) => AccountStatus::Failed(e),
                    }
                }
                Err(reason) => AccountStatus::Failed(headroom_core::ProviderError::LoginBroken {
                    provider: account.provider,
                    reason,
                }),
            },
            ProviderId::Ollama | ProviderId::OpenRouter | ProviderId::Zai => match keychain_record(&account.id) {
                Ok(record) => {
                    let provider: Box<dyn ApiKeyProvider> = match account.provider {
                        ProviderId::Ollama => Box::new(OllamaProvider::new()),
                        ProviderId::OpenRouter => Box::new(OpenRouterProvider::with_env_key(None)),
                        _ => Box::new(ZaiProvider::new()),
                    };
                    match provider.read_with_key(&record.access_token, http, now()) {
                        Ok(read) => AccountStatus::Ok(read.report),
                        Err(e) => AccountStatus::Failed(e),
                    }
                }
                Err(reason) => AccountStatus::Failed(headroom_core::ProviderError::LoginBroken {
                    provider: account.provider,
                    reason,
                }),
            },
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
        snapshot.accounts.retain(|a| a.id != account.id.as_str());
        snapshot.accounts.push(AccountSnapshot {
            id: account.id.as_str().to_owned(),
            provider: account.provider,
            source: AccountSource::SignedIn,
            label: account.label.clone(),
            status,
        });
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
fn sign_in_copilot(app: AppHandle<Popup>, store: SharedStore, tray: Arc<Mutex<Option<Tray>>>) {
    let set_tray_title = {
        let tray = tray.clone();
        move |title: &str| {
            if let Some(t) = tray.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                t.set_title(title);
            }
        }
    };
    app.update(|s, _| s.sign_in = Some("GitHub Copilot: starting sign-in…".into()));
    app.open();
    std::thread::spawn(move || {
        let host = GitHubHost::GitHub;
        let http = DirectTransport::new();
        let shown = app.clone();
        let title = set_tray_title.clone();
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
            Ok(signed) => match save_signed_in(&store, &signed) {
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
        refresh(app, store);
    });
}

/// Writes the token record to the keychain, then the Account to the state store.
fn save_signed_in(store: &SharedStore, signed: &copilot::SignedIn) -> Result<AccountId, String> {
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
    let guard = store.lock().unwrap_or_else(|e| e.into_inner());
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
        headroom_core::AccountStatus::Ok(r) => {
            format!("ok, {} Usage Windows, {} balances", r.windows.len(), r.balances.len())
        }
        headroom_core::AccountStatus::Failed(e) => format!("{e}"),
        headroom_core::AccountStatus::Unreadable(e) => format!("{e}"),
    }
}

fn open_popup(app: &AppHandle<Popup>, store: &SharedStore, rect: Option<[i32; 4]>, scale: f32) {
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
    refresh(app.clone(), store.clone());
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
    let at_launch = match &store {
        Some(s) => {
            let last = s.last_snapshot().unwrap_or_else(|e| {
                eprintln!("headroom: {e}");
                None
            });
            if let Some(snap) = &last {
                eprintln!("headroom: loaded last Snapshot taken at {}", snap.taken_at.0);
            }
            (last, hidden_ids(s))
        }
        None => (None, Vec::new()),
    };
    AT_LAUNCH
        .set(at_launch)
        .unwrap_or_else(|_| unreachable!("AT_LAUNCH is set once, in main"));
    let store: SharedStore = Arc::new(Mutex::new(store));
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
    let handle = app.handle();
    let slot: Arc<Mutex<Option<Tray>>> = Arc::new(Mutex::new(None));
    let tray_slot = slot.clone();
    let tray_store = store.clone();
    let sign_in_tray = slot.clone();
    let spec = TraySpec::new(BUNDLE_ID, "Headroom", tray_icon())
        .tooltip("Headroom")
        .menu(vec![
            TrayItem::action("open", "Open Headroom"),
            TrayItem::Separator,
            TrayItem::action("add-claude", "Add account: Claude"),
            TrayItem::action("signin-cursor", "Add account: Grok Build (Cursor)"),
            TrayItem::action("add:copilot", "Add account: GitHub Copilot"),
            TrayItem::Separator,
            TrayItem::action("quit", "Quit"),
        ]);
    let tray = Tray::new(spec, move |event| match event {
        TrayEvent::Menu(id) if id == "quit" => handle.quit(),
        TrayEvent::Menu(id) if id == "signin-cursor" => sign_in_cursor(),
        TrayEvent::Menu(id) if id == "add:copilot" => {
            sign_in_copilot(handle.clone(), tray_store.clone(), sign_in_tray.clone());
        }
        TrayEvent::Menu(id) if id == "add-claude" => add_claude_account(handle.clone(), tray_store.clone()),
        TrayEvent::Activate { .. } | TrayEvent::Menu(_) => {
            let rect = tray_slot
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .and_then(Tray::rect);
            open_popup(&handle, &tray_store, rect, scale);
        }
        _ => {}
    });
    match tray {
        Ok(tray) => {
            eprintln!("headroom: tray icon shown, rect {:?}", tray.rect());
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(tray);
        }
        Err(e) => eprintln!("headroom: tray unavailable: {e}"),
    }
    // One read at launch, so the Usage Feed exists while the app runs before the popup first opens.
    refresh(app.handle(), store.clone());
    app.run();
    drop(slot.lock().unwrap_or_else(|e| e.into_inner()).take());
}

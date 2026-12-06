//! In-app updates (ADR 0005): the one [`UpdateState`] of this process, stepped only by [`send`]; effects run on
//! worker threads and feed their results back through [`send`].

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use headroom_core::store::UpdatePrefs;
use headroom_core::update::{
    self, Channel, Downloaded, Effect, Event, Install, Offer, TrustKey, UpdateState, Verified, Version,
};
use headroom_providers::DirectTransport;

use crate::view::{UpdateActions, UpdateView};
use crate::{ctx, lock, settings};

static STATE: Mutex<UpdateState> = Mutex::new(UpdateState::Idle);
/// The last finished check's outcome for Settings ("Up to date", a failure).
static LAST_CHECK: Mutex<Option<String>> = Mutex::new(None);
static DOWNLOADED: Mutex<Option<Downloaded>> = Mutex::new(None);
static VERIFIED: Mutex<Option<Verified>> = Mutex::new(None);

pub const ACTIONS: UpdateActions = UpdateActions {
    install: || send(Event::Install),
    later: || send(Event::Later),
    skip: || send(Event::Skip),
    notes: open_notes,
};

/// The update row, if an update is offered.
pub fn view() -> Option<UpdateView> {
    crate::view::update_view(&lock(&STATE))
}

/// Settings' status line: checking, the last check's outcome.
pub fn status_line() -> Option<String> {
    if matches!(*lock(&STATE), UpdateState::Checking) {
        return Some("Checking…".to_owned());
    }
    lock(&LAST_CHECK).clone()
}

/// Checks at launch and every [`update::CHECK_EVERY_SECS`].
pub fn start() {
    let Some(install) = this_install() else {
        eprintln!("headroom: updates: not a packaged install, no update checks");
        return;
    };
    eprintln!(
        "headroom: updates: {install:?}, release key set: {}",
        matches!(key(), TrustKey::Key(_))
    );
    channel();
    std::thread::spawn(|| {
        loop {
            send(Event::Check);
            std::thread::sleep(Duration::from_secs(update::CHECK_EVERY_SECS));
        }
    });
}

/// The one write path of the update lifecycle.
pub fn send(event: Event) {
    let effects = {
        let mut s = lock(&STATE);
        let (next, effects) = update::step(&s, event);
        eprintln!("headroom: updates: {} -> {}", name(&s), name(&next));
        *s = next;
        effects
    };
    for e in effects {
        run(e);
    }
    redraw();
}

fn name(s: &UpdateState) -> &'static str {
    match s {
        UpdateState::Idle => "idle",
        UpdateState::Checking => "checking",
        UpdateState::Available(_) => "available",
        UpdateState::Downloading(_) => "downloading",
        UpdateState::Verifying(_) => "verifying",
        UpdateState::Ready(_) => "ready",
        UpdateState::Installing(_) => "installing",
        UpdateState::Failed { .. } => "failed",
    }
}

fn redraw() {
    if let Some(c) = crate::CTX.get() {
        c.app.update(|_, _| {});
    }
    settings::refresh(None);
}

fn prefs() -> UpdatePrefs {
    let c = ctx();
    let store = lock(&c.store);
    match store.as_ref().map(|s| s.update_prefs()) {
        Some(Ok(p)) => p,
        Some(Err(e)) => {
            eprintln!("headroom: updates: {e}");
            UpdatePrefs::default()
        }
        None => UpdatePrefs::default(),
    }
}

/// Saves the channel (Settings → General) and checks again.
pub fn set_channel(channel: Channel) -> Result<(), String> {
    {
        let c = ctx();
        let store = lock(&c.store);
        let store = store.as_ref().ok_or("the state store is not open")?;
        let mut p = store.update_prefs().map_err(|e| e.to_string())?;
        p.channel = channel;
        store.save_update_prefs(&p).map_err(|e| e.to_string())?;
    }
    *lock(&CHANNEL) = Some(channel);
    send(Event::Check);
    Ok(())
}

static CHANNEL: Mutex<Option<Channel>> = Mutex::new(None);

/// The saved channel (cached: Settings draws it without the store lock).
pub fn channel() -> Channel {
    *lock(&CHANNEL).get_or_insert_with(|| prefs().channel)
}

fn key() -> TrustKey {
    #[cfg(feature = "test-endpoints")]
    if let Ok(k) = std::env::var("HEADROOM_TEST_UPDATE_PUBKEY") {
        return TrustKey::from_config(&k);
    }
    TrustKey::embedded()
}

fn releases_url() -> String {
    #[cfg(feature = "test-endpoints")]
    if let Ok(u) = std::env::var("HEADROOM_TEST_RELEASES_URL") {
        return u;
    }
    update::RELEASES_URL.to_owned()
}

fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or_else(|| unreachable!("the crate version is a version"))
}

fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" }
}

/// How this process was installed; none for a development binary.
fn this_install() -> Option<Install> {
    #[cfg(feature = "test-endpoints")]
    if std::env::var_os("HEADROOM_TEST_RELEASES_URL").is_some() {
        return Some(Install::MacApp);
    }
    let exe = std::env::current_exe().ok()?;
    if cfg!(target_os = "macos") {
        app_bundle(&exe).map(|_| Install::MacApp)
    } else if cfg!(windows) {
        let programs = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("Programs")
            .join("Headroom");
        exe.starts_with(programs).then_some(Install::WindowsMsi)
    } else if std::env::var_os("APPIMAGE").is_some() {
        Some(Install::LinuxAppImage { arch: arch() })
    } else {
        Some(Install::LinuxTarball { arch: arch() })
    }
}

/// The Headroom.app around a macOS executable (…/Headroom.app/Contents/MacOS/headroom).
fn app_bundle(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

fn shown_offer() -> Option<Offer> {
    lock(&STATE).shown_offer().cloned()
}

fn open_notes() {
    let Some(o) = shown_offer() else { return };
    if let Some(c) = crate::CTX.get() {
        c.app.update(move |_, tx| {
            if let Err(e) = tx.open_url(&o.notes_url) {
                eprintln!("headroom: updates: cannot open {}: {e}", o.notes_url);
            }
        });
    }
}

fn run(effect: Effect) {
    match effect {
        Effect::StartCheck => {
            std::thread::spawn(|| {
                let Some(install) = this_install() else {
                    return send(Event::Checked(Ok(None)));
                };
                let p = prefs();
                let http = DirectTransport::new();
                let found = update::check(
                    &http,
                    &releases_url(),
                    &current(),
                    p.channel,
                    p.skipped.as_ref(),
                    install,
                    &key(),
                )
                .map_err(|e| e.to_string());
                *lock(&LAST_CHECK) = Some(match &found {
                    Ok(Some(o)) => format!("{} is available.", o.version),
                    Ok(None) => format!("Headroom {} is up to date.", current()),
                    Err(e) => e.clone(),
                });
                send(Event::Checked(found));
            });
        }
        Effect::StartDownload(o) => {
            std::thread::spawn(move || {
                let r = match &o.files {
                    Some(f) => update::download(&DirectTransport::for_downloads(), f, &key()),
                    None => Err(update::UpdateError::NotListed(o.version.to_string())),
                };
                send(Event::Downloaded(
                    r.map(|d| *lock(&DOWNLOADED) = Some(d)).map_err(|e| e.to_string()),
                ));
            });
        }
        Effect::StartVerify(_) => {
            std::thread::spawn(|| {
                let r = match lock(&DOWNLOADED).take() {
                    Some(d) => d
                        .verify(&key())
                        .map(|v| *lock(&VERIFIED) = Some(v))
                        .map_err(|e| e.to_string()),
                    None => Err("no download to verify".to_owned()),
                };
                send(Event::Verified(r));
            });
        }
        Effect::StartInstall(_) => {
            std::thread::spawn(|| {
                let r = match (lock(&VERIFIED).take(), this_install()) {
                    (Some(v), Some(i)) => install(&v, i),
                    _ => Err("nothing verified to install".to_owned()),
                };
                let ok = r.is_ok();
                send(Event::Installed(r));
                if ok {
                    // The relaunch waits for this process to end.
                    std::process::exit(0);
                }
            });
        }
        Effect::SaveSkipped(v) => {
            let c = ctx();
            let store = lock(&c.store);
            if let Some(store) = store.as_ref() {
                let saved = store.update_prefs().and_then(|mut p| {
                    p.skipped = Some(v);
                    store.save_update_prefs(&p)
                });
                if let Err(e) = saved {
                    eprintln!("headroom: updates: skip not saved: {e}");
                }
            }
        }
    }
}

/// Replaces this install with the verified file and starts the relaunch. Ok: the caller exits.
fn install(v: &Verified, install: Install) -> Result<(), String> {
    let io = |what: &str, e: std::io::Error| format!("{what}: {e}");
    match install {
        Install::MacApp => {
            let exe = std::env::current_exe().map_err(|e| io("find Headroom", e))?;
            let app = app_bundle(&exe).ok_or("Headroom is not running from an .app")?;
            let parent = app.parent().ok_or("the .app has no folder")?;
            // Staged next to the .app, so the swap is two renames on one volume.
            let stage = parent.join(".headroom-update");
            let _ = std::fs::remove_dir_all(&stage);
            std::fs::create_dir_all(&stage).map_err(|e| io("create the staging folder", e))?;
            let zip = stage.join(v.name());
            std::fs::write(&zip, v.bytes()).map_err(|e| io("write the download", e))?;
            let out = std::process::Command::new("/usr/bin/ditto")
                .args(["-x", "-k"])
                .arg(&zip)
                .arg(&stage)
                .status()
                .map_err(|e| io("run ditto", e))?;
            if !out.success() {
                return Err(format!("ditto could not unpack {}: {out}", v.name()));
            }
            let new = stage.join("Headroom.app");
            if !new.is_dir() {
                return Err(format!("{} holds no Headroom.app", v.name()));
            }
            let old = stage.join("Headroom-old.app");
            std::fs::rename(&app, &old).map_err(|e| io("move the old app aside", e))?;
            if let Err(e) = std::fs::rename(&new, &app) {
                let _ = std::fs::rename(&old, &app);
                return Err(io("move the new app in place", e));
            }
            relaunch(std::process::Command::new("/bin/sh").arg("-c").arg(format!(
                "sleep 1; rm -rf '{}'; /usr/bin/open -n '{}'",
                stage.display(),
                app.display()
            )))
        }
        Install::WindowsMsi => {
            let exe = std::env::current_exe().map_err(|e| io("find Headroom", e))?;
            let msi = std::env::temp_dir().join(v.name());
            std::fs::write(&msi, v.bytes()).map_err(|e| io("write the download", e))?;
            // Per-user msi: no elevation. It waits for this process to end, then starts the new app.
            relaunch(std::process::Command::new("cmd").args(["/C"]).arg(format!(
                "timeout /t 2 /nobreak >nul & msiexec /i \"{}\" /qn /norestart & start \"\" \"{}\"",
                msi.display(),
                exe.display()
            )))
        }
        Install::LinuxAppImage { .. } => {
            let path = PathBuf::from(std::env::var_os("APPIMAGE").ok_or("APPIMAGE is not set")?);
            replace_file(&path, v.bytes())?;
            relaunch(&mut std::process::Command::new(&path))
        }
        Install::LinuxTarball { .. } => Err("a .tar.gz install is updated by hand".to_owned()),
    }
}

/// Writes `bytes` next to `path` (mode 0755) and renames it over `path`.
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let new = path.with_extension("update");
    std::fs::write(&new, bytes).map_err(|e| format!("write {}: {e}", new.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("make {} executable: {e}", new.display()))?;
    }
    std::fs::rename(&new, path).map_err(|e| format!("replace {}: {e}", path.display()))
}

fn relaunch(cmd: &mut std::process::Command) -> Result<(), String> {
    cmd.spawn().map(|_| ()).map_err(|e| format!("relaunch: {e}"))
}

#[cfg(test)]
mod tests {
    use super::replace_file;

    // Requirement: the AppImage update replaces the file in place, executable, leaving no staging file.
    #[test]
    fn replace_file_swaps_contents_in_place() {
        let dir = std::env::temp_dir().join(format!("headroom-replace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("Headroom.AppImage");
        std::fs::write(&path, b"old").expect("old file");
        replace_file(&path, b"new").expect("replace");
        assert_eq!(std::fs::read(&path).expect("read"), b"new");
        assert!(!path.with_extension("update").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777,
                0o755
            );
        }
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}

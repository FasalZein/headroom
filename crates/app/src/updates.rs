//! In-app updates (ADR 0005): the one [`Updater`] of this process, stepped only by [`send`]; effects run on
//! worker threads and feed their results back through [`send`], tagged with the generation they belong to.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use headroom_core::update::{
    self, Channel, Downloaded, Effect, Event, Gen, Install, TrustKey, Updater, Verified, Version,
};
use headroom_providers::DirectTransport;

use crate::view::{UpdateActions, UpdateView};
use crate::{ctx, lock, settings};

static UPDATER: Mutex<Option<Updater>> = Mutex::new(None);
/// The last current check's outcome for Settings ("Up to date", a failure).
static LAST_CHECK: Mutex<Option<String>> = Mutex::new(None);
/// The download and the verified bytes of one generation; an effect of another generation never takes them.
static DOWNLOADED: Mutex<Option<(Gen, Downloaded)>> = Mutex::new(None);
static VERIFIED: Mutex<Option<(Gen, Verified)>> = Mutex::new(None);

/// The row's buttons; each carries the generation of the row it was drawn on.
pub const ACTIONS: UpdateActions = UpdateActions {
    install: |g| send(Event::Install(g)),
    later: |g| send(Event::Later(g)),
    skip: |g| send(Event::Skip(g)),
    notes: open_notes,
};

/// The update row, if an update is offered.
pub fn view() -> Option<UpdateView> {
    lock(&UPDATER).as_ref().and_then(crate::view::update_view)
}

/// Settings' status line: checking, the last check's outcome.
pub fn status_line() -> Option<String> {
    if lock(&UPDATER)
        .as_ref()
        .is_some_and(|u| matches!(u.phase(), update::UpdateState::Checking))
    {
        return Some("Checking…".to_owned());
    }
    lock(&LAST_CHECK).clone()
}

/// A packaged build: the release workflow and the package scripts build with HEADROOM_PACKAGED set. A
/// development binary never checks.
fn packaged() -> bool {
    #[cfg(feature = "test-endpoints")]
    if std::env::var_os("HEADROOM_TEST_RELEASES_URL").is_some() {
        return true;
    }
    option_env!("HEADROOM_PACKAGED").is_some()
}

/// Loads the preferences into the lifecycle; a packaged build checks at launch and every
/// [`update::CHECK_EVERY_SECS`].
pub fn start() {
    let p = {
        let c = ctx();
        let store = lock(&c.store);
        match store.as_ref().map(|s| s.update_prefs()) {
            Some(Ok(p)) => p,
            Some(Err(e)) => {
                eprintln!("headroom: updates: preferences not read, using stable: {e}");
                Default::default()
            }
            None => Default::default(),
        }
    };
    let packaged = packaged();
    *lock(&UPDATER) = Some(Updater::new(p.channel, p.skipped, packaged));
    if !packaged {
        eprintln!("headroom: updates: a development build, no update checks");
        return;
    }
    eprintln!(
        "headroom: updates: {:?}, release key set: {}",
        this_install(),
        matches!(key(), TrustKey::Key(_))
    );
    std::thread::spawn(|| {
        loop {
            send(Event::Check);
            std::thread::sleep(Duration::from_secs(update::CHECK_EVERY_SECS));
        }
    });
}

/// The one write path of the update lifecycle. Preference writes run under the lifecycle lock, so the store sees
/// them in the order the machine took them.
pub fn send(event: Event) {
    let effects = {
        let mut u = lock(&UPDATER);
        let Some(u) = u.as_mut() else { return };
        let before = u.clone();
        let effects = u.step(event);
        if *u == before {
            return;
        }
        log_outcome(before.phase(), u.phase());
        let (save, work): (Vec<_>, Vec<_>) = effects
            .into_iter()
            .partition(|e| matches!(e, Effect::SaveSkipped(_) | Effect::SaveChannel(_)));
        for e in save {
            persist(e);
        }
        work
    };
    for e in effects {
        run(e);
    }
    redraw();
}

/// Outcomes for the log: an offer shown, a failure.
fn log_outcome(before: &update::UpdateState, after: &update::UpdateState) {
    use update::UpdateState as S;
    match after {
        S::Available(o) if !matches!(before, S::Available(_)) => {
            eprintln!("headroom: updates: offer {} (blocker: {:?})", o.version, o.blocker);
        }
        S::Failed { reason, .. } => eprintln!("headroom: updates: failed: {reason}"),
        S::Idle if matches!(before, S::Checking) => eprintln!("headroom: updates: no update offered"),
        _ => {}
    }
}

/// Redraws the popup and the Settings window from the lifecycle; never reloads Settings' data (an unsaved edit
/// there survives).
fn redraw() {
    if let Some(c) = crate::CTX.get() {
        c.app.update(|_, _| {});
    }
    settings::redraw();
}

/// Settings → General chose a channel.
pub fn set_channel(channel: Channel) {
    send(Event::SetChannel(channel));
}

/// The channel the lifecycle follows.
pub fn channel() -> Channel {
    lock(&UPDATER).as_ref().map_or(Channel::Stable, Updater::channel)
}

/// Check now.
pub fn check_now() {
    send(Event::Check);
}

fn persist(e: Effect) {
    let c = ctx();
    let store = lock(&c.store);
    let Some(store) = store.as_ref() else { return };
    let r = match &e {
        Effect::SaveSkipped(v) => store.save_skipped_version(Some(v)),
        Effect::SaveChannel(ch) => store.save_update_channel(*ch),
        _ => return,
    };
    if let Err(err) = r {
        eprintln!("headroom: updates: {e:?} not saved: {err}");
        *lock(&LAST_CHECK) = Some(format!("Update preference not saved: {err}"));
    }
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

/// This binary's version: the release tag's version when the build had one (pre-release suffix included).
pub fn current() -> Version {
    update::build_version(env!("CARGO_PKG_VERSION"), option_env!("HEADROOM_RELEASE_VERSION"))
        .unwrap_or_else(|e| panic!("headroom: the build version: {e}"))
}

fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" }
}

/// How this process was installed; none when it cannot tell.
fn this_install() -> Option<Install> {
    #[cfg(feature = "test-endpoints")]
    if std::env::var_os("HEADROOM_TEST_RELEASES_URL").is_some() && std::env::var_os("HEADROOM_TEST_INSTALL").is_none() {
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

/// Release notes of the row drawn for `g`; nothing when another offer is shown now.
fn open_notes(g: Gen) {
    let url = lock(&UPDATER)
        .as_ref()
        .filter(|u| u.generation() == g)
        .and_then(|u| u.phase().shown_offer().map(|o| o.notes_url.clone()));
    let Some(url) = url else { return };
    if let Some(c) = crate::CTX.get() {
        c.app.update(move |_, tx| {
            if let Err(e) = tx.open_url(&url) {
                eprintln!("headroom: updates: cannot open {url}: {e}");
            }
        });
    }
}

fn is_current(g: Gen) -> bool {
    lock(&UPDATER).as_ref().is_some_and(|u| u.generation() == g)
}

fn run(effect: Effect) {
    match effect {
        Effect::StartCheck {
            generation,
            channel,
            skipped,
        } => {
            std::thread::spawn(move || {
                let Some(install) = this_install() else {
                    return send(Event::Checked {
                        generation,
                        result: Ok(None),
                    });
                };
                let found = update::check(
                    &DirectTransport::new(),
                    &releases_url(),
                    &current(),
                    channel,
                    skipped.as_ref(),
                    install,
                    &key(),
                )
                .map_err(|e| e.to_string());
                if is_current(generation) {
                    *lock(&LAST_CHECK) = Some(match &found {
                        Ok(Some(o)) => format!("{} is available.", o.version),
                        Ok(None) => format!("Headroom {} is up to date.", current()),
                        Err(e) => e.clone(),
                    });
                }
                send(Event::Checked {
                    generation,
                    result: found,
                });
            });
        }
        Effect::StartDownload { generation, offer } => {
            std::thread::spawn(move || {
                let r = match &offer.files {
                    Some(f) => update::download(&DirectTransport::for_downloads(), f, &key()),
                    None => Err(update::UpdateError::NotListed(offer.version.to_string())),
                };
                let result = r
                    .map(|d| *lock(&DOWNLOADED) = Some((generation, d)))
                    .map_err(|e| e.to_string());
                send(Event::Downloaded { generation, result });
            });
        }
        Effect::StartVerify { generation } => {
            std::thread::spawn(move || {
                let taken = lock(&DOWNLOADED).take();
                let result = match taken {
                    Some((g, d)) if g == generation => d
                        .verify(&key())
                        .map(|v| *lock(&VERIFIED) = Some((generation, v)))
                        .map_err(|e| e.to_string()),
                    _ => Err("no download of this offer to verify".to_owned()),
                };
                send(Event::Verified { generation, result });
            });
        }
        Effect::StartInstall { generation } => {
            std::thread::spawn(move || {
                let taken = lock(&VERIFIED).take();
                let result = match (taken, this_install()) {
                    (Some((g, v)), Some(i)) if g == generation => install(&v, i),
                    _ => Err("nothing verified for this offer".to_owned()),
                };
                let ok = result.is_ok();
                send(Event::Installed { generation, result });
                if ok {
                    // The helper waits for this process to end (its stdin closes), then installs and relaunches.
                    std::process::exit(0);
                }
            });
        }
        Effect::SaveSkipped(_) | Effect::SaveChannel(_) => persist(effect),
    }
}

// ---- Install handoff -------------------------------------------------------------------------------------------

fn unique_name(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{prefix}-{}-{nanos}", std::process::id())
}

/// A directory another user could swap files in is refused: it must be owned by this user (or root, as
/// /Applications) and not writable by others.
#[cfg(unix)]
pub(crate) fn check_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    let me = rustix::process::geteuid().as_raw();
    if m.uid() != me && m.uid() != 0 {
        return Err(format!("{} belongs to another user (uid {})", dir.display(), m.uid()));
    }
    if m.mode() & 0o002 != 0 {
        return Err(format!("{} is writable by every user", dir.display()));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn check_dir(_dir: &Path) -> Result<(), String> {
    Ok(())
}

/// A new staging directory in `parent`: created exclusively (never an existing one), mode 0700.
pub(crate) fn private_stage(parent: &Path) -> Result<PathBuf, String> {
    check_dir(parent)?;
    let dir = parent.join(unique_name(".headroom-update"));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// Writes `bytes` to a new file (exclusive create, mode `mode`), synced to disk.
pub(crate) fn write_new(path: &Path, bytes: &[u8], #[allow(unused)] mode: u32) -> Result<(), String> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(mode);
    }
    let mut f = o.open(path).map_err(|e| format!("create {}: {e}", path.display()))?;
    f.write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(|e| format!("write {}: {e}", path.display()))
}

fn update_log() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Headroom"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Logs/Headroom"))
    } else {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state/headroom"))
    };
    base.unwrap_or_else(std::env::temp_dir).join("update.log")
}

/// Replaces this install with the verified bytes and starts the helper. Ok: the caller exits.
fn install(v: &Verified, install: Install) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("find Headroom: {e}"))?;
    match install {
        Install::MacApp => {
            let app = app_bundle(&exe).ok_or("Headroom is not running from an .app")?;
            let parent = app.parent().ok_or("the .app has no folder")?;
            // Staged next to the .app (one volume, so the swap is one atomic exchange), in a private new folder.
            let stage = private_stage(parent)?;
            let zip = stage.join(v.name());
            write_new(&zip, v.bytes(), 0o600)?;
            let unpacked = stage.join("unpacked");
            let out = std::process::Command::new("/usr/bin/ditto")
                .args(["-x", "-k"])
                .arg(&zip)
                .arg(&unpacked)
                .status()
                .map_err(|e| format!("run ditto: {e}"))?;
            if !out.success() {
                return Err(format!("ditto could not unpack {}: {out}", v.name()));
            }
            let new = unpacked.join("Headroom.app");
            real_bundle(&new).map_err(|e| format!("{}: {e}", v.name()))?;
            spawn_helper(
                &exe,
                &[
                    "mac".into(),
                    app.into_os_string(),
                    new.into_os_string(),
                    stage.into_os_string(),
                ],
            )
        }
        Install::WindowsMsi => {
            let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?)
                .join("Headroom")
                .join("updates");
            std::fs::create_dir_all(&base).map_err(|e| format!("create {}: {e}", base.display()))?;
            let stage = private_stage(&base)?;
            let msi = stage.join(v.name());
            write_new(&msi, v.bytes(), 0o600)?;
            // The helper runs from a copy, so msiexec can replace the installed headroom.exe.
            let helper = stage.join("headroom-update.exe");
            std::fs::copy(&exe, &helper).map_err(|e| format!("copy the update helper: {e}"))?;
            spawn_helper(
                &helper,
                &[
                    "msi".into(),
                    msi.into_os_string(),
                    update::sha256_hex(v.bytes()).into(),
                    exe.into_os_string(),
                ],
            )
        }
        Install::LinuxAppImage { .. } => {
            let path = PathBuf::from(std::env::var_os("APPIMAGE").ok_or("APPIMAGE is not set")?);
            replace_file(&path, v.bytes())?;
            std::process::Command::new(&path)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("installed, but the relaunch failed: {e}"))
        }
        Install::LinuxTarball { .. } => Err("a .tar.gz install is updated by hand".to_owned()),
    }
}

/// A real Headroom.app (no symlink) with its executable.
fn real_bundle(app: &Path) -> Result<(), String> {
    let m = std::fs::symlink_metadata(app).map_err(|_| "holds no Headroom.app".to_owned())?;
    let exe = std::fs::symlink_metadata(app.join("Contents/MacOS/Headroom"));
    if !m.is_dir() || !exe.is_ok_and(|e| e.is_file()) {
        return Err("Headroom.app is not a bundle with Contents/MacOS/Headroom".to_owned());
    }
    Ok(())
}

/// Starts `helper --update-helper <args…>` with native arguments (no shell). Its stdin is a pipe only this process
/// holds: it reaches end of file when this process has exited.
fn spawn_helper(helper: &Path, args: &[std::ffi::OsString]) -> Result<(), String> {
    let child = std::process::Command::new(helper)
        .arg("--update-helper")
        .args(args)
        .arg(update_log())
        .arg(std::process::id().to_string())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("start the update helper: {e}"))?;
    // Keep the write end open until exit.
    std::mem::forget(child);
    Ok(())
}

/// Writes `bytes` to a new private sibling of `path` (exclusive create: an existing file is never touched),
/// makes it executable and renames it over `path`.
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no folder", path.display()))?;
    check_dir(dir)?;
    let name = path
        .file_name()
        .map_or("headroom".into(), |n| n.to_string_lossy().into_owned());
    let new = dir.join(unique_name(&format!(".{name}.update")));
    write_new(&new, bytes, 0o700)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("make {} executable: {e}", new.display()))?;
    }
    std::fs::rename(&new, path).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        format!("replace {}: {e}", path.display())
    })
}

// ---- The helper process (`headroom --update-helper …`) ---------------------------------------------------------

/// Runs the helper: waits for the app to exit, installs, relaunches only on success, and logs every step.
pub fn helper_main(args: &[String]) -> i32 {
    let (mode, rest) = match args.split_first() {
        Some((m, r)) => (m.as_str(), r),
        None => return 2,
    };
    let (log, rest) = match rest.split_last().and_then(|(_pid, r)| r.split_last()) {
        Some((log, r)) => (PathBuf::from(log), r),
        None => return 2,
    };
    let pid = args.last().cloned().unwrap_or_default();
    let mut log = Log::open(&log);
    log.line(&format!("helper {mode} for pid {pid}: {rest:?}"));
    // The parent holds our stdin's write end: end of file means it has exited.
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    log.line("the app has exited");
    let r = match (mode, rest) {
        ("mac", [app, new, stage]) => mac_swap(Path::new(app), Path::new(new), Path::new(stage), &mut log, &|app| {
            std::process::Command::new("/usr/bin/open")
                .arg("-n")
                .args(test_env())
                .arg(app)
                .status()
                .map_err(|e| format!("run open: {e}"))
                .and_then(|s| if s.success() { Ok(()) } else { Err(format!("open: {s}")) })
        }),
        ("msi", [msi, sha, exe]) => msi_install(Path::new(msi), sha, Path::new(exe), &mut log),
        _ => Err(format!("unknown helper arguments {mode} {rest:?}")),
    };
    match r {
        Ok(()) => {
            log.line("done");
            0
        }
        Err(e) => {
            log.line(&format!("failed: {e}"));
            1
        }
    }
}

/// Test builds: `open --env` passes the e2e run's isolation (HOME, app data root, fake endpoints) to the
/// relaunched app, which LaunchServices would otherwise start with the session's environment.
fn test_env() -> Vec<std::ffi::OsString> {
    #[cfg(feature = "test-endpoints")]
    {
        let keep = |k: &str| {
            k == "HOME"
                || k.starts_with("RUNE_")
                || k.starts_with("HEADROOM_")
                || k.ends_with("_HOME")
                || k == "CLAUDE_CONFIG_DIR"
        };
        let mut out = Vec::new();
        for (k, v) in std::env::vars_os() {
            if k.to_str().is_some_and(keep) {
                let mut kv = k;
                kv.push("=");
                kv.push(v);
                out.push("--env".into());
                out.push(kv);
            }
        }
        out
    }
    #[cfg(not(feature = "test-endpoints"))]
    Vec::new()
}

pub(crate) struct Log(Option<std::fs::File>);

impl Log {
    pub(crate) fn open(path: &Path) -> Log {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        Log(std::fs::OpenOptions::new().create(true).append(true).open(path).ok())
    }
    pub(crate) fn line(&mut self, s: &str) {
        if let Some(f) = self.0.as_mut() {
            let _ = writeln!(f, "{} {s}", chrono::Utc::now().to_rfc3339());
        }
    }
}

#[cfg(target_os = "macos")]
fn exchange(a: &Path, b: &Path) -> Result<(), String> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE)
        .map_err(|e| format!("swap {} and {}: {e}", a.display(), b.display()))
}

#[cfg(not(target_os = "macos"))]
fn exchange(a: &Path, b: &Path) -> Result<(), String> {
    Err(format!(
        "no atomic exchange of {} and {} on this system",
        a.display(),
        b.display()
    ))
}

/// Exchanges the new bundle with the installed one in one atomic step (the path always holds an app), launches it,
/// and on a failed launch exchanges back and relaunches the old app. The old app is deleted only after the new one
/// launched.
pub(crate) fn mac_swap(
    app: &Path,
    new: &Path,
    stage: &Path,
    log: &mut Log,
    launch: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    real_bundle(new)?;
    if let Err(e) = exchange(new, app) {
        let _ = launch(app);
        return Err(e);
    }
    log.line(&format!("swapped in the new {}", app.display()));
    match launch(app) {
        Ok(()) => {
            if let Err(e) = std::fs::remove_dir_all(stage) {
                log.line(&format!("could not remove {}: {e}", stage.display()));
            }
            Ok(())
        }
        Err(e) => {
            log.line(&format!("the new app did not launch: {e}; rolling back"));
            // On a failed rollback the stage keeps the old app: it stays for recovery.
            exchange(new, app).map_err(|r| format!("{e}; rollback failed: {r}"))?;
            if let Err(err) = std::fs::remove_dir_all(stage) {
                log.line(&format!("could not remove {}: {err}", stage.display()));
            }
            let relaunched = launch(app);
            Err(format!(
                "the new app did not launch: {e}; rolled back (relaunch: {relaunched:?})"
            ))
        }
    }
}

/// Checks the staged .msi still holds the verified bytes, runs msiexec with native arguments and starts the
/// installed Headroom only when msiexec reports success (0, or 3010/1641: success, restart pending).
fn msi_install(msi: &Path, sha: &str, exe: &Path, log: &mut Log) -> Result<(), String> {
    let bytes = std::fs::read(msi).map_err(|e| format!("read {}: {e}", msi.display()))?;
    if update::sha256_hex(&bytes) != sha {
        return Err(format!("{} changed after verification", msi.display()));
    }
    let msi_log = msi.with_extension("msiexec.log");
    let status = std::process::Command::new("msiexec")
        .arg("/i")
        .arg(msi)
        .args(["/qn", "/norestart", "/l*v"])
        .arg(&msi_log)
        .status()
        .map_err(|e| format!("run msiexec: {e}"))?;
    log.line(&format!("msiexec: {status} (log {})", msi_log.display()));
    match status.code() {
        Some(0 | 3010 | 1641) => std::process::Command::new(exe)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("installed, but the relaunch failed: {e}")),
        _ => Err(format!("msiexec failed: {status}; Headroom is not relaunched")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(unique_name(name));
        std::fs::create_dir_all(&d).expect("temp dir");
        d
    }

    // Requirement: the AppImage update replaces the file in place, executable, leaving no staging file.
    #[test]
    fn replace_file_swaps_contents_in_place() {
        let dir = temp("headroom-replace");
        let path = dir.join("Headroom.AppImage");
        std::fs::write(&path, b"old").expect("old file");
        replace_file(&path, b"new").expect("replace");
        assert_eq!(std::fs::read(&path).expect("read"), b"new");
        assert_eq!(
            std::fs::read_dir(&dir).expect("list").count(),
            1,
            "a staging file is left"
        );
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

    // Review P1 (staging): an unrelated sibling with the old staging name is never truncated.
    #[test]
    fn replace_file_leaves_unrelated_siblings_alone() {
        let dir = temp("headroom-sibling");
        let path = dir.join("Headroom.AppImage");
        std::fs::write(&path, b"old").expect("old file");
        std::fs::write(dir.join("Headroom.update"), b"mine").expect("sibling");
        replace_file(&path, b"new").expect("replace");
        assert_eq!(std::fs::read(dir.join("Headroom.update")).expect("read"), b"mine");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    // Review P1 (staging): a staging folder someone created first is never reused; each stage is new and 0700, and a
    // folder every user can write is refused.
    #[cfg(unix)]
    #[test]
    fn staging_is_private_and_new() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("headroom-stage");
        std::fs::create_dir(dir.join(".headroom-update")).expect("planted");
        let a = private_stage(&dir).expect("stage");
        let b = private_stage(&dir).expect("stage");
        assert_ne!(a, b);
        assert_ne!(a, dir.join(".headroom-update"));
        assert_eq!(std::fs::metadata(&a).expect("meta").permissions().mode() & 0o777, 0o700);
        write_new(&a.join("x"), b"1", 0o600).expect("first write");
        assert!(
            write_new(&a.join("x"), b"2", 0o600).is_err(),
            "an existing file is overwritten"
        );
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        assert!(private_stage(&dir).is_err(), "a world-writable folder is accepted");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    #[cfg(target_os = "macos")]
    fn bundle(at: &Path, marker: &str) {
        std::fs::create_dir_all(at.join("Contents/MacOS")).expect("bundle");
        std::fs::write(at.join("Contents/MacOS/Headroom"), marker).expect("exe");
    }

    #[cfg(target_os = "macos")]
    fn marker(app: &Path) -> String {
        std::fs::read_to_string(app.join("Contents/MacOS/Headroom")).expect("read marker")
    }

    // Review P1 (bundle swap): a launch failure rolls back to the old app; success keeps the new one and only then
    // deletes the old. The install path always holds an app.
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_swap_rolls_back_on_failed_launch() {
        let dir = temp("headroom-swap");
        let app = dir.join("Headroom.app");
        let stage = dir.join("stage");
        let new = stage.join("Headroom.app");
        bundle(&app, "old");
        bundle(&new, "new");
        let mut log = Log::open(&dir.join("log"));
        let seen = std::cell::RefCell::new(Vec::new());
        let fail_new = |p: &Path| {
            seen.borrow_mut().push(marker(p));
            if marker(p) == "new" {
                Err("launch refused".to_owned())
            } else {
                Ok(())
            }
        };
        assert!(mac_swap(&app, &new, &stage, &mut log, &fail_new).is_err());
        assert_eq!(marker(&app), "old");
        assert_eq!(*seen.borrow(), ["new", "old"], "launches");
        // Review: after a successful rollback the stage holds only the failed new app; nothing is left beside the app.
        assert!(
            !stage.exists(),
            "the stage with the failed app is left after a rollback"
        );
        bundle(&new, "new");

        let ok = |p: &Path| {
            assert_eq!(marker(p), "new");
            Ok(())
        };
        mac_swap(&app, &new, &stage, &mut log, &ok).expect("swap");
        assert_eq!(marker(&app), "new");
        assert!(!stage.exists(), "the old app is kept after a successful launch");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}

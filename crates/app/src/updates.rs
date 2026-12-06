//! In-app updates (ADR 0005): the one [`Updater`] of this process, stepped only by [`send`]; effects run on
//! worker threads and feed their results back through [`send`], tagged with the generation they belong to.

use std::ffi::{OsStr, OsString};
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
/// A preference the store did not take, shown in Settings until the next save works.
static PREF_ERROR: Mutex<Option<String>> = Mutex::new(None);
/// The AppImage's identity at launch: an update replaces only the file this process started from.
static APPIMAGE_ID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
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

/// Settings' status line: a preference not saved, checking, or the last accepted check's outcome (written by the
/// transition that accepted it, so a stale check never shows).
pub fn status_line() -> Option<String> {
    if let Some(e) = lock(&PREF_ERROR).clone() {
        return Some(e);
    }
    let u = lock(&UPDATER);
    let u = u.as_ref()?;
    if matches!(u.phase(), update::UpdateState::Checking) {
        return Some("Checking…".to_owned());
    }
    u.last_check().map(|c| match c {
        update::CheckOutcome::Available(v) => format!("{v} is available."),
        update::CheckOutcome::UpToDate => format!("Headroom {} is up to date.", current()),
        update::CheckOutcome::Failed(e) => e.clone(),
    })
}

/// A packaged build: the release workflow and the package scripts build with HEADROOM_PACKAGED set. A
/// development binary never checks.
pub fn packaged() -> bool {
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
    APPIMAGE_ID.get_or_init(|| appimage().and_then(|p| ident(&p).ok()));
    if cfg!(windows) {
        remove_old_stages();
    }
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
        prune(&DOWNLOADED, u, false);
        prune(&VERIFIED, u, true);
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

/// Whether a download (`verified` false) or verified bytes of generation `g` are still wanted: only while the
/// machine is in that generation's phases that consume them.
pub(crate) fn payload_wanted(u: &Updater, g: Gen, verified: bool) -> bool {
    use update::UpdateState as S;
    g == u.generation()
        && if verified {
            matches!(u.phase(), S::Verifying(_) | S::Ready(_))
        } else {
            matches!(u.phase(), S::Downloading(_) | S::Verifying(_))
        }
}

/// Drops a payload no transition will consume (a stale or cancelled generation), so release-sized buffers do
/// not stay in memory.
fn prune<T>(slot: &Mutex<Option<(Gen, T)>>, u: &Updater, verified: bool) {
    let mut s = lock(slot);
    if s.as_ref().is_some_and(|(g, _)| !payload_wanted(u, *g, verified)) {
        *s = None;
    }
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
    *lock(&PREF_ERROR) = match r {
        Ok(()) => None,
        Err(err) => {
            eprintln!("headroom: updates: {e:?} not saved: {err}");
            Some(format!("Update preference not saved: {err}"))
        }
    };
}

fn key() -> TrustKey {
    #[cfg(feature = "test-endpoints")]
    if let Ok(k) = std::env::var("HEADROOM_TEST_UPDATE_PUBKEY") {
        return TrustKey::from_config(&k);
    }
    TrustKey::embedded()
}

/// The hosts update requests may reach: GitHub's, or the explicit test release server.
fn hosts() -> update::Hosts {
    #[cfg(feature = "test-endpoints")]
    if std::env::var_os("HEADROOM_TEST_RELEASES_URL").is_some() {
        return update::Hosts::TestServer;
    }
    update::Hosts::GitHub
}

fn source() -> update::Source {
    #[cfg(feature = "test-endpoints")]
    if let Ok(u) = std::env::var("HEADROOM_TEST_RELEASES_URL") {
        return update::Source::test(&u);
    }
    update::Source::github()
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
    let exe = std::env::current_exe().ok()?;
    if cfg!(target_os = "macos") {
        app_bundle(&exe).map(|_| Install::MacApp)
    } else if cfg!(windows) {
        let programs = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("Programs")
            .join("Headroom");
        exe.starts_with(programs).then_some(Install::WindowsMsi)
    } else if appimage().is_some() {
        Some(Install::LinuxAppImage { arch: arch() })
    } else {
        Some(Install::LinuxTarball { arch: arch() })
    }
}

/// The AppImage this process runs from: `APPIMAGE` and `APPDIR` (set by the AppImage runtime) name a file with the
/// AppImage magic (`AI\x02` at offset 8) and a folder this executable lies in. An `APPIMAGE` inherited by a
/// tarball install (started from inside an AppImage's session) does not count.
pub(crate) fn appimage_of(appimage: Option<&OsStr>, appdir: Option<&OsStr>, exe: &Path) -> Option<PathBuf> {
    let path = PathBuf::from(appimage?);
    let appdir = Path::new(appdir?).canonicalize().ok()?;
    let mut magic = [0u8; 11];
    std::fs::File::open(&path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .ok()?;
    (path.is_absolute() && magic[8..] == *b"AI\x02" && exe.starts_with(&appdir)).then_some(path)
}

fn appimage() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    appimage_of(
        std::env::var_os("APPIMAGE").as_deref(),
        std::env::var_os("APPDIR").as_deref(),
        &exe,
    )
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
                    &DirectTransport::for_update_checks(),
                    &source(),
                    &current(),
                    channel,
                    skipped.as_ref(),
                    install,
                    &key(),
                )
                .map_err(|e| e.to_string());
                send(Event::Checked {
                    generation,
                    result: found,
                });
            });
        }
        Effect::StartDownload { generation, offer } => {
            std::thread::spawn(move || {
                let r = match &offer.files {
                    Some(f) => update::download(&DirectTransport::for_downloads(), f, &key(), hosts()),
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

const STAGE_PREFIX: &str = ".headroom-update";

fn unique_name(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{prefix}-{}-{nanos}", std::process::id())
}

/// A file or folder's identity (device and inode): the helper re-checks it before it swaps or rolls back, so it
/// never overwrites what another installer committed meanwhile.
#[cfg(unix)]
pub(crate) fn ident(p: &Path) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(p).map_err(|e| format!("read {}: {e}", p.display()))?;
    Ok(format!("{}:{}", m.dev(), m.ino()))
}

#[cfg(not(unix))]
pub(crate) fn ident(p: &Path) -> Result<String, String> {
    std::fs::symlink_metadata(p).map_err(|e| format!("read {}: {e}", p.display()))?;
    Ok(String::new())
}

/// A folder another principal could swap files in is refused, and so is any folder above it: each must belong to
/// this user or root, and must not be writable by others, except a sticky folder (as /tmp: others cannot rename
/// what is ours) and a group of administrators who could act as root anyway (root's group, and admin on macOS, as
/// /Applications). ACL entries are not inspected.
#[cfg(unix)]
pub(crate) fn check_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let real = dir.canonicalize().map_err(|e| format!("read {}: {e}", dir.display()))?;
    let me = rustix::process::geteuid().as_raw();
    for d in real.ancestors() {
        let m = std::fs::metadata(d).map_err(|e| format!("read {}: {e}", d.display()))?;
        let sticky = m.mode() & 0o1000 != 0;
        let admin_group = m.gid() == 0 || cfg!(target_os = "macos") && m.gid() == 80;
        if m.uid() != me && m.uid() != 0 {
            return Err(format!("{} belongs to another user (uid {})", d.display(), m.uid()));
        }
        if m.mode() & 0o002 != 0 && !sticky {
            return Err(format!("{} is writable by every user", d.display()));
        }
        if m.mode() & 0o020 != 0 && !sticky && !admin_group {
            return Err(format!("{} is writable by its group (gid {})", d.display(), m.gid()));
        }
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
    let dir = parent.join(unique_name(STAGE_PREFIX));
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

/// Runs `f` on a new private stage in `parent`; any failure removes the stage, so failed attempts leave no
/// packages behind.
fn with_stage<T>(parent: &Path, f: impl FnOnce(&Path) -> Result<T, String>) -> Result<(PathBuf, T), String> {
    let stage = private_stage(parent)?;
    match f(&stage) {
        Ok(t) => Ok((stage, t)),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&stage);
            Err(e)
        }
    }
}

/// Removes the stages earlier Windows updates left (a helper cannot delete its own running copy).
fn remove_old_stages() {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let base = PathBuf::from(base).join("Headroom").join("updates");
    for e in std::fs::read_dir(&base).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(STAGE_PREFIX) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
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

/// Unpacks the verified .zip into a new private stage next to the app: `<stage>/unpacked/Headroom.app`, a real bundle.
pub(crate) fn stage_mac(parent: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    update::check_zip(bytes).map_err(|e| format!("{name}: {e}"))?;
    let (stage, ()) = with_stage(parent, |stage| {
        let zip = stage.join(name);
        write_new(&zip, bytes, 0o600)?;
        let out = std::process::Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(&zip)
            .arg(stage.join("unpacked"))
            .status()
            .map_err(|e| format!("run ditto: {e}"))?;
        if !out.success() {
            return Err(format!("ditto could not unpack {name}: {out}"));
        }
        real_bundle(&stage.join("unpacked/Headroom.app")).map_err(|e| format!("{name}: {e}"))
    })?;
    Ok(stage)
}

/// Replaces this install with the verified bytes and starts the helper. Ok: the caller exits.
fn install(v: &Verified, install: Install) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("find Headroom: {e}"))?;
    match install {
        Install::MacApp => {
            let app = app_bundle(&exe).ok_or("Headroom is not running from an .app")?;
            let parent = app.parent().ok_or("the .app has no folder")?;
            let installed = ident(&app)?;
            // Staged next to the .app (one volume, so the swap is one atomic exchange), in a private new folder.
            let stage = stage_mac(parent, v.name(), v.bytes())?;
            let args: [OsString; 4] = [
                "mac".into(),
                app.into_os_string(),
                stage.clone().into_os_string(),
                installed.into(),
            ];
            spawn_helper(&exe, &args).inspect_err(|_| {
                let _ = std::fs::remove_dir_all(&stage);
            })
        }
        Install::WindowsMsi => {
            let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?)
                .join("Headroom")
                .join("updates");
            std::fs::create_dir_all(&base).map_err(|e| format!("create {}: {e}", base.display()))?;
            let (stage, helper) = with_stage(&base, |stage| {
                write_new(&stage.join(v.name()), v.bytes(), 0o600)?;
                // The helper runs from a copy, so msiexec can replace the installed headroom.exe.
                let helper = stage.join("headroom-update.exe");
                std::fs::copy(&exe, &helper).map_err(|e| format!("copy the update helper: {e}"))?;
                Ok(helper)
            })?;
            let args: [OsString; 4] = [
                "msi".into(),
                stage.join(v.name()).into_os_string(),
                update::sha256_hex(v.bytes()).into(),
                exe.into_os_string(),
            ];
            spawn_helper(&helper, &args).inspect_err(|_| {
                let _ = std::fs::remove_dir_all(&stage);
            })
        }
        Install::LinuxAppImage { .. } => {
            let path = appimage().ok_or("Headroom is not running from an AppImage")?;
            let dir = path.parent().ok_or("the AppImage has no folder")?;
            // The relaunch waits for this process to exit (one Headroom at a time): a helper copied out of the
            // AppImage (its mount or extraction goes away with this process) starts the new file then.
            let (stage, helper) = with_stage(dir, |stage| {
                let helper = stage.join("headroom-update");
                std::fs::copy(&exe, &helper).map_err(|e| format!("copy the update helper: {e}"))?;
                Ok(helper)
            })?;
            let launched = APPIMAGE_ID.get().cloned().flatten();
            let r = replace_file(&path, v.bytes(), launched.as_deref()).and_then(|()| {
                let args: [OsString; 3] = [
                    "run".into(),
                    path.clone().into_os_string(),
                    stage.clone().into_os_string(),
                ];
                spawn_helper(&helper, &args).map_err(|e| format!("installed, but the relaunch failed: {e}"))
            });
            if r.is_err() {
                let _ = std::fs::remove_dir_all(&stage);
            }
            r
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

/// Starts `helper --update-helper <args…> <log> <pid>` with native arguments (no shell). Its stdin is a pipe only
/// this process holds: it reaches end of file when this process has exited.
fn spawn_helper(helper: &Path, args: &[OsString]) -> Result<(), String> {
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
/// makes it executable and renames it over `path`, unless `path` is no longer the file `expected` names (another
/// installer replaced it). Any failure removes the sibling.
pub(crate) fn replace_file(path: &Path, bytes: &[u8], expected: Option<&str>) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no folder", path.display()))?;
    check_dir(dir)?;
    let name = path
        .file_name()
        .map_or("headroom".into(), |n| n.to_string_lossy().into_owned());
    let new = dir.join(unique_name(&format!(".{name}.update")));
    let r = (|| {
        write_new(&new, bytes, 0o700)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("make {} executable: {e}", new.display()))?;
        }
        if let Some(want) = expected
            && ident(path)? != want
        {
            return Err(format!(
                "{} changed since Headroom started (another install?)",
                path.display()
            ));
        }
        std::fs::rename(&new, path).map_err(|e| format!("replace {}: {e}", path.display()))
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    r
}

// ---- The helper process (`headroom --update-helper …`) ---------------------------------------------------------

/// Waits for end of file on `r` (the app's pipe): any data or read error is not the app's exit, so nothing installs.
pub(crate) fn wait_for_exit(mut r: impl Read) -> Result<(), String> {
    let mut b = [0u8; 1];
    loop {
        match r.read(&mut b) {
            Ok(0) => return Ok(()),
            Ok(_) => return Err("unexpected data on the app's pipe; not installing".to_owned()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("waiting for the app to exit: {e}; not installing")),
        }
    }
}

/// The new bundle inside a stage the app made for `app`: the stage must be a private staging folder next to
/// the app (`.headroom-update-…`, a real folder), never the app or anything elsewhere.
pub(crate) fn helper_stage(app: &Path, stage: &Path) -> Result<PathBuf, String> {
    let named = stage
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|n| n.starts_with(&format!("{STAGE_PREFIX}-")));
    let sibling = stage.parent().is_some_and(|p| Some(p) == app.parent());
    let real_dir = std::fs::symlink_metadata(stage).is_ok_and(|m| m.is_dir());
    if !(named && sibling && real_dir) || stage == app {
        return Err(format!(
            "{} is not a staging folder of {}",
            stage.display(),
            app.display()
        ));
    }
    Ok(stage.join("unpacked").join("Headroom.app"))
}

/// Runs the helper: waits for the app to exit, installs, relaunches only on success, and logs every step.
/// Arguments: `<mode> <mode args…> <log> <pid>`, as native OS strings (paths need not be UTF-8).
pub fn helper_main(args: &[OsString]) -> i32 {
    let Some((mode, rest)) = args.split_first() else {
        return 2;
    };
    let Some((_pid, rest)) = rest.split_last() else {
        return 2;
    };
    let Some((log_path, rest)) = rest.split_last() else {
        return 2;
    };
    let mode = mode.to_str().unwrap_or("");
    let mut log = Log::open(Path::new(log_path));
    log.line(&format!("helper {mode} for pid {:?}: {rest:?}", args.last()));
    let r = wait_for_exit(std::io::stdin()).and_then(|()| {
        log.line("the app has exited");
        match (mode, rest) {
            ("mac", [app, stage, installed]) => {
                let (app, stage) = (Path::new(app), Path::new(stage));
                let installed = installed.to_str().ok_or("bad identity argument")?;
                mac_swap(app, stage, installed, &mut log, &|app| {
                    std::process::Command::new("/usr/bin/open")
                        .arg("-n")
                        .args(test_env())
                        .arg(app)
                        .status()
                        .map_err(|e| format!("run open: {e}"))
                        .and_then(|s| if s.success() { Ok(()) } else { Err(format!("open: {s}")) })
                })
            }
            ("run", [path, stage]) => {
                let (path, stage) = (Path::new(path), Path::new(stage));
                // The stage holds only this helper's copy (unlinking a running program is fine on Linux).
                helper_stage(path, stage)?;
                let _ = std::fs::remove_dir_all(stage);
                std::process::Command::new(path)
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| format!("installed, but the relaunch failed: {e}"))
            }
            ("msi", [msi, sha, exe]) => {
                let sha = sha.to_str().ok_or("bad digest argument")?;
                msi_install(Path::new(msi), sha, Path::new(exe), &mut log)
            }
            _ => Err(format!("unknown helper arguments {mode} {rest:?}")),
        }
    });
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
/// relaunched app, which LaunchServices would otherwise start with the session's environment. Only these names.
fn test_env() -> Vec<OsString> {
    #[cfg(feature = "test-endpoints")]
    {
        const PASS: [&str; 11] = [
            "HOME",
            "RUNE_DIRS_ROOT",
            "RUNE_CREDENTIALS",
            "RUNE_LOGIN_ITEM",
            "RUNE_PERF_WARN",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "GROK_HOME",
            "HEADROOM_APPEARANCE",
            "HEADROOM_TEST_RELEASES_URL",
            "HEADROOM_TEST_UPDATE_PUBKEY",
        ];
        let mut out = Vec::new();
        for k in PASS {
            if let Some(v) = std::env::var_os(k) {
                let mut kv = OsString::from(k);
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

/// Exchanges the staged bundle with the installed one in one atomic step (the path always holds an app), launches
/// it, and on a failed launch exchanges back and relaunches the old app. The old app is deleted only after the new
/// one launched. The swap happens only while `app` is still the bundle the download was staged for
/// (`installed`), and the rollback only while it is still the bundle this helper put there: another installer's
/// commit is never overwritten.
pub(crate) fn mac_swap(
    app: &Path,
    stage: &Path,
    installed: &str,
    log: &mut Log,
    launch: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let new = helper_stage(app, stage)?;
    let cleanup = |log: &mut Log| {
        if let Err(e) = std::fs::remove_dir_all(stage) {
            log.line(&format!("could not remove {}: {e}", stage.display()));
        }
    };
    let ours = real_bundle(&new).and_then(|()| ident(&new));
    let ours = match ours {
        Ok(id) if ident(app).as_deref() == Ok(installed) => id,
        other => {
            cleanup(log);
            let why = other
                .err()
                .unwrap_or_else(|| format!("{} changed since the download (another install?)", app.display()));
            return Err(why);
        }
    };
    if let Err(e) = exchange(&new, app) {
        cleanup(log);
        let _ = launch(app);
        return Err(e);
    }
    log.line(&format!("swapped in the new {}", app.display()));
    match launch(app) {
        Ok(()) => {
            cleanup(log);
            Ok(())
        }
        Err(e) => {
            if ident(app).as_deref() != Ok(ours.as_str()) {
                return Err(format!(
                    "the new app did not launch: {e}; {} was replaced meanwhile, no rollback",
                    app.display()
                ));
            }
            log.line(&format!("the new app did not launch: {e}; rolling back"));
            // On a failed rollback the stage keeps the old app: it stays for recovery.
            exchange(&new, app).map_err(|r| format!("{e}; rollback failed: {r}"))?;
            cleanup(log);
            let relaunched = launch(app);
            Err(format!(
                "the new app did not launch: {e}; rolled back (relaunch: {relaunched:?})"
            ))
        }
    }
}

/// Checks the staged .msi still holds the verified bytes, keeps it open against writes and deletion while msiexec
/// runs (Windows share mode: read only), and starts the installed Headroom only when msiexec reports success (0, or
/// 3010/1641: success, restart pending). The stage must be a private staging folder.
fn msi_install(msi: &Path, sha: &str, exe: &Path, log: &mut Log) -> Result<(), String> {
    let staged = msi
        .parent()
        .and_then(Path::file_name)
        .and_then(OsStr::to_str)
        .is_some_and(|n| n.starts_with(&format!("{STAGE_PREFIX}-")));
    if !staged {
        return Err(format!("{} is not in a staging folder", msi.display()));
    }
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        o.share_mode(FILE_SHARE_READ);
    }
    let mut held = o.open(msi).map_err(|e| format!("open {}: {e}", msi.display()))?;
    let mut bytes = Vec::new();
    held.read_to_end(&mut bytes)
        .map_err(|e| format!("read {}: {e}", msi.display()))?;
    if update::sha256_hex(&bytes) != sha {
        return Err(format!("{} changed after verification", msi.display()));
    }
    drop(bytes);
    let msi_log = msi.with_extension("msiexec.log");
    let status = std::process::Command::new("msiexec")
        .arg("/i")
        .arg(msi)
        .args(["/qn", "/norestart", "/l*v"])
        .arg(&msi_log)
        .status()
        .map_err(|e| format!("run msiexec: {e}"))?;
    drop(held);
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
        let launched = ident(&path).expect("ident");
        replace_file(&path, b"new", Some(&launched)).expect("replace");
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

    // Closure review P1 (cross-process stale install): another installer replaced the AppImage after this process
    // started: the update does not overwrite it, and leaves no sibling.
    #[cfg(unix)]
    #[test]
    fn replace_file_refuses_a_target_replaced_meanwhile() {
        let dir = temp("headroom-replaced");
        let path = dir.join("Headroom.AppImage");
        std::fs::write(&path, b"old").expect("old file");
        let launched = ident(&path).expect("ident");
        std::fs::write(dir.join("other"), b"newer").expect("other");
        std::fs::rename(dir.join("other"), &path).expect("other installer");
        assert!(replace_file(&path, b"stale", Some(&launched)).is_err());
        assert_eq!(std::fs::read(&path).expect("read"), b"newer");
        assert_eq!(
            std::fs::read_dir(&dir).expect("list").count(),
            1,
            "a staging file is left"
        );
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    // Review P1 (staging): an unrelated sibling with the old staging name is never truncated.
    #[test]
    fn replace_file_leaves_unrelated_siblings_alone() {
        let dir = temp("headroom-sibling");
        let path = dir.join("Headroom.AppImage");
        std::fs::write(&path, b"old").expect("old file");
        std::fs::write(dir.join("Headroom.update"), b"mine").expect("sibling");
        replace_file(&path, b"new", None).expect("replace");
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
        std::fs::create_dir(dir.join(STAGE_PREFIX)).expect("planted");
        let a = private_stage(&dir).expect("stage");
        let b = private_stage(&dir).expect("stage");
        assert_ne!(a, b);
        assert_ne!(a, dir.join(STAGE_PREFIX));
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

    // Closure review P1 (staging parent): a group-writable folder of an ordinary group is refused, and so is a
    // folder under an unsafe ancestor; a sticky shared ancestor (as /tmp) and /Applications (root:admin) are trusted.
    #[cfg(unix)]
    #[test]
    fn check_dir_covers_group_writers_and_ancestors() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).expect("chmod");
        let top = temp("headroom-chain");
        let sub = top.join("sub");
        std::fs::create_dir(&sub).expect("sub");
        let group = rustix::process::getegid().as_raw();
        std::os::unix::fs::chown(&sub, None, Some(group)).expect("chgrp to my group");
        assert!(check_dir(&sub).is_ok(), "{:?}", check_dir(&sub));
        mode(&sub, 0o770);
        if group != 0 && group != 80 {
            assert!(check_dir(&sub).is_err(), "a group-writable folder is trusted");
        }
        mode(&sub, 0o700);
        mode(&top, 0o777);
        assert!(check_dir(&sub).is_err(), "an every-user-writable ancestor is trusted");
        mode(&top, 0o1777);
        assert!(
            check_dir(&sub).is_ok(),
            "a sticky ancestor is refused: {:?}",
            check_dir(&sub)
        );
        mode(&top, 0o700);
        #[cfg(target_os = "macos")]
        assert!(
            check_dir(Path::new("/Applications")).is_ok(),
            "{:?}",
            check_dir(Path::new("/Applications"))
        );
        std::fs::remove_dir_all(&top).expect("clean up");
    }

    // Closure review P2 (cleanup): an unpack failure removes its stage; nothing is left beside the app.
    #[cfg(target_os = "macos")]
    #[test]
    fn failed_unpack_leaves_no_stage() {
        let dir = temp("headroom-unpack");
        assert!(stage_mac(&dir, "Headroom-9.9.9-macos-universal.zip", b"not a zip").is_err());
        assert_eq!(std::fs::read_dir(&dir).expect("list").count(), 0, "a stage is left");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    // Second review (AppImage recognition): only a file with the AppImage magic, named by APPIMAGE, while this
    // executable lies in APPDIR, is an AppImage install; an APPIMAGE inherited by a tarball install is not.
    #[test]
    fn appimage_needs_magic_and_appdir() {
        let dir = temp("headroom-appimage");
        let file = dir.join("Headroom.AppImage");
        let mut bytes = b"\x7fELF\x02\x01\x01\x00AI\x02".to_vec();
        bytes.extend([0u8; 32]);
        std::fs::write(&file, &bytes).expect("appimage");
        let appdir = dir.join("mount");
        std::fs::create_dir_all(appdir.join("usr/bin")).expect("appdir");
        let appdir = appdir.canonicalize().expect("canon");
        let inside = appdir.join("usr/bin/headroom");
        let (f, a) = (Some(file.as_os_str()), Some(appdir.as_os_str()));
        assert_eq!(appimage_of(f, a, &inside), Some(file.clone()));
        assert_eq!(
            appimage_of(f, a, Path::new("/opt/headroom/headroom")),
            None,
            "tarball with inherited APPIMAGE"
        );
        assert_eq!(appimage_of(f, None, &inside), None);
        std::fs::write(dir.join("plain"), [0u8; 64]).expect("plain");
        assert_eq!(
            appimage_of(Some(dir.join("plain").as_os_str()), a, &inside),
            None,
            "no magic"
        );
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    // First review P2 (archive containment): a zip with an entry outside Headroom.app is refused before any stage
    // or unpack happens.
    #[cfg(target_os = "macos")]
    #[test]
    fn escaping_zip_is_refused_before_staging() {
        let dir = temp("headroom-zipslip");
        let mut z = vec![0x50, 0x4b, 0x01, 0x02];
        z.resize(46, 0);
        z[28] = 10;
        z.extend_from_slice(b"../evil.sh");
        let mut end = vec![0x50, 0x4b, 0x05, 0x06];
        end.resize(22, 0);
        end[10] = 1;
        end[12] = 56;
        z.extend(end);
        let e = stage_mac(&dir, "Headroom-9.9.9-macos-universal.zip", &z).expect_err("refused");
        assert!(e.contains("outside Headroom.app"), "{e}");
        assert_eq!(std::fs::read_dir(&dir).expect("list").count(), 0, "a stage was made");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    // Closure review P2 (strict wait): only end of file is the app's exit; data on the pipe starts nothing.
    #[test]
    fn helper_waits_for_a_clean_end_of_file() {
        assert_eq!(wait_for_exit(&b""[..]), Ok(()));
        assert!(wait_for_exit(&b"x"[..]).is_err());
    }

    // Closure review P2 (helper paths): the helper derives the new bundle from a staging folder next to the app,
    // and refuses any other folder (the app itself, a folder elsewhere, a symlink).
    #[cfg(unix)]
    #[test]
    fn helper_accepts_only_a_stage_beside_the_app() {
        let dir = temp("headroom-helper-stage");
        let app = dir.join("Headroom.app");
        std::fs::create_dir(&app).expect("app");
        let stage = dir.join(format!("{STAGE_PREFIX}-1-2"));
        std::fs::create_dir(&stage).expect("stage");
        assert_eq!(helper_stage(&app, &stage), Ok(stage.join("unpacked/Headroom.app")));
        assert!(helper_stage(&app, &app).is_err());
        let elsewhere = temp("headroom-elsewhere").join(format!("{STAGE_PREFIX}-1-2"));
        std::fs::create_dir_all(&elsewhere).expect("elsewhere");
        assert!(helper_stage(&app, &elsewhere).is_err());
        let link = dir.join(format!("{STAGE_PREFIX}-3-4"));
        std::os::unix::fs::symlink(&elsewhere, &link).expect("symlink");
        assert!(helper_stage(&app, &link).is_err());
        std::fs::remove_dir_all(&dir).expect("clean up");
        std::fs::remove_dir_all(elsewhere.parent().expect("parent")).expect("clean up");
    }

    // Closure review P2 (buffers): a channel change during a download drops that download's bytes when the machine
    // moves on to a new check; the current download is kept while it is being verified.
    #[test]
    fn stale_payloads_are_not_wanted() {
        use headroom_core::update::{Offer, OfferFiles};
        let mut u = Updater::new(Channel::Stable, None, true);
        let Some(Effect::StartCheck { generation, .. }) = u.step(Event::Check).first().cloned() else {
            panic!()
        };
        let files = OfferFiles {
            asset: update::Asset {
                name: "a".into(),
                url: "u".into(),
            },
            sums_url: "s".into(),
            signature_url: "g".into(),
        };
        let o = Offer {
            version: Version::parse("9.9.9").expect("v"),
            notes_url: "n".into(),
            files: Some(files),
            blocker: None,
        };
        u.step(Event::Checked {
            generation,
            result: Ok(Some(o)),
        });
        let Some(Effect::StartDownload { generation: g, .. }) = u.step(Event::Install(u.generation())).first().cloned()
        else {
            panic!()
        };
        assert!(payload_wanted(&u, g, false));
        u.step(Event::Downloaded {
            generation: g,
            result: Ok(()),
        });
        assert!(payload_wanted(&u, g, false) && payload_wanted(&u, g, true));
        let before = u.clone();
        // A failed verification of the current generation: nothing consumes either payload any more.
        let mut failed = before.clone();
        failed.step(Event::Verified {
            generation: g,
            result: Err("bad".into()),
        });
        assert_eq!(failed.generation(), g);
        assert!(!payload_wanted(&failed, g, false) && !payload_wanted(&failed, g, true));
        u.step(Event::SetChannel(Channel::Beta));
        u.step(Event::Verified {
            generation: g,
            result: Ok(()),
        });
        assert!(
            !payload_wanted(&u, g, false) && !payload_wanted(&u, g, true),
            "{:?}",
            u.phase()
        );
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

    #[cfg(target_os = "macos")]
    fn staged(dir: &Path, n: u32, marker: &str) -> PathBuf {
        let stage = dir.join(format!("{STAGE_PREFIX}-{n}-0"));
        bundle(&stage.join("unpacked/Headroom.app"), marker);
        stage
    }

    // Review P1 (bundle swap): a launch failure rolls back to the old app; success keeps the new one and only then
    // deletes the old. The install path always holds an app; no stage is left either way.
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_swap_rolls_back_on_failed_launch() {
        let dir = temp("headroom-swap");
        let app = dir.join("Headroom.app");
        bundle(&app, "old");
        let stage = staged(&dir, 1, "new");
        let mut log = Log::open(&dir.join("../headroom-swap.log"));
        let seen = std::cell::RefCell::new(Vec::new());
        let fail_new = |p: &Path| {
            seen.borrow_mut().push(marker(p));
            if marker(p) == "new" {
                Err("launch refused".to_owned())
            } else {
                Ok(())
            }
        };
        assert!(mac_swap(&app, &stage, &ident(&app).expect("id"), &mut log, &fail_new).is_err());
        assert_eq!(marker(&app), "old");
        assert_eq!(*seen.borrow(), ["new", "old"], "launches");
        assert!(
            !stage.exists(),
            "the stage with the failed app is left after a rollback"
        );

        let stage = staged(&dir, 2, "new");
        let ok = |p: &Path| {
            assert_eq!(marker(p), "new");
            Ok(())
        };
        mac_swap(&app, &stage, &ident(&app).expect("id"), &mut log, &ok).expect("swap");
        assert_eq!(marker(&app), "new");
        assert!(!stage.exists(), "the old app is kept after a successful launch");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    // Closure review P1 (cross-process stale install): A staged X against the old app, B committed Y meanwhile: A
    // does not swap X over Y. And when B commits while A's new app fails to launch, A does not roll back over B.
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_swap_never_overwrites_another_installers_commit() {
        let dir = temp("headroom-race");
        let app = dir.join("Headroom.app");
        bundle(&app, "old");
        let staged_for = ident(&app).expect("id");
        let x = staged(&dir, 1, "X");
        let y = staged(&dir, 2, "Y");
        let mut log = Log::open(&dir.join("../headroom-race.log"));
        mac_swap(&app, &y, &staged_for, &mut log, &|_| Ok(())).expect("B commits Y");
        assert!(
            mac_swap(&app, &x, &staged_for, &mut log, &|_| Ok(())).is_err(),
            "A swapped over B"
        );
        assert_eq!(marker(&app), "Y");
        assert!(!x.exists(), "A's stage is left");

        let z = staged(&dir, 3, "Z");
        let w = staged(&dir, 4, "W");
        let w_app = w.join("unpacked/Headroom.app");
        let b_commits_then_fail = |p: &Path| {
            if marker(p) == "Z" {
                exchange(&w_app, p).expect("B commits W");
                Err("Z refused".to_owned())
            } else {
                Ok(())
            }
        };
        assert!(mac_swap(&app, &z, &ident(&app).expect("id"), &mut log, &b_commits_then_fail).is_err());
        assert_eq!(marker(&app), "W", "A rolled back over B's commit");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}

//! The Usage Feed (ADR 0004): a local, read-only JSON copy of the current usage data that other
//! tools on this machine (herdr first) read. Its format is a contract with those tools; the schema
//! and the file path are documented in docs/usage-feed.md. A breaking change bumps
//! [`SCHEMA_VERSION`].
//!
//! The feed is built from a [`Snapshot`], which holds no token, key or hub secret, so the feed
//! cannot carry one either.

use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, SecondsFormat};
use headroom_core::{AccountSnapshot, AccountSource, AccountStatus, CivilDate, ProviderError, Snapshot, UnixTime};
use serde::{Deserialize, Serialize};

/// The schema version every feed file carries. Bump it on any breaking change.
pub const SCHEMA_VERSION: u32 = 1;

/// The feed file's name inside the app data directory.
pub const FILE_NAME: &str = "usage-feed.json";

/// The whole feed document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feed {
    pub schema_version: u32,
    /// When this file was written, RFC 3339 UTC.
    pub generated_at: String,
    pub accounts: Vec<FeedAccount>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeedAccount {
    pub id: String,
    /// Provider key, such as `codex`.
    pub provider: String,
    pub label: String,
    pub source: FeedSource,
    /// Subscription name where the Provider reports it.
    pub subscription: Option<String>,
    /// The next Renewal Date (RFC 3339 full-date, such as `2026-12-19`) when the user set one.
    pub renewal_date: Option<String>,
    pub status: FeedStatus,
    /// Last successful read, RFC 3339 UTC; null when this Account has no successful read.
    pub last_read_at: Option<String>,
    /// Usage Windows of the last successful read; empty when there is none.
    pub windows: Vec<FeedWindow>,
    /// Available Reset Credits; null when the Provider reports none or they are not read.
    pub reset_credits: Option<u32>,
    /// Balances with no span of time (US dollars) of the last read; empty when there is none.
    pub balances: Vec<FeedBalance>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeedBalance {
    /// Stable balance id within the Provider, such as `openrouter:credits`.
    pub id: String,
    pub label: String,
    /// What is left, in US dollars, never negative.
    pub remaining_usd: f64,
    /// The allowance the remainder is out of, where there is one.
    pub limit_usd: Option<f64>,
}

/// What the local state store adds to a Snapshot, keyed by Account id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stored {
    /// Each Account's next Renewal Date on or after today.
    pub renewals: Vec<(String, CivilDate)>,
    /// Each Account's last successful read, kept across failed reads.
    pub last_reads: Vec<(String, UnixTime)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedSource {
    SignedIn,
    Detected,
    ProxyHub,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedStatus {
    Ok,
    /// The last read failed for a reason other than the ones below (such as a network failure).
    Stale,
    BackingOff,
    LoginBroken,
    UnexpectedResponse,
    /// The login is switched off where it is kept (a disabled Proxy Hub auth file).
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeedWindow {
    pub id: String,
    pub label: String,
    /// Percent used, 0–100.
    pub percent_used: f64,
    /// Window Reset time, RFC 3339 UTC, when the Provider reports one.
    pub resets_at: Option<String>,
    pub duration_secs: Option<u64>,
}

/// A time that RFC 3339 cannot represent (outside years 0–9999 or chrono's range).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeOutOfRange(pub UnixTime);

impl fmt::Display for TimeOutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Usage Feed: time {} s since the epoch has no RFC 3339 form",
            self.0.0
        )
    }
}

impl std::error::Error for TimeOutOfRange {}

/// `t` as RFC 3339 UTC with second precision, such as `2026-12-05T23:06:29Z`.
pub fn rfc3339(t: UnixTime) -> Result<String, TimeOutOfRange> {
    DateTime::from_timestamp(t.0, 0)
        .filter(|d| (0..=9999).contains(&chrono::Datelike::year(d)))
        .map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true))
        .ok_or(TimeOutOfRange(t))
}

impl Feed {
    /// The feed for `snapshot`, generated at `now`. Fails only when `now` or the Snapshot's time
    /// has no RFC 3339 form; a Window Reset time without one becomes null.
    pub fn from_snapshot(snapshot: &Snapshot, now: UnixTime) -> Result<Self, TimeOutOfRange> {
        Self::with_store(snapshot, &Stored::default(), now)
    }

    /// The feed for `snapshot` with each Account's next Renewal Date and its last successful read
    /// from the state store (`stored`), generated at `now`.
    pub fn with_store(snapshot: &Snapshot, stored: &Stored, now: UnixTime) -> Result<Self, TimeOutOfRange> {
        Ok(Self {
            schema_version: SCHEMA_VERSION,
            generated_at: rfc3339(now)?,
            accounts: snapshot
                .accounts
                .iter()
                .map(|a| account(a, snapshot.taken_at, stored))
                .collect::<Result<_, _>>()?,
        })
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("the feed is plain data and always serialises")
    }
}

fn account(a: &AccountSnapshot, taken_at: UnixTime, stored: &Stored) -> Result<FeedAccount, TimeOutOfRange> {
    let (status, report) = match &a.status {
        AccountStatus::Ok(report) => (FeedStatus::Ok, Some(report)),
        AccountStatus::Failed(e) => (
            match e {
                ProviderError::LoginBroken { .. } => FeedStatus::LoginBroken,
                ProviderError::BackingOff { .. } => FeedStatus::BackingOff,
                ProviderError::Network { .. } => FeedStatus::Stale,
                ProviderError::UnexpectedResponse { .. } => FeedStatus::UnexpectedResponse,
            },
            None,
        ),
        // A local login that exists but cannot be read: the user has to sign in again.
        AccountStatus::Unreadable(_) => (FeedStatus::LoginBroken, None),
        AccountStatus::Disabled { .. } => (FeedStatus::Disabled, None),
    };
    let windows = match report {
        Some(r) => r
            .windows
            .iter()
            .map(|w| FeedWindow {
                id: w.id.clone(),
                label: w.label.clone(),
                percent_used: w.percent_used.value(),
                // A reset time RFC 3339 cannot carry (such as milliseconds read as seconds) is
                // written as null for this window alone, so one odd value never stops the feed.
                resets_at: w.resets_at.and_then(|t| rfc3339(t).ok()),
                duration_secs: w.duration_secs,
            })
            .collect(),
        None => Vec::new(),
    };
    // The latest of this read (when it succeeded) and the stored last successful read, so a failed
    // read keeps the earlier time and the time never moves backwards.
    let stored_read = stored
        .last_reads
        .iter()
        .filter(|(id, _)| *id == a.id)
        .map(|(_, t)| *t)
        .max();
    let last_read = report.map(|_| taken_at).into_iter().chain(stored_read).max();
    Ok(FeedAccount {
        id: a.id.clone(),
        provider: a.provider.key().to_owned(),
        label: a.label.clone(),
        source: match a.source {
            AccountSource::SignedIn => FeedSource::SignedIn,
            AccountSource::Detected => FeedSource::Detected,
            AccountSource::ProxyHub => FeedSource::ProxyHub,
        },
        subscription: report.and_then(|r| r.subscription.clone()),
        renewal_date: stored
            .renewals
            .iter()
            .find(|(id, _)| *id == a.id)
            .map(|(_, d)| d.to_string()),
        status,
        last_read_at: last_read.map(rfc3339).transpose()?,
        windows,
        reset_credits: report.and_then(|r| r.reset_credits),
        balances: report
            .map(|r| {
                r.balances
                    .iter()
                    .map(|b| FeedBalance {
                        id: b.id.clone(),
                        label: b.label.clone(),
                        remaining_usd: b.remaining_usd,
                        limit_usd: b.limit_usd,
                    })
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// The feed file inside the app data directory `data_dir`.
pub fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

/// Serialises writes within this process, so two overlapping refreshes rename their documents into
/// place one after the other.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Numbers each temporary file, so no two writes (in this process) share one.
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Writes `feed` to `path` atomically: a temporary file of its own in the same directory
/// (created new, never reused), flushed to disk, then renamed over `path`, so a reader sees the old
/// or the new document, never a part. Writes from several threads are serialised. On macOS and
/// Linux the file is readable and writable only by the current user (mode 0600).
pub fn write(path: &Path, feed: &Feed) -> io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Usage Feed path {} has no parent directory", path.display()),
        )
    })?;
    let context = |op: &str, p: &Path| {
        let p = p.display().to_string();
        let op = op.to_owned();
        move |e: io::Error| io::Error::new(e.kind(), format!("Usage Feed: {op} {p}: {e}"))
    };
    let json = feed.to_json();
    // A panic while holding the lock leaves nothing half done: every write starts afresh.
    let _guard = WRITE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    std::fs::create_dir_all(dir).map_err(context("create directory", dir))?;
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{FILE_NAME}.{}-{n}.tmp", std::process::id()));
    let result = (|| {
        let mut file = match create_private(&tmp) {
            // Only a crashed earlier run with this process id can have left this name behind.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                std::fs::remove_file(&tmp).map_err(context("remove stale", &tmp))?;
                create_private(&tmp)
            }
            other => other,
        }
        .map_err(context("create", &tmp))?;
        file.write_all(json.as_bytes()).map_err(context("write", &tmp))?;
        file.sync_all().map_err(context("flush", &tmp))?;
        drop(file);
        replace(&tmp, path).map_err(context("rename into place", path))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Renames `tmp` over `path`, replacing it. On macOS and Linux a rename always replaces. On
/// Windows std's rename also replaces the target, but fails while a reader holds the feed open
/// without delete sharing; it is retried for about a second before the write fails.
#[cfg(not(windows))]
fn replace(tmp: &Path, path: &Path) -> io::Result<()> {
    std::fs::rename(tmp, path)
}

#[cfg(windows)]
fn replace(tmp: &Path, path: &Path) -> io::Result<()> {
    const ATTEMPTS: u32 = 50;
    let mut attempt = 1;
    loop {
        match std::fs::rename(tmp, path) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && attempt < ATTEMPTS => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            other => return other,
        }
    }
}

#[cfg(unix)]
fn create_private(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> io::Result<std::fs::File> {
    // Windows: files under the user's %APPDATA% inherit an ACL that grants only that user (plus
    // SYSTEM and Administrators).
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)
}

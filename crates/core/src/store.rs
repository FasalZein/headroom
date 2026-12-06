//! The local state store: one SQLite database in the OS app data directory with a schema
//! version (`PRAGMA user_version`) and forward migrations. It holds non-secret state only:
//! Accounts, settings, the last Snapshot, the notification ledger and usage
//! history samples. Tokens and keys never go here (spec, "Local state store").

use std::fmt;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::update::{Channel, Version};

use crate::account::{AccountId, AccountRecord, AccountSource};
use crate::provider::ProviderId;
use crate::proxy_hub::HubUrl;
use crate::snapshot::{AccountStatus, Snapshot};
use crate::usage::{Percent, UnixTime};

/// Forward migrations; entry `i` takes the schema from version `i` to `i + 1`.
/// Never edit a released entry: append a new one.
const MIGRATIONS: &[&str] = &[
    // 1: Accounts, Renewal Dates, settings, last Snapshot, notification ledger.
    "CREATE TABLE accounts (
        id TEXT PRIMARY KEY,
        provider TEXT NOT NULL,
        source TEXT NOT NULL,
        label TEXT NOT NULL,
        hidden INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE renewal_dates (
        account_id TEXT PRIMARY KEY,
        date TEXT NOT NULL,
        recurrence TEXT NOT NULL
    );
    CREATE TABLE settings (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        refresh_interval_secs INTEGER NOT NULL,
        thresholds TEXT NOT NULL,
        renewal_lead_days INTEGER NOT NULL,
        launch_at_login INTEGER NOT NULL,
        linux_popup_corner TEXT NOT NULL
    );
    CREATE TABLE last_snapshot (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        taken_at INTEGER NOT NULL,
        json TEXT NOT NULL
    );
    CREATE TABLE notification_ledger (
        event_key TEXT PRIMARY KEY,
        notified_at INTEGER NOT NULL
    );",
    // 2: usage history samples for the charts, and their retention setting.
    "CREATE TABLE usage_history (
        account_id TEXT NOT NULL,
        window_id TEXT NOT NULL,
        at INTEGER NOT NULL,
        percent_used REAL NOT NULL,
        resets_at INTEGER,
        PRIMARY KEY (account_id, window_id, at)
    );
    CREATE INDEX usage_history_at ON usage_history (at);
    ALTER TABLE settings ADD COLUMN history_retention_days INTEGER NOT NULL DEFAULT 90;",
    // 3: tray mode and pinned Providers (NULL: the first 2 Providers added).
    "ALTER TABLE settings ADD COLUMN tray_mode TEXT NOT NULL DEFAULT 'pinned_providers';
    ALTER TABLE settings ADD COLUMN pinned_providers TEXT;",
    // 4: the connected Proxy Hub's URL (its management key is in the keychain).
    "CREATE TABLE proxy_hub (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        url TEXT NOT NULL
    );",
    // 5: a Reset Credit spend whose request may have been sent, one per Account (ticket #27):
    // written before the request, deleted on the Provider's final answer.
    "CREATE TABLE pending_spend (
        account_id TEXT PRIMARY KEY,
        spend_key TEXT NOT NULL,
        kind TEXT NOT NULL,
        org TEXT,
        credit TEXT NOT NULL,
        credit_count INTEGER NOT NULL,
        ends_at INTEGER
    );",
    // 6: appearance (system, light, dark) and the user's Account order (NULL: after the ordered
    // ones, by id).
    "ALTER TABLE settings ADD COLUMN appearance TEXT NOT NULL DEFAULT 'system';
    ALTER TABLE accounts ADD COLUMN position INTEGER;",
    // 7: each Account's last successful read (ticket #28), so a failed read keeps it for the
    // Usage Feed's last_read_at. NULL: never read successfully.
    "ALTER TABLE accounts ADD COLUMN last_read_at INTEGER;",
    // 8: whether the user renamed the Account. 0: a Detected or Proxy Hub Account's label follows
    // its Provider's read. Rows from before this version count as not renamed.
    "ALTER TABLE accounts ADD COLUMN label_set INTEGER NOT NULL DEFAULT 0;",
    // 9: the Account's place among the Pinned Accounts the tray title shows (lowest first).
    // NULL: not pinned. The tray_mode and pinned_providers columns of schema 3 are no longer read.
    "ALTER TABLE accounts ADD COLUMN pin INTEGER;",
    // 10: the global shortcut that toggles the popup. NULL: the platform default; '': none;
    // else an accelerator ("super+shift+u").
    "ALTER TABLE settings ADD COLUMN popup_shortcut TEXT;",
    // 11: in-app update preferences (ADR 0005): channel (stable|beta) and the skipped version.
    "CREATE TABLE update_prefs (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        channel TEXT NOT NULL,
        skipped_version TEXT
    );",
    // 12: the Burning fast and Use it or lose it notification switches (off by default, as in
    // OpenUsage) and the clock's time format (auto: the system's 12/24-hour choice).
    "ALTER TABLE settings ADD COLUMN notify_burning_fast INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE settings ADD COLUMN notify_use_it_or_lose_it INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE settings ADD COLUMN time_format TEXT NOT NULL DEFAULT 'auto';",
    // 13: display preferences (OpenUsage parity): reset and amount display, Default Tab, Privacy
    // Mode, Unify Accounts per Provider. No row: the defaults.
    "CREATE TABLE display_prefs (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        reset_display TEXT NOT NULL,
        amount_display TEXT NOT NULL,
        default_tab TEXT NOT NULL,
        privacy_mode INTEGER NOT NULL,
        unify_claude INTEGER NOT NULL,
        unify_codex INTEGER NOT NULL
    );",
    // 14: Renewal Dates removed (owner decision): their table, their lead-days setting and their
    // notification ledger keys (`renewal-soon|…`, `renewal-day|…`).
    "DROP TABLE renewal_dates;
    ALTER TABLE settings DROP COLUMN renewal_lead_days;
    DELETE FROM notification_ledger
     WHERE substr(event_key, 1, 13) = 'renewal-soon|' OR substr(event_key, 1, 12) = 'renewal-day|';",
    // 15: per-limit choices from the popup's limit menu (OpenUsage parity): a limit pinned to the
    // Priority tab, or hidden from both tabs. A row exists only while one of them is set.
    "CREATE TABLE limit_prefs (
        account_id TEXT NOT NULL,
        window_id TEXT NOT NULL,
        pinned INTEGER NOT NULL DEFAULT 0,
        hidden INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (account_id, window_id)
    );",
    // 16: each history sample keeps the window length its read reported (NULL: not reported, or
    // stored before this version), so the Notifier rebuilt at launch judges "did not hold at the
    // previous reading" by that reading's own length (review chunk B closure P1 notify.rs:391).
    "ALTER TABLE usage_history ADD COLUMN duration_secs INTEGER;",
];

/// One limit's choices from the limit menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitPref {
    pub account: AccountId,
    /// The Usage Window id.
    pub window: String,
    /// Pinned to the Priority tab.
    pub pinned: bool,
    /// Hidden from both popup tabs.
    pub hidden: bool,
}

/// The schema version this build writes.
pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

const DAY_SECS: i64 = 86_400;

/// In-app update preferences (ADR 0005).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdatePrefs {
    pub channel: Channel,
    /// The version the user chose to skip; never offered again.
    pub skipped: Option<Version>,
}

impl Default for UpdatePrefs {
    fn default() -> Self {
        UpdatePrefs {
            channel: Channel::Stable,
            skipped: None,
        }
    }
}

#[derive(Debug)]
pub enum StoreError {
    /// An SQLite call failed; `op` names the operation.
    Sqlite { op: &'static str, source: rusqlite::Error },
    /// The database was written by a newer Headroom.
    NewerSchema { found: u32, known: u32 },
    /// A stored value does not decode.
    BadValue { column: &'static str, value: String },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Sqlite { op, source } => write!(f, "state store: {op} failed: {source}"),
            StoreError::NewerSchema { found, known } => write!(
                f,
                "state store: schema version {found} is newer than this build knows ({known})"
            ),
            StoreError::BadValue { column, value } => {
                write!(f, "state store: bad value in {column}: {value:?}")
            }
        }
    }
}

impl std::error::Error for StoreError {}

fn sql(op: &'static str) -> impl FnOnce(rusqlite::Error) -> StoreError {
    move |source| StoreError::Sqlite { op, source }
}

fn bad(column: &'static str, value: impl fmt::Display) -> StoreError {
    StoreError::BadValue {
        column,
        value: value.to_string(),
    }
}

/// A window length as the `usage_history.duration_secs` column stores it (SQLite integers are i64).
fn duration_column(d: Option<u64>) -> Result<Option<i64>, StoreError> {
    d.map(|d| i64::try_from(d).map_err(|_| bad("usage_history.duration_secs", d)))
        .transpose()
}

/// How often usage refreshes: 1 minute to 1 day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefreshInterval(u32);

impl RefreshInterval {
    pub const MIN_SECS: u32 = 60;
    pub const MAX_SECS: u32 = 86_400;

    pub fn from_secs(secs: u32) -> Option<Self> {
        (Self::MIN_SECS..=Self::MAX_SECS).contains(&secs).then_some(Self(secs))
    }

    pub fn secs(self) -> u32 {
        self.0
    }
}

/// The screen corner the popup opens in on Linux, where the tray reports no icon position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl PopupCorner {
    pub const ALL: [PopupCorner; 4] = [
        PopupCorner::TopLeft,
        PopupCorner::TopRight,
        PopupCorner::BottomLeft,
        PopupCorner::BottomRight,
    ];

    pub fn key(self) -> &'static str {
        match self {
            PopupCorner::TopLeft => "top_left",
            PopupCorner::TopRight => "top_right",
            PopupCorner::BottomLeft => "bottom_left",
            PopupCorner::BottomRight => "bottom_right",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.key() == key)
    }
}

/// Light or dark windows (docs/design.md, General: Appearance).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    /// Follow the system setting (default).
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn key(self) -> &'static str {
        match self {
            Appearance::System => "system",
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.key() == key)
    }

    /// Whether windows draw dark, given the system's setting.
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Appearance::System => system_dark,
            Appearance::Light => false,
            Appearance::Dark => true,
        }
    }
}

/// The global shortcut that toggles the popup (Settings → General).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PopupShortcut {
    /// The platform's default (⌘⇧U on macOS, Ctrl+Shift+U on Windows, Ctrl+Alt+U on Linux).
    Default,
    /// Cleared by the user: no global shortcut.
    Off,
    /// A recorded accelerator in Rune's `Shortcut` text form, such as `ctrl+alt+h`. Never empty.
    Custom(String),
}

impl PopupShortcut {
    /// The stored column value: NULL for Default, '' for Off.
    fn column(&self) -> Option<&str> {
        match self {
            PopupShortcut::Default => None,
            PopupShortcut::Off => Some(""),
            PopupShortcut::Custom(a) => Some(a),
        }
    }

    fn from_column(v: Option<String>) -> Self {
        match v {
            None => PopupShortcut::Default,
            Some(a) if a.is_empty() => PopupShortcut::Off,
            Some(a) => PopupShortcut::Custom(a),
        }
    }
}

/// How clock times are written (Settings → General: Time format).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeFormat {
    /// The system's 12/24-hour choice (default).
    Auto,
    H12,
    H24,
}

impl TimeFormat {
    pub const ALL: [TimeFormat; 3] = [TimeFormat::Auto, TimeFormat::H12, TimeFormat::H24];

    /// The stored text: never rename one.
    pub fn key(self) -> &'static str {
        match self {
            TimeFormat::Auto => "auto",
            TimeFormat::H12 => "12h",
            TimeFormat::H24 => "24h",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.key() == key)
    }

    /// Whether clock times use 24 hours, given the system's choice.
    pub fn uses_24h(self, system_24h: bool) -> bool {
        match self {
            TimeFormat::Auto => system_24h,
            TimeFormat::H12 => false,
            TimeFormat::H24 => true,
        }
    }
}

/// Why a pin was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinRefused {
    /// A 4th Pinned Account: "Unpin one first".
    Full,
}

/// At most this many Accounts are pinned to the tray title.
pub const MAX_PINNED: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub refresh_interval: RefreshInterval,
    /// Usage Window percentages that trigger a notification (default 80 and 95).
    pub thresholds: Vec<Percent>,
    pub launch_at_login: bool,
    pub linux_popup_corner: PopupCorner,
    /// Days usage history samples are kept (default 90).
    pub history_retention_days: u16,
    pub appearance: Appearance,
    pub popup_shortcut: PopupShortcut,
    /// Notify when a Usage Window would run out before its Window Reset (default off).
    pub notify_burning_fast: bool,
    /// Notify when a window longer than a day resets within 24 h with over 50% left (default off).
    pub notify_use_it_or_lose_it: bool,
    pub time_format: TimeFormat,
}

impl Default for Settings {
    fn default() -> Self {
        let pct = |v| Percent::clamped(v).expect("constant percent is finite");
        Self {
            refresh_interval: RefreshInterval(300),
            thresholds: vec![pct(80.0), pct(95.0)],
            launch_at_login: false,
            linux_popup_corner: PopupCorner::TopRight,
            history_retention_days: 90,
            appearance: Appearance::System,
            popup_shortcut: PopupShortcut::Default,
            notify_burning_fast: false,
            notify_use_it_or_lose_it: false,
            time_format: TimeFormat::Auto,
        }
    }
}

/// One Usage Window's percent at one successful read.
#[derive(Clone, Debug, PartialEq)]
pub struct HistorySample {
    pub account_id: AccountId,
    pub window_id: String,
    pub at: UnixTime,
    pub percent_used: Percent,
    pub resets_at: Option<UnixTime>,
    /// The window length the read reported; None when it reported none (or the sample predates
    /// schema 16).
    pub duration_secs: Option<u64>,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Opens (or creates) the database at `path` and migrates it to [`SCHEMA_VERSION`].
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        Self::open_at(path, SCHEMA_VERSION)
    }

    /// Opens the database and migrates it only up to `version`: the older schemas the
    /// migration test starts from. The app always uses [`Store::open`].
    #[doc(hidden)]
    pub fn open_at(path: &Path, version: u32) -> Result<Self, StoreError> {
        Self::open_with(path, version, "")
    }

    /// Opens the database, applies `pragmas` (empty: none) and only then migrates.
    fn open_with(path: &Path, version: u32, pragmas: &str) -> Result<Self, StoreError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| bad("data directory", format!("{}: {e}", dir.display())))?;
        }
        let conn = Connection::open(path).map_err(sql("open database"))?;
        if !pragmas.is_empty() {
            conn.execute_batch(pragmas).map_err(sql("set pragmas"))?;
        }
        let store = Self { conn };
        store.migrate(version)?;
        Ok(store)
    }

    /// Property tests only: [`Store::open`] with the journal in memory and no fsync (`journal_mode=MEMORY`,
    /// `synchronous=OFF`), set before the migrations run (each migration is its own committed transaction).
    /// Same schema, queries and reopen behaviour; no crash durability.
    #[doc(hidden)]
    pub fn open_for_tests(path: &Path) -> Result<Self, StoreError> {
        Self::open_with(
            path,
            SCHEMA_VERSION,
            "PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF;",
        )
    }

    pub fn schema_version(&self) -> Result<u32, StoreError> {
        self.conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(sql("read schema version"))
    }

    /// Migrates one step at a time. Each step takes the write lock first (`BEGIN IMMEDIATE`, which
    /// waits up to the busy timeout for another process's step) and reads the version inside that
    /// transaction, so two processes opening an older database never run the same step twice.
    fn migrate(&self, target: u32) -> Result<(), StoreError> {
        let target = target.min(SCHEMA_VERSION);
        loop {
            let found = self.schema_version()?;
            if found > SCHEMA_VERSION {
                return Err(StoreError::NewerSchema {
                    found,
                    known: SCHEMA_VERSION,
                });
            }
            if found >= target {
                return Ok(());
            }
            let tx = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)
                .map_err(sql("begin migration"))?;
            let v = self.schema_version()?;
            if v == found {
                tx.execute_batch(MIGRATIONS[v as usize])
                    .map_err(sql("migrate schema"))?;
                tx.pragma_update(None, "user_version", v + 1)
                    .map_err(sql("write schema version"))?;
            }
            // Another process moved the version on meanwhile: nothing to do in this step.
            tx.commit().map_err(sql("commit migration"))?;
        }
    }

    // Accounts

    /// Inserts the Account, or replaces its Provider, Account Source, label and hidden flag.
    pub fn save_account(&self, a: &AccountRecord) -> Result<(), StoreError> {
        self.conn
            .execute(
                "INSERT INTO accounts (id, provider, source, label, hidden) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (id) DO UPDATE SET provider = ?2, source = ?3, label = ?4, hidden = ?5",
                params![a.id.as_str(), a.provider.key(), a.source.key(), a.label, a.hidden],
            )
            .map_err(sql("save account"))?;
        Ok(())
    }

    /// Adds a newly found Account; an Account already stored keeps its label and hidden flag.
    pub fn add_account_if_new(&self, a: &AccountRecord) -> Result<(), StoreError> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO accounts (id, provider, source, label, hidden) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![a.id.as_str(), a.provider.key(), a.source.key(), a.label, a.hidden],
            )
            .map_err(sql("add account"))?;
        Ok(())
    }

    pub fn set_hidden(&self, id: &AccountId, hidden: bool) -> Result<(), StoreError> {
        self.update_one(
            "set hidden flag",
            "UPDATE accounts SET hidden = ?2 WHERE id = ?1",
            params![id.as_str(), hidden],
            id,
        )
    }

    /// Renames the Account. From then on its label no longer follows the Provider's reads.
    pub fn set_label(&self, id: &AccountId, label: &str) -> Result<(), StoreError> {
        self.update_one(
            "set label",
            "UPDATE accounts SET label = ?2, label_set = 1 WHERE id = ?1",
            params![id.as_str(), label],
            id,
        )
    }

    fn update_one(
        &self,
        op: &'static str,
        stmt: &str,
        params: &[&dyn rusqlite::ToSql],
        id: &AccountId,
    ) -> Result<(), StoreError> {
        match self.conn.execute(stmt, params).map_err(sql(op))? {
            0 => Err(bad("accounts.id", format!("no Account {id}"))),
            _ => Ok(()),
        }
    }

    /// Removes the Account with its history and notification ledger entries (signed
    /// in again, it is notified as a new Account).
    ///
    /// Its pending Reset Credit spend stays: a row there is a request that may have reached the
    /// Provider with no final answer yet. Deleting it would let the Account, signed in again, spend
    /// a second credit under a fresh key; kept, the retry reuses the stored key.
    pub fn remove_account(&self, id: &AccountId) -> Result<(), StoreError> {
        let tx = self.conn.unchecked_transaction().map_err(sql("begin remove account"))?;
        for stmt in [
            "DELETE FROM accounts WHERE id = ?1",
            "DELETE FROM usage_history WHERE account_id = ?1",
            "DELETE FROM limit_prefs WHERE account_id = ?1",
        ] {
            tx.execute(stmt, [id.as_str()]).map_err(sql("remove account"))?;
        }
        // Every ledger key is `<kind>|<escaped account id>|…` (notify.rs), and kinds hold no `|`.
        tx.execute(
            "DELETE FROM notification_ledger WHERE substr(event_key, instr(event_key, '|') + 1, length(?1)) = ?1",
            [format!("{}|", crate::notify::ledger_account_part(id.as_str()))],
        )
        .map_err(sql("remove account notifications"))?;
        tx.commit().map_err(sql("commit remove account"))
    }

    /// Every limit pinned to Priority or hidden (limit menu), in (Account, window) order.
    pub fn limit_prefs(&self) -> Result<Vec<LimitPref>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT account_id, window_id, pinned, hidden FROM limit_prefs ORDER BY account_id, window_id")
            .map_err(sql("list limit prefs"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(LimitPref {
                    account: AccountId::new(r.get::<_, String>(0)?),
                    window: r.get(1)?,
                    pinned: r.get(2)?,
                    hidden: r.get(3)?,
                })
            })
            .map_err(sql("list limit prefs"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql("list limit prefs"))?;
        Ok(rows)
    }

    /// Pins (Priority) or hides a limit, or clears either; a limit with neither set has no row.
    pub fn set_limit_pref(
        &self,
        account: &AccountId,
        window: &str,
        pinned: bool,
        hidden: bool,
    ) -> Result<(), StoreError> {
        let result = if pinned || hidden {
            self.conn.execute(
                "INSERT INTO limit_prefs (account_id, window_id, pinned, hidden) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (account_id, window_id) DO UPDATE SET pinned = ?3, hidden = ?4",
                params![account.as_str(), window, pinned, hidden],
            )
        } else {
            self.conn.execute(
                "DELETE FROM limit_prefs WHERE account_id = ?1 AND window_id = ?2",
                params![account.as_str(), window],
            )
        };
        result.map(|_| ()).map_err(sql("save limit pref"))
    }

    /// The Pinned Accounts in pin order (the order they were pinned): the tray title shows their
    /// percentages in this order (docs/design.md, Tray).
    pub fn pinned_accounts(&self) -> Result<Vec<AccountId>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM accounts WHERE pin IS NOT NULL ORDER BY pin")
            .map_err(sql("list pinned accounts"))?;
        let ids = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(sql("list pinned accounts"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql("list pinned accounts"))?;
        Ok(ids.into_iter().map(AccountId::new).collect())
    }

    /// Pins the Account after the pinned ones, or unpins it. Pinning one already pinned or
    /// unpinning one not pinned changes nothing. A pin beyond [`MAX_PINNED`] is refused.
    pub fn set_pinned(&self, id: &AccountId, on: bool) -> Result<Result<(), PinRefused>, StoreError> {
        let tx = self.conn.unchecked_transaction().map_err(sql("begin pin"))?;
        let current: Option<Option<i64>> = tx
            .query_row("SELECT pin FROM accounts WHERE id = ?1", [id.as_str()], |r| r.get(0))
            .optional()
            .map_err(sql("read pin"))?;
        let Some(current) = current else {
            return Err(bad("accounts.id", format!("no Account {id}")));
        };
        match (on, current) {
            (true, Some(_)) | (false, None) => return Ok(Ok(())),
            (true, None) => {
                let (count, last): (i64, Option<i64>) = tx
                    .query_row(
                        "SELECT COUNT(*), MAX(pin) FROM accounts WHERE pin IS NOT NULL",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(sql("count pins"))?;
                if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_PINNED {
                    return Ok(Err(PinRefused::Full));
                }
                tx.execute(
                    "UPDATE accounts SET pin = ?2 WHERE id = ?1",
                    params![id.as_str(), last.unwrap_or(0) + 1],
                )
                .map_err(sql("pin account"))?;
            }
            (false, Some(_)) => {
                tx.execute("UPDATE accounts SET pin = NULL WHERE id = ?1", [id.as_str()])
                    .map_err(sql("unpin account"))?;
            }
        }
        tx.commit().map_err(sql("commit pin"))?;
        Ok(Ok(()))
    }

    /// Stores the user's Account order: `ids[i]` gets position i; Accounts not listed keep theirs.
    pub fn set_account_order(&self, ids: &[AccountId]) -> Result<(), StoreError> {
        let tx = self.conn.unchecked_transaction().map_err(sql("begin account order"))?;
        for (i, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE accounts SET position = ?2 WHERE id = ?1",
                params![id.as_str(), i as i64],
            )
            .map_err(sql("set account order"))?;
        }
        tx.commit().map_err(sql("commit account order"))
    }

    /// Every stored Account in the user's order (Settings drag), then the unordered ones by id.
    pub fn accounts(&self) -> Result<Vec<AccountRecord>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, provider, source, label, hidden FROM accounts ORDER BY position IS NULL, position, id")
            .map_err(sql("list accounts"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            })
            .map_err(sql("list accounts"))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, provider, source, label, hidden) = row.map_err(sql("list accounts"))?;
            out.push(AccountRecord {
                id: AccountId::new(id),
                provider: ProviderId::from_key(&provider).ok_or_else(|| bad("accounts.provider", &provider))?,
                source: AccountSource::from_key(&source).ok_or_else(|| bad("accounts.source", &source))?,
                label,
                hidden,
            });
        }
        Ok(out)
    }

    // Reset Credit spends

    /// Stores the Account's pending spend before its request is sent; an existing one is kept
    /// (it is the same spend: the lifecycle reuses it until a final answer).
    pub fn put_pending_spend(&self, account: &AccountId, p: &crate::spend::Pending) -> Result<(), StoreError> {
        let o = &p.offer;
        self.conn
            .execute(
                "INSERT INTO pending_spend (account_id, spend_key, kind, org, credit, credit_count, ends_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (account_id) DO NOTHING",
                params![
                    account.as_str(),
                    p.key.as_str(),
                    o.kind.key(),
                    o.org,
                    o.credit,
                    o.count,
                    o.ends_at
                ],
            )
            .map_err(sql("store pending spend"))?;
        match self.pending_spends()?.into_iter().find(|(a, _)| a == account) {
            Some((_, stored)) if stored == *p => Ok(()),
            Some((_, stored)) => Err(bad(
                "pending_spend.spend_key",
                format!("{account} already holds the pending spend {:?}", stored.key),
            )),
            None => Err(bad("pending_spend.account_id", format!("{account} was not stored"))),
        }
    }

    /// Deletes the Account's pending spend (a final Provider answer) when it is still the spend
    /// under `key`: a late clear never deletes a newer spend's key.
    pub fn clear_pending_spend(&self, account: &AccountId, key: &crate::spend::SpendKey) -> Result<(), StoreError> {
        self.conn
            .execute(
                "DELETE FROM pending_spend WHERE account_id = ?1 AND spend_key = ?2",
                [account.as_str(), key.as_str()],
            )
            .map_err(sql("clear pending spend"))?;
        Ok(())
    }

    /// Every stored pending spend, by Account id.
    pub fn pending_spends(&self) -> Result<Vec<(AccountId, crate::spend::Pending)>, StoreError> {
        use crate::spend::{CreditKind, Offer, Pending, SpendKey};
        let mut stmt = self
            .conn
            .prepare("SELECT account_id, spend_key, kind, org, credit, credit_count, ends_at FROM pending_spend ORDER BY account_id")
            .map_err(sql("list pending spends"))?;
        type Row = (String, String, String, Option<String>, String, u32, Option<i64>);
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })
            .map_err(sql("list pending spends"))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, key, kind, org, credit, count, ends_at): Row = row.map_err(sql("list pending spends"))?;
            out.push((
                AccountId::new(id),
                Pending {
                    key: SpendKey::new(key.clone()).map_err(|_| bad("pending_spend.spend_key", &key))?,
                    offer: Offer {
                        kind: CreditKind::from_key(&kind).ok_or_else(|| bad("pending_spend.kind", &kind))?,
                        org,
                        credit,
                        count,
                        ends_at,
                    },
                },
            ));
        }
        Ok(out)
    }

    // Settings

    /// The saved settings, or the defaults when none were saved.
    pub fn settings(&self) -> Result<Settings, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT refresh_interval_secs, thresholds, launch_at_login,
                        linux_popup_corner, history_retention_days, appearance, popup_shortcut,
                        notify_burning_fast, notify_use_it_or_lose_it, time_format
                 FROM settings WHERE id = 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, u32>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, u16>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, Option<String>>(6)?,
                        (r.get::<_, bool>(7)?, r.get::<_, bool>(8)?, r.get::<_, String>(9)?),
                    ))
                },
            )
            .optional()
            .map_err(sql("read settings"))?;
        let Some((interval, thresholds, login, corner, retention, appearance, shortcut, more)) = row else {
            return Ok(Settings::default());
        };
        Ok(Settings {
            refresh_interval: RefreshInterval::from_secs(interval)
                .ok_or_else(|| bad("settings.refresh_interval_secs", interval))?,
            thresholds: serde_json::from_str(&thresholds).map_err(|_| bad("settings.thresholds", &thresholds))?,
            launch_at_login: login,
            linux_popup_corner: PopupCorner::from_key(&corner)
                .ok_or_else(|| bad("settings.linux_popup_corner", &corner))?,
            history_retention_days: retention,
            appearance: Appearance::from_key(&appearance).ok_or_else(|| bad("settings.appearance", &appearance))?,
            popup_shortcut: PopupShortcut::from_column(shortcut),
            notify_burning_fast: more.0,
            notify_use_it_or_lose_it: more.1,
            time_format: TimeFormat::from_key(&more.2).ok_or_else(|| bad("settings.time_format", &more.2))?,
        })
    }

    pub fn save_settings(&self, s: &Settings) -> Result<(), StoreError> {
        let thresholds = serde_json::to_string(&s.thresholds).map_err(|e| bad("settings.thresholds", e))?;
        self.conn
            .execute(
                "INSERT INTO settings (id, refresh_interval_secs, thresholds, launch_at_login,
                                       linux_popup_corner, history_retention_days, appearance, popup_shortcut,
                                       notify_burning_fast, notify_use_it_or_lose_it, time_format)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT (id) DO UPDATE SET refresh_interval_secs = ?1, thresholds = ?2,
                   launch_at_login = ?3, linux_popup_corner = ?4,
                   history_retention_days = ?5, appearance = ?6, popup_shortcut = ?7,
                   notify_burning_fast = ?8, notify_use_it_or_lose_it = ?9, time_format = ?10",
                params![
                    s.refresh_interval.secs(),
                    thresholds,
                    s.launch_at_login,
                    s.linux_popup_corner.key(),
                    s.history_retention_days,
                    s.appearance.key(),
                    s.popup_shortcut.column(),
                    s.notify_burning_fast,
                    s.notify_use_it_or_lose_it,
                    s.time_format.key()
                ],
            )
            .map_err(sql("save settings"))?;
        Ok(())
    }

    /// The saved display preferences, or the defaults when none were saved.
    pub fn display_prefs(&self) -> Result<crate::display::DisplayPrefs, StoreError> {
        use crate::display::{AmountDisplay, DefaultTab, DisplayPrefs, ResetDisplay, Unify};
        let row = self
            .conn
            .query_row(
                "SELECT reset_display, amount_display, default_tab, privacy_mode, unify_claude, unify_codex
                 FROM display_prefs WHERE id = 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, bool>(3)?,
                        r.get::<_, bool>(4)?,
                        r.get::<_, bool>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(sql("read display prefs"))?;
        let Some((reset, amount, tab, privacy_mode, claude, codex)) = row else {
            return Ok(DisplayPrefs::default());
        };
        Ok(DisplayPrefs {
            reset: ResetDisplay::from_key(&reset).ok_or_else(|| bad("display_prefs.reset_display", &reset))?,
            amount: AmountDisplay::from_key(&amount).ok_or_else(|| bad("display_prefs.amount_display", &amount))?,
            default_tab: DefaultTab::from_key(&tab).ok_or_else(|| bad("display_prefs.default_tab", &tab))?,
            privacy_mode,
            unify: Unify { claude, codex },
        })
    }

    pub fn save_display_prefs(&self, p: &crate::display::DisplayPrefs) -> Result<(), StoreError> {
        self.conn
            .execute(
                "INSERT INTO display_prefs (id, reset_display, amount_display, default_tab, privacy_mode,
                                            unify_claude, unify_codex)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (id) DO UPDATE SET reset_display = ?1, amount_display = ?2, default_tab = ?3,
                   privacy_mode = ?4, unify_claude = ?5, unify_codex = ?6",
                params![
                    p.reset.key(),
                    p.amount.key(),
                    p.default_tab.key(),
                    p.privacy_mode,
                    p.unify.claude,
                    p.unify.codex
                ],
            )
            .map_err(sql("save display prefs"))?;
        Ok(())
    }

    /// The connected Proxy Hub's URL, if one is connected.
    pub fn proxy_hub(&self) -> Result<Option<HubUrl>, StoreError> {
        let url: Option<String> = self
            .conn
            .query_row("SELECT url FROM proxy_hub WHERE id = 1", [], |r| r.get(0))
            .optional()
            .map_err(sql("read proxy hub"))?;
        url.map(|u| HubUrl::parse(&u).map_err(|_| bad("proxy_hub.url", &u)))
            .transpose()
    }

    /// Connects (`Some`) or disconnects (`None`) the Proxy Hub.
    pub fn set_proxy_hub(&self, hub: Option<&HubUrl>) -> Result<(), StoreError> {
        match hub {
            Some(h) => self.conn.execute(
                "INSERT INTO proxy_hub (id, url) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET url = ?1",
                params![h.as_str()],
            ),
            None => self.conn.execute("DELETE FROM proxy_hub", []),
        }
        .map_err(sql("save proxy hub"))?;
        Ok(())
    }

    // In-app updates

    /// The update channel and skipped version; stable and none until saved.
    pub fn update_prefs(&self) -> Result<UpdatePrefs, StoreError> {
        let row: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT channel, skipped_version FROM update_prefs WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(sql("read update prefs"))?;
        let Some((channel, skipped)) = row else {
            return Ok(UpdatePrefs::default());
        };
        Ok(UpdatePrefs {
            channel: Channel::from_key(&channel).ok_or_else(|| bad("update_prefs.channel", &channel))?,
            skipped: skipped
                .map(|v| Version::parse(&v).ok_or_else(|| bad("update_prefs.skipped_version", &v)))
                .transpose()?,
        })
    }

    /// Saves the channel only: a skip saved meanwhile (by another Headroom process too) is kept.
    pub fn save_update_channel(&self, channel: Channel) -> Result<(), StoreError> {
        self.conn
            .execute(
                "INSERT INTO update_prefs (id, channel, skipped_version) VALUES (1, ?1, NULL)
                 ON CONFLICT(id) DO UPDATE SET channel = excluded.channel",
                params![channel.key()],
            )
            .map_err(sql("save update channel"))?;
        Ok(())
    }

    /// Saves the skipped version only: a channel saved meanwhile is kept.
    pub fn save_skipped_version(&self, skipped: Option<&Version>) -> Result<(), StoreError> {
        self.conn
            .execute(
                "INSERT INTO update_prefs (id, channel, skipped_version) VALUES (1, ?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET skipped_version = excluded.skipped_version",
                params![Channel::Stable.key(), skipped.map(|v| v.to_string())],
            )
            .map_err(sql("save skipped version"))?;
        Ok(())
    }

    // Snapshot and history

    /// The Snapshot of the last read, shown at launch before the first read finishes.
    pub fn last_snapshot(&self) -> Result<Option<Snapshot>, StoreError> {
        let json: Option<String> = self
            .conn
            .query_row("SELECT json FROM last_snapshot WHERE id = 1", [], |r| r.get(0))
            .optional()
            .map_err(sql("read last snapshot"))?;
        json.map(|j| serde_json::from_str(&j).map_err(|e| bad("last_snapshot.json", e)))
            .transpose()
    }

    /// Each Account's last successful read time, by Account id; Accounts never read successfully
    /// are left out.
    pub fn last_reads(&self) -> Result<Vec<(AccountId, UnixTime)>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, last_read_at FROM accounts WHERE last_read_at IS NOT NULL ORDER BY id")
            .map_err(sql("list last reads"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(sql("list last reads"))?;
        rows.map(|row| {
            let (id, at) = row.map_err(sql("list last reads"))?;
            Ok((AccountId::new(id), UnixTime(at)))
        })
        .collect()
    }

    /// Stores a finished read: the Snapshot, each newly seen Account, one history sample per
    /// Usage Window of each Account read successfully, and prunes samples older than the
    /// retention setting (counted back from the Snapshot's time). One transaction.
    ///
    /// Only a sign-in creates a signed-in Account: a signed-in Account that is not stored (removed
    /// while its read ran) is left out of everything here, so a Remove is never undone. Detected
    /// and Proxy Hub Accounts are added when first seen.
    pub fn record_read(&self, snapshot: &Snapshot) -> Result<(), StoreError> {
        let retention = self.settings()?.history_retention_days;
        let tx = self.conn.unchecked_transaction().map_err(sql("begin record read"))?;
        let mut kept = Vec::with_capacity(snapshot.accounts.len());
        for a in &snapshot.accounts {
            let stored = a.source != AccountSource::SignedIn
                || tx
                    .query_row("SELECT 1 FROM accounts WHERE id = ?1", [&a.id], |_| Ok(()))
                    .optional()
                    .map_err(sql("find account"))?
                    .is_some();
            if stored {
                kept.push(a.clone());
            }
        }
        let snapshot = &Snapshot {
            taken_at: snapshot.taken_at,
            accounts: kept,
        };
        let json = serde_json::to_string(snapshot).map_err(|e| bad("last_snapshot.json", e))?;
        tx.execute(
            "INSERT INTO last_snapshot (id, taken_at, json) VALUES (1, ?1, ?2)
             ON CONFLICT (id) DO UPDATE SET taken_at = ?1, json = ?2",
            params![snapshot.taken_at.0, json],
        )
        .map_err(sql("save snapshot"))?;
        for a in &snapshot.accounts {
            // A Detected or Proxy Hub label follows the read until the user renames the Account.
            tx.execute(
                "INSERT INTO accounts (id, provider, source, label, hidden) VALUES (?1, ?2, ?3, ?4, 0)
                 ON CONFLICT (id) DO UPDATE SET label = excluded.label
                 WHERE accounts.label_set = 0 AND accounts.source != 'signed_in'",
                params![a.id, a.provider.key(), a.source.key(), a.label],
            )
            .map_err(sql("add account"))?;
            if let AccountStatus::Ok(report) = &a.status {
                // Never moves backwards: a read stamped earlier (a clock change) leaves it.
                tx.execute(
                    "UPDATE accounts SET last_read_at = MAX(COALESCE(last_read_at, ?2), ?2) WHERE id = ?1",
                    params![a.id, snapshot.taken_at.0],
                )
                .map_err(sql("save last read time"))?;
                for w in &report.windows {
                    tx.execute(
                        "INSERT OR REPLACE INTO usage_history
                         (account_id, window_id, at, percent_used, resets_at, duration_secs)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![
                            a.id,
                            w.id,
                            snapshot.taken_at.0,
                            w.percent_used.value(),
                            w.resets_at.map(|t| t.0),
                            duration_column(w.duration_secs)?
                        ],
                    )
                    .map_err(sql("add history sample"))?;
                }
            }
        }
        tx.commit().map_err(sql("commit record read"))?;
        self.prune_history(snapshot.taken_at, retention)
    }

    /// Adds one history sample (also used to load history from elsewhere).
    pub fn add_sample(&self, s: &HistorySample) -> Result<(), StoreError> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO usage_history
                 (account_id, window_id, at, percent_used, resets_at, duration_secs)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    s.account_id.as_str(),
                    s.window_id,
                    s.at.0,
                    s.percent_used.value(),
                    s.resets_at.map(|t| t.0),
                    duration_column(s.duration_secs)?
                ],
            )
            .map_err(sql("add history sample"))?;
        Ok(())
    }

    /// Deletes samples taken more than `retention_days` days before `now`; a sample exactly
    /// `retention_days` old is kept.
    pub fn prune_history(&self, now: UnixTime, retention_days: u16) -> Result<(), StoreError> {
        let cutoff = now.0.saturating_sub(retention_days as i64 * DAY_SECS);
        self.conn
            .execute("DELETE FROM usage_history WHERE at < ?1", [cutoff])
            .map_err(sql("prune history"))?;
        Ok(())
    }

    /// Every history sample, ordered by Account, Usage Window and time.
    pub fn history(&self) -> Result<Vec<HistorySample>, StoreError> {
        self.history_since(UnixTime(i64::MIN))
    }

    /// The history samples taken at or after `since`, ordered by Account, Usage Window and time.
    /// The filter runs in SQL (index `usage_history_at`), so older samples are never loaded.
    pub fn history_since(&self, since: UnixTime) -> Result<Vec<HistorySample>, StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT account_id, window_id, at, percent_used, resets_at, duration_secs FROM usage_history
                 WHERE at >= ?1 ORDER BY account_id, window_id, at",
            )
            .map_err(sql("list history"))?;
        let rows = stmt
            .query_map([since.0], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, f64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                ))
            })
            .map_err(sql("list history"))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, window_id, at, pct, resets, duration) = row.map_err(sql("list history"))?;
            let duration_secs = duration
                .map(|d| u64::try_from(d).map_err(|_| bad("usage_history.duration_secs", d)))
                .transpose()?;
            out.push(HistorySample {
                account_id: AccountId::new(id),
                window_id,
                at: UnixTime(at),
                percent_used: Percent::clamped(pct).map_err(|_| bad("usage_history.percent_used", pct))?,
                resets_at: resets.map(UnixTime),
                duration_secs,
            });
        }
        Ok(out)
    }

    // Notification ledger

    /// Records the event `<prefix><time>` as notified, unless an entry with that prefix and a time
    /// at most `tolerance` seconds from `time` exists: then false (send nothing). One write
    /// transaction, so two processes never both record it.
    pub fn mark_notified_near(
        &self,
        prefix: &str,
        time: UnixTime,
        tolerance: i64,
        at: UnixTime,
    ) -> Result<bool, StoreError> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)
            .map_err(sql("begin mark notified"))?;
        let near = {
            let mut stmt = tx
                .prepare("SELECT substr(event_key, length(?1) + 1) FROM notification_ledger WHERE substr(event_key, 1, length(?1)) = ?1")
                .map_err(sql("read notification ledger"))?;
            let rest = stmt
                .query_map([prefix], |r| r.get::<_, String>(0))
                .map_err(sql("read notification ledger"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sql("read notification ledger"))?;
            rest.iter()
                .filter_map(|s| s.parse::<i64>().ok())
                .any(|t| (t - time.0).abs() <= tolerance)
        };
        if !near {
            tx.execute(
                "INSERT OR IGNORE INTO notification_ledger (event_key, notified_at) VALUES (?1, ?2)",
                params![format!("{prefix}{}", time.0), at.0],
            )
            .map_err(sql("mark notified"))?;
        }
        tx.commit().map_err(sql("commit mark notified"))?;
        Ok(!near)
    }

    /// Records that the event was notified. False when it already was (send nothing).
    pub fn mark_notified(&self, event_key: &str, at: UnixTime) -> Result<bool, StoreError> {
        let n = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO notification_ledger (event_key, notified_at) VALUES (?1, ?2)",
                params![event_key, at.0],
            )
            .map_err(sql("mark notified"))?;
        Ok(n == 1)
    }
}

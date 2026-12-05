//! State store file checks (ticket #4). Example-based: they check one database file's schema
//! history and its bytes, which no property or differential test reaches.

use std::path::PathBuf;

use headroom_core::{
    AccountId, DetectedAccount, DetectionError, HttpRequest, HttpResponse, HttpTransport, Percent, Pinned, Provider,
    ProviderError, ProviderId, RecordedTransport, Secret, SignInMethod, Snapshot, Store, StoreError, TrayMode,
    UnixTime, UsageReport, UsageWindow,
};
use rusqlite::Connection;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("headroom-store-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

// Requirement: opening a database with an older schema version migrates it forward and keeps
// its rows.
#[test]
fn older_schema_is_migrated_forward_keeping_rows() {
    let dir = temp_dir("migrate");
    let path = dir.join("state.sqlite3");
    {
        let v1 = Store::open_at(&path, 1).expect("create at schema 1");
        assert_eq!(v1.schema_version().expect("version"), 1);
    }
    {
        let conn = Connection::open(&path).expect("raw open");
        conn.execute_batch(
            "INSERT INTO accounts VALUES ('codex:acct-1', 'codex', 'detected', 'me@example.com', 1);
             INSERT INTO settings VALUES (1, 600, '[70.0]', 5, 1, 'bottom_left');",
        )
        .expect("rows at schema 1");
    }
    let store = Store::open(&path).expect("open migrates");
    assert_eq!(
        store.schema_version().expect("version"),
        headroom_core::store::SCHEMA_VERSION
    );
    let accounts = store.accounts().expect("accounts");
    assert_eq!(accounts.len(), 1);
    assert!(accounts[0].hidden);
    let settings = store.settings().expect("settings");
    assert_eq!(settings.refresh_interval.secs(), 600);
    assert_eq!(
        settings.history_retention_days, 90,
        "the column added by schema 2 defaults to 90 days"
    );
    assert_eq!(
        (settings.tray_mode, settings.pinned),
        (TrayMode::PinnedProviders, Pinned::FirstAdded),
        "schema 3 defaults: Pinned providers mode, the first 2 Providers added"
    );
    assert!(store.history().expect("history table exists").is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

// Requirement: two processes (here: connections on threads) opening an older database at the same
// time both succeed, and the schema is migrated exactly once (review finding, #4).
#[test]
fn concurrent_opens_of_an_older_database_all_succeed() {
    let dir = temp_dir("concurrent-migrate");
    for round in 0..20 {
        let path = dir.join(format!("state-{round}.sqlite3"));
        drop(Store::open_at(&path, 1).expect("create at schema 1"));
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let openers: Vec<_> = (0..4)
            .map(|_| {
                let (path, barrier) = (path.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    Store::open(&path).map(|s| s.schema_version().expect("version"))
                })
            })
            .collect();
        for o in openers {
            let version = o
                .join()
                .expect("opener thread")
                .unwrap_or_else(|e| panic!("round {round}: open failed: {e}"));
            assert_eq!(version, headroom_core::store::SCHEMA_VERSION);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// A database from a newer Headroom is refused, not rewritten.
#[test]
fn newer_schema_is_refused() {
    let dir = temp_dir("newer");
    let path = dir.join("state.sqlite3");
    drop(Store::open(&path).expect("create"));
    Connection::open(&path)
        .expect("raw open")
        .pragma_update(None, "user_version", 99)
        .expect("bump version");
    match Store::open(&path) {
        Err(StoreError::NewerSchema { found: 99, .. }) => {}
        other => panic!("expected NewerSchema, got {:?}", other.map(|_| ())),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

const TOKEN: &str = "eyJhbGciOiJub25lIn0.TOKEN-MUST-NOT-BE-STORED-7f3a9c.sig";

struct FakeProvider;

impl Provider for FakeProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Codex
    }
    fn sign_in_methods(&self) -> &'static [SignInMethod] {
        &[]
    }
    fn detect(&self) -> Result<Vec<DetectedAccount>, DetectionError> {
        Ok(vec![DetectedAccount {
            provider: ProviderId::Codex,
            label: "me@example.com".into(),
            provider_account_id: Some("acct-1".into()),
            source: PathBuf::from("/home/me/.codex/auth.json"),
            access_token: Secret::new(TOKEN.to_string()),
            expires_at: None,
        }])
    }
    fn read_usage(
        &self,
        account: &DetectedAccount,
        http: &dyn HttpTransport,
        _now: UnixTime,
    ) -> Result<UsageReport, ProviderError> {
        // Send the token the way a Provider module does, so it passes through the read.
        let _ = http.send(&HttpRequest::get("https://example.invalid/usage").bearer(account.access_token.clone()));
        Ok(UsageReport {
            reset_credits: None,
            subscription: Some("plus".into()),
            balances: Vec::new(),
            windows: vec![UsageWindow {
                id: "codex:primary".into(),
                label: "5-hour".into(),
                percent_used: Percent::clamped(42.0).expect("finite"),
                resets_at: Some(UnixTime(1_800_003_600)),
                duration_secs: Some(18_000),
            }],
        })
    }
}

// Requirement (spec, "Security"): the state store holds no token or key. A full read of an
// Account whose login carries a token is stored, and every database file is scanned for it.
#[test]
fn database_file_contains_no_token() {
    let dir = temp_dir("no-token");
    let path = dir.join("state.sqlite3");
    let store = Store::open(&path).expect("open");
    let snapshot = Snapshot::read_all(
        &[&FakeProvider],
        &RecordedTransport::new().respond("https://example.invalid/usage", HttpResponse::json(200, "{}")),
        UnixTime(1_800_000_000),
    );
    store.record_read(&snapshot).expect("record read");
    assert_eq!(store.history().expect("history").len(), 1, "the read was stored");
    assert_eq!(
        store.accounts().expect("accounts")[0].id,
        AccountId::new("codex:acct-1")
    );
    drop(store);
    let mut scanned = 0;
    for entry in std::fs::read_dir(&dir).expect("list dir") {
        let bytes = std::fs::read(entry.expect("entry").path()).expect("read db file");
        assert!(
            !bytes.windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes()),
            "a database file contains the token"
        );
        assert!(
            !bytes.windows(10).any(|w| w == b"TOKEN-MUST"),
            "a database file contains part of the token"
        );
        scanned += 1;
    }
    assert!(scanned >= 1);
    let _ = std::fs::remove_dir_all(&dir);
}

-- A state store at schema 8 written by Headroom 710144c (before Renewal Dates were removed):
-- one Account with a Renewal Date, renewal lead days 5, two renewal ledger keys and one login key;
-- then, through 710144c's Store API (put_pending_spend, set_proxy_hub, record_read), a held
-- pending spend, a Proxy Hub URL and a last Snapshot with synthetic non-secret sentinels.
-- Regenerate: load this file at 710144c and run those calls; dump with sqlite3 .dump.
PRAGMA foreign_keys=OFF;
BEGIN TRANSACTION;
CREATE TABLE accounts (
        id TEXT PRIMARY KEY,
        provider TEXT NOT NULL,
        source TEXT NOT NULL,
        label TEXT NOT NULL,
        hidden INTEGER NOT NULL DEFAULT 0
    , position INTEGER, last_read_at INTEGER, label_set INTEGER NOT NULL DEFAULT 0);
INSERT INTO accounts VALUES('codex:acct-1','codex','detected','me@example.com',0,NULL,1700000100,0);
CREATE TABLE renewal_dates (
        account_id TEXT PRIMARY KEY,
        date TEXT NOT NULL,
        recurrence TEXT NOT NULL
    );
INSERT INTO renewal_dates VALUES('codex:acct-1','2026-12-19','monthly');
CREATE TABLE settings (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        refresh_interval_secs INTEGER NOT NULL,
        thresholds TEXT NOT NULL,
        renewal_lead_days INTEGER NOT NULL,
        launch_at_login INTEGER NOT NULL,
        linux_popup_corner TEXT NOT NULL
    , history_retention_days INTEGER NOT NULL DEFAULT 90, tray_mode TEXT NOT NULL DEFAULT 'pinned_providers', pinned_providers TEXT, appearance TEXT NOT NULL DEFAULT 'system');
INSERT INTO settings VALUES(1,300,'[80.0,95.0]',5,0,'top_right',30,'pinned_providers',NULL,'system');
CREATE TABLE last_snapshot (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        taken_at INTEGER NOT NULL,
        json TEXT NOT NULL
    );
INSERT INTO last_snapshot VALUES(1,1700000100,'{"taken_at":1700000100,"accounts":[{"id":"codex:acct-1","provider":"codex","source":"detected","label":"me@example.com","status":{"Ok":{"subscription":"Plus","windows":[{"id":"5h","label":"5-hour","percent_used":63.0,"resets_at":1700010000,"duration_secs":18000}],"balances":[],"reset_credits":2}}}]}');
CREATE TABLE notification_ledger (
        event_key TEXT PRIMARY KEY,
        notified_at INTEGER NOT NULL
    );
INSERT INTO notification_ledger VALUES('renewal-soon|codex:acct-1|2026-12-19',1700000000);
INSERT INTO notification_ledger VALUES('renewal-day|codex:acct-1|2026-11-19',1700000000);
INSERT INTO notification_ledger VALUES('login|codex:acct-1|1700000000',1700000000);
CREATE TABLE usage_history (
        account_id TEXT NOT NULL,
        window_id TEXT NOT NULL,
        at INTEGER NOT NULL,
        percent_used REAL NOT NULL,
        resets_at INTEGER,
        PRIMARY KEY (account_id, window_id, at)
    );
INSERT INTO usage_history VALUES('codex:acct-1','5h',1700000000,42.0,NULL);
INSERT INTO usage_history VALUES('codex:acct-1','5h',1700000100,63.0,1700010000);
CREATE TABLE proxy_hub (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        url TEXT NOT NULL
    );
INSERT INTO proxy_hub VALUES(1,'http://127.0.0.1:8317');
CREATE TABLE pending_spend (
        account_id TEXT PRIMARY KEY,
        spend_key TEXT NOT NULL,
        kind TEXT NOT NULL,
        org TEXT,
        credit TEXT NOT NULL,
        credit_count INTEGER NOT NULL,
        ends_at INTEGER
    );
INSERT INTO pending_spend VALUES('codex:acct-1','hr-sentinel-key-1','full','org-sentinel','credit-sentinel',2,1900000000);
CREATE INDEX usage_history_at ON usage_history (at);
COMMIT;
PRAGMA user_version = 8;

//! The Usage Feed file (ticket #5): written atomically, user-only permissions, never a secret.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use headroom_core::{
    AccountSnapshot, AccountSource, AccountStatus, HttpResponse, Percent, ProviderId, RecordedTransport, Snapshot,
    UnixTime, UsageReport, UsageWindow,
};
use headroom_feed::Feed;
use headroom_providers::CodexProvider;

const NOW: i64 = 1_796_400_000;

fn temp_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("headroom-feed-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A Snapshot with `n` Accounts, so feeds of different sizes alternate.
fn snapshot(n: usize) -> Snapshot {
    Snapshot {
        taken_at: UnixTime(NOW),
        accounts: (0..n)
            .map(|i| AccountSnapshot {
                id: format!("codex:acct-{i}"),
                provider: ProviderId::Codex,
                source: AccountSource::Detected,
                label: format!("user{i}@example.com"),
                status: AccountStatus::Ok(UsageReport {
                    reset_credits: None,
                    subscription: Some("plus".into()),
                    balances: Vec::new(),
                    windows: vec![UsageWindow {
                        id: "codex:primary".into(),
                        label: "5-hour".into(),
                        percent_used: Percent::clamped(i as f64).unwrap(),
                        resets_at: Some(UnixTime(NOW + 3600)),
                        duration_secs: Some(18_000),
                    }],
                }),
            })
            .collect(),
    }
}

// Requirement: a reader polling the file during repeated writes never sees a partial or invalid
// JSON document.
#[test]
fn reader_never_sees_a_partial_document() {
    let path = headroom_feed::path_in(&temp_dir("atomic"));
    let small = Feed::from_snapshot(&snapshot(1), UnixTime(NOW)).unwrap();
    let large = Feed::from_snapshot(&snapshot(400), UnixTime(NOW)).unwrap();
    headroom_feed::write(&path, &small).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let reader = {
        let (path, done) = (path.clone(), done.clone());
        std::thread::spawn(move || {
            let mut reads = 0u32;
            while !done.load(Ordering::Relaxed) {
                let text = std::fs::read_to_string(&path).expect("the feed file always exists");
                let feed: Feed =
                    serde_json::from_str(&text).unwrap_or_else(|e| panic!("torn read ({} bytes): {e}", text.len()));
                assert!(feed.accounts.len() == 1 || feed.accounts.len() == 400);
                reads += 1;
            }
            reads
        })
    };
    for i in 0..300 {
        headroom_feed::write(&path, if i % 2 == 0 { &large } else { &small }).unwrap();
    }
    done.store(true, Ordering::Relaxed);
    let reads = reader.join().expect("reader saw only whole documents");
    assert!(reads > 0);
    let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n != headroom_feed::FILE_NAME)
        .collect();
    assert!(leftovers.is_empty(), "temporary files left: {leftovers:?}");
}

// Requirement: overlapping writes (two refreshes at once) each succeed, and a reader polling the
// file never sees a partial, interleaved or invalid JSON document (review finding P1, #5).
#[test]
fn concurrent_writers_never_tear_the_feed() {
    let dir = temp_dir("concurrent");
    let path = headroom_feed::path_in(&dir);
    let small = Arc::new(Feed::from_snapshot(&snapshot(1), UnixTime(NOW)).unwrap());
    let large = Arc::new(Feed::from_snapshot(&snapshot(400), UnixTime(NOW)).unwrap());
    headroom_feed::write(&path, &small).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let reader = {
        let (path, done) = (path.clone(), done.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                // Windows: a rename can briefly fail to open the file; a missing file never happens.
                let Ok(text) = std::fs::read_to_string(&path) else {
                    assert!(path.exists(), "the feed file always exists");
                    continue;
                };
                let feed: Feed =
                    serde_json::from_str(&text).unwrap_or_else(|e| panic!("torn read ({} bytes): {e}", text.len()));
                assert!(feed.accounts.len() == 1 || feed.accounts.len() == 400);
            }
        })
    };
    let writers: Vec<_> = (0..4)
        .map(|w| {
            let (path, small, large) = (path.clone(), small.clone(), large.clone());
            std::thread::spawn(move || {
                for i in 0..100 {
                    let feed = if (i + w) % 2 == 0 { &large } else { &small };
                    headroom_feed::write(&path, feed).unwrap_or_else(|e| panic!("writer {w} write {i}: {e}"));
                }
            })
        })
        .collect();
    for w in writers {
        w.join().expect("every overlapping write succeeds");
    }
    done.store(true, Ordering::Relaxed);
    reader.join().expect("reader saw only whole documents");
    let text = std::fs::read_to_string(&path).unwrap();
    serde_json::from_str::<Feed>(&text).expect("the final feed is whole");
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n != headroom_feed::FILE_NAME)
        .collect();
    assert!(leftovers.is_empty(), "temporary files left: {leftovers:?}");
}

// Requirement: the feed file is readable only by the current user on macOS and Linux.
#[cfg(unix)]
#[test]
fn feed_file_is_user_only() {
    use std::os::unix::fs::PermissionsExt;
    let path = headroom_feed::path_in(&temp_dir("mode"));
    // An existing world-readable file is replaced by a user-only one.
    std::fs::write(&path, "{}").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    headroom_feed::write(&path, &Feed::from_snapshot(&snapshot(1), UnixTime(NOW)).unwrap()).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "mode {mode:o}");
}

fn jwt(payload: &str) -> String {
    format!(
        "{}.{}.sig",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#),
        URL_SAFE_NO_PAD.encode(payload)
    )
}

// Requirement: the feed never contains a token or key. Reads a Codex Detected Account whose login
// holds known secrets, writes the feed, and scans the file for every secret and every part of it.
#[test]
fn feed_contains_no_stored_secret() {
    let home = temp_dir("secrets-home");
    let access = jwt(&format!(r#"{{"exp":{},"nonce":"access-secret-7f3a"}}"#, NOW + 3600));
    let id_token = jwt(r#"{"email":"someone@example.com","nonce":"id-secret-91bc"}"#);
    let refresh = "refresh-secret-5d2e";
    let api_key = "sk-api-key-secret-c4e8";
    let auth = serde_json::json!({
        "OPENAI_API_KEY": api_key,
        "tokens": {
            "id_token": id_token,
            "access_token": access,
            "refresh_token": refresh,
            "account_id": "acct-123"
        }
    });
    std::fs::write(home.join("auth.json"), auth.to_string()).unwrap();
    let provider = CodexProvider::with_home(home);
    let body = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../providers/tests/fixtures/codex/plus-both-windows.json"
    ))
    .unwrap();
    let http = RecordedTransport::new().respond(
        "https://chatgpt.com/backend-api/wham/usage",
        HttpResponse::json(200, body),
    );
    let snap = Snapshot::read_all(&[&provider], &http, UnixTime(NOW));
    assert!(
        matches!(snap.accounts[0].status, AccountStatus::Ok(_)),
        "{:?}",
        snap.accounts[0].status
    );

    let path = headroom_feed::path_in(&temp_dir("secrets"));
    headroom_feed::write(&path, &Feed::from_snapshot(&snap, UnixTime(NOW)).unwrap()).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("someone@example.com"),
        "the feed holds the Account: {text}"
    );

    let mut secrets = vec![access.clone(), id_token.clone(), refresh.to_owned(), api_key.to_owned()];
    // Each JWT segment on its own too, so a partial leak is caught.
    secrets.extend(
        access
            .split('.')
            .chain(id_token.split('.'))
            .filter(|s| s.len() > 8)
            .map(str::to_owned),
    );
    secrets.extend(["access-secret-7f3a", "id-secret-91bc"].map(str::to_owned));
    for s in &secrets {
        assert!(!text.contains(s.as_str()), "the feed leaks a secret: {s}");
    }
}

//! Live tests of the secret store against the OS keychain (ticket #3): macOS Keychain, Windows
//! Credential Manager, Linux Secret Service. Example-based on purpose: no end-to-end, property or
//! differential test reaches a live OS keychain (spec, "Testing Decisions", seam 4).
//!
//! Each test writes synthetic values (never a real token) under a key unique to the run, checks
//! the entries with the OS's own tool (security, cmdkey, secret-tool) and deletes them. Assertions
//! never format a secret: `Secret` redacts itself and OS tool output is only searched, not shown.
//!
//! `#[ignore]`d: they never run on the owner's Mac by default. scripts/verify.sh runs them with
//! `--ignored` in CI (CI=true) or when HEADROOM_KEYCHAIN_LIVE=1 is set.

use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use headroom::keychain::{BUNDLE_ID, system_store};
use headroom_core::{AccountKey, Secret, SecretStore, TokenRecord, UnixTime};

fn unique_key(test: &str) -> AccountKey {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after 1970")
        .as_nanos();
    AccountKey::new(format!("live-test-{test}-{}-{nanos}", std::process::id())).expect("valid key")
}

fn entry(key: &AccountKey, index: usize) -> String {
    if index == 0 {
        format!("{BUNDLE_ID}/{key}")
    } else {
        format!("{BUNDLE_ID}/{key}#{index}")
    }
}

/// A synthetic token of `len` printable bytes that differs per `seed`.
fn fake_token(len: usize, seed: u8) -> String {
    (0..len)
        .map(|i| char::from(b'A' + ((i as u8).wrapping_mul(7).wrapping_add(seed)) % 26))
        .collect()
}

/// Whether the OS's own keychain tool lists the entry `service`. Its output is searched, never printed.
fn os_tool_sees(service: &str) -> bool {
    if cfg!(target_os = "macos") {
        // Without -g/-w, security prints attributes only. Exit 0: found; 44: not found.
        let out = Command::new("security")
            .args(["find-generic-password", "-s", service])
            .output()
            .expect("run security");
        match out.status.code() {
            Some(0) => true,
            Some(44) => false,
            code => panic!("security find-generic-password for {service} exited with {code:?}"),
        }
    } else if cfg!(windows) {
        // cmdkey lists targets and user names, never passwords.
        let out = Command::new("cmdkey").arg("/list").output().expect("run cmdkey");
        assert!(out.status.success(), "cmdkey /list failed with {:?}", out.status.code());
        let text = String::from_utf8_lossy(&out.stdout);
        let ours: Vec<&str> = text.lines().filter(|l| l.contains(BUNDLE_ID)).collect();
        eprintln!("cmdkey lines naming {BUNDLE_ID}: {ours:?}");
        ours.iter().any(|l| l.trim_end().ends_with(service))
    } else {
        let out = Command::new("secret-tool")
            .args(["search", "--all", "service", service])
            .output()
            .expect("run secret-tool");
        let text = [out.stdout, out.stderr].concat();
        String::from_utf8_lossy(&text)
            .lines()
            .any(|l| l.trim() == format!("attribute.service = {service}"))
    }
}

fn assert_same(found: Option<Secret>, expected: &Secret, what: &str) {
    assert!(
        found.as_ref() == Some(expected),
        "{what}: read back a different value (or none)"
    );
}

// Requirement: write, read back, overwrite and delete one token record on the real OS keychain,
// leaving no entry behind (checked with the OS tool).
#[test]
#[ignore = "writes the OS keychain (macOS can prompt): CI or HEADROOM_KEYCHAIN_LIVE=1 via scripts/verify.sh"]
fn record_write_read_overwrite_delete() {
    let store = system_store();
    assert!(
        store.entries().is_persistent(),
        "Rune handed out its in-memory store, not the OS keychain"
    );
    let key = unique_key("record");
    let first = TokenRecord {
        access_token: Secret::new(fake_token(108, 1)),
        refresh_token: Some(Secret::new(fake_token(108, 2))),
        expires_at: Some(UnixTime(1_800_000_000)),
        provider_account_id: Some("acct-0001".into()),
    };
    let second = TokenRecord {
        access_token: Secret::new(fake_token(108, 3)),
        ..first.clone()
    };

    store.write(&key, &first.encode()).expect("write");
    assert!(os_tool_sees(&entry(&key, 0)), "OS tool does not list the written entry");
    let back = store.read(&key).expect("read").expect("record present");
    assert!(
        TokenRecord::decode(&back).expect("decode") == first,
        "read back a different record"
    );

    store.write(&key, &second.encode()).expect("overwrite");
    assert_same(
        store.read(&key).expect("read after overwrite"),
        &second.encode(),
        "overwrite",
    );

    store.delete(&key).expect("delete");
    assert!(
        store.read(&key).expect("read after delete").is_none(),
        "record still readable after delete"
    );
    assert!(
        !os_tool_sees(&entry(&key, 0)),
        "OS tool still lists the entry after delete"
    );
}

// Requirement: a record larger than Credential Manager's 2,560 bytes round-trips, split over
// several entries; a smaller overwrite and a delete leave no piece behind.
#[test]
#[ignore = "writes the OS keychain (macOS can prompt): CI or HEADROOM_KEYCHAIN_LIVE=1 via scripts/verify.sh"]
fn record_over_2560_bytes_round_trips() {
    let store = system_store();
    assert!(
        store.entries().is_persistent(),
        "Rune handed out its in-memory store, not the OS keychain"
    );
    let key = unique_key("large");
    // A Codex-shaped record whose access token is 3x the measured 1,726 bytes: about 5.6 KB.
    let large = TokenRecord {
        access_token: Secret::new(fake_token(3 * 1726, 4)),
        refresh_token: Some(Secret::new(fake_token(211, 5))),
        expires_at: Some(UnixTime(1_800_000_000)),
        provider_account_id: Some("00000000-0000-0000-0000-000000000000".into()),
    }
    .encode();
    assert!(large.expose().len() > 2 * 2560, "test record must need three entries");

    store.write(&key, &large).expect("write large");
    for i in 0..3 {
        assert!(os_tool_sees(&entry(&key, i)), "OS tool does not list piece {i}");
    }
    assert!(!os_tool_sees(&entry(&key, 3)), "a fourth piece exists");
    assert_same(store.read(&key).expect("read large"), &large, "large record");

    let small = Secret::new(fake_token(64, 6));
    store.write(&key, &small).expect("overwrite with small");
    assert_same(store.read(&key).expect("read small"), &small, "small overwrite");
    for i in 1..3 {
        assert!(
            !os_tool_sees(&entry(&key, i)),
            "piece {i} left behind by a smaller overwrite"
        );
    }

    store.write(&key, &large).expect("write large again");
    store.delete(&key).expect("delete");
    assert!(
        store.read(&key).expect("read after delete").is_none(),
        "record still readable after delete"
    );
    for i in 0..3 {
        assert!(
            !os_tool_sees(&entry(&key, i)),
            "OS tool still lists piece {i} after delete"
        );
    }
}

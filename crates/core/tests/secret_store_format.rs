//! The keychain's stored bytes (ticket #3, review of stored formats): the `HR1` header, the entry
//! names, the Account key escape and the TokenRecord keys, pinned byte for byte. A change to any of
//! them orphans every stored token, so it must fail here first. Example-based on purpose: these are
//! fixed byte strings, which round-trip properties cannot pin. Hashes come from `shasum -a 256`.

use headroom_core::secret_store::{join_entries, split_record};
use headroom_core::{
    AccountId, AccountKey, ChunkedStore, EntryStore, MAX_ENTRY_BYTES, MemoryEntries, Secret, SecretStore,
    SecretStoreError, TokenRecord, UnixTime,
};

const PREFIX: &str = "io.github.fasalzein.headroom";
/// `printf hello | shasum -a 256`
const HELLO_SHA256: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
/// `printf '%0200d' 0 | tr 0 x | shasum -a 256`: 200 bytes of `x`.
const X200_SHA256: &str = "aa20c23e3201834050679e1d88941b9a6fed0557c9a705cb2c315e2e63fd486d";

// Requirement: a secret that fits one entry is stored as `HR1:<pieces>:<length>:<sha256 hex>:`
// followed by the secret.
#[test]
fn one_entry_layout_is_pinned() {
    let entries = split_record(b"hello", MAX_ENTRY_BYTES);
    assert_eq!(entries, vec![format!("HR1:1:5:{HELLO_SHA256}:hello").into_bytes()]);
}

// Requirement: a split secret keeps the header and first piece in the first entry and the rest in
// full-size pieces after it. 200 bytes at 128 per entry: a 75-byte header leaves 53 bytes in the
// first entry, then 128, then 19.
#[test]
fn split_layout_is_pinned() {
    let record = vec![b'x'; 200];
    let entries = split_record(&record, 128);
    let mut first = format!("HR1:3:200:{X200_SHA256}:").into_bytes();
    assert_eq!(first.len(), 75);
    first.extend(vec![b'x'; 53]);
    assert_eq!(entries, vec![first, vec![b'x'; 128], vec![b'x'; 19]]);
}

// Requirement: entries are named `<prefix>/<key>`, `<prefix>/<key>#1`, ... in the OS store.
#[test]
fn entry_names_are_pinned() {
    let store = ChunkedStore::new(MemoryEntries::with_limit(128), PREFIX, 128).expect("valid store");
    let key = AccountKey::for_account(&AccountId::new("codex:acct-123")).expect("key");
    store.write(&key, &Secret::new("x".repeat(200))).expect("write");
    assert_eq!(
        store.entries().names(),
        vec![
            "io.github.fasalzein.headroom/codex:acct-123",
            "io.github.fasalzein.headroom/codex:acct-123#1",
            "io.github.fasalzein.headroom/codex:acct-123#2",
        ]
    );
}

// Requirement: Account id bytes outside `[A-Za-z0-9._-@:]`, and `+`, are escaped as `+XX`
// (upper-case hex of each UTF-8 byte); other bytes are kept.
#[test]
fn account_key_escape_is_pinned() {
    let key = AccountKey::for_account(&AccountId::new("codex:a/b+c é#Z.y_w-v@u")).expect("key");
    assert_eq!(key.as_str(), "codex:a+2Fb+2Bc+20+C3+A9+23Z.y_w-v@u");
}

// Requirement: a TokenRecord is stored as compact JSON with keys `a` (access), `e` (expiry),
// `i` (Provider account id), `r` (refresh), `v` (format version 1).
#[test]
fn token_record_bytes_are_pinned() {
    let record = TokenRecord {
        access_token: Secret::new("acc"),
        refresh_token: Some(Secret::new("ref")),
        expires_at: Some(UnixTime(1_796_512_313)),
        provider_account_id: Some("acct-123".into()),
    };
    let stored = r#"{"a":"acc","e":1796512313,"i":"acct-123","r":"ref","v":1}"#;
    assert_eq!(record.encode().expose(), stored);
    assert_eq!(TokenRecord::decode(&Secret::new(stored)).expect("decodes"), record);
    let minimal = TokenRecord {
        access_token: Secret::new("acc"),
        refresh_token: None,
        expires_at: None,
        provider_account_id: None,
    };
    assert_eq!(minimal.encode().expose(), r#"{"a":"acc","v":1}"#);
}

// Requirement: bytes stored by this layout read back through the store as the secret they hold.
#[test]
fn stored_bytes_read_back() {
    let entries = MemoryEntries::with_limit(MAX_ENTRY_BYTES);
    let name = format!("{PREFIX}/codex:acct-123");
    let first = format!("HR1:1:5:{HELLO_SHA256}:hello");
    entries
        .write_entry(&name, "codex:acct-123", first.as_bytes())
        .expect("seed");
    let store = ChunkedStore::new(entries, PREFIX, MAX_ENTRY_BYTES).expect("valid store");
    let key = AccountKey::new("codex:acct-123").expect("key");
    assert_eq!(store.read(&key).expect("read"), Some(Secret::new("hello")));
}

// Requirement: pieces from two different writes (an interrupted overwrite) read as Corrupt, never
// as a wrong secret (review finding: HR1 mixed read).
#[test]
fn mixed_pieces_read_as_corrupt() {
    let store = ChunkedStore::new(MemoryEntries::with_limit(128), PREFIX, 128).expect("valid store");
    let key = AccountKey::new("codex:acct-123").expect("key");
    store.write(&key, &Secret::new("o".repeat(200))).expect("write old");
    // An overwrite with a same-length secret stopped after its piece #1.
    let new = split_record(&[b'n'; 200], 128);
    store
        .entries()
        .write_entry(&format!("{PREFIX}/codex:acct-123#1"), "codex:acct-123", &new[1])
        .expect("piece 1");
    assert!(
        matches!(store.read(&key), Err(SecretStoreError::Corrupt { .. })),
        "a mixed read must be Corrupt"
    );
}

// Requirement: a header whose length or hash does not match the pieces is refused by join.
#[test]
fn join_refuses_a_wrong_length_or_hash() {
    let bad_hash = format!("HR1:1:5:{X200_SHA256}:hello").into_bytes();
    assert!(join_entries(&[bad_hash]).is_err());
    let bad_len = format!("HR1:1:4:{HELLO_SHA256}:hello").into_bytes();
    assert!(join_entries(&[bad_len]).is_err());
}

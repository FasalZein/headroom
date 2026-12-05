//! Property tests (Hegel) for the secret store (ticket #3): record encode/decode and split/join
//! round trips for arbitrary record sizes, every entry within the Credential Manager limit, and
//! overwrite/delete leaving no stale entry behind.

use headroom_core::secret_store::{join_entries, split_record};
use headroom_core::{
    AccountId, AccountKey, ChunkedStore, MAX_ENTRY_BYTES, MemoryEntries, Secret, SecretStore, TokenRecord, UnixTime,
};
use hegel::Generator;
use hegel::TestCase;
use hegel::generators as gs;

const PREFIX: &str = "io.github.fasalzein.headroom";

fn entry_limit(tc: &TestCase) -> usize {
    tc.draw(gs::one_of(vec![
        gs::integers::<usize>().min_value(32).max_value(300).boxed(),
        gs::just(MAX_ENTRY_BYTES).boxed(),
    ]))
}

fn store(limit: usize) -> ChunkedStore<MemoryEntries> {
    ChunkedStore::new(MemoryEntries::with_limit(limit), PREFIX, limit).expect("valid store")
}

fn key(tc: &TestCase) -> AccountKey {
    AccountKey::new(tc.draw(gs::from_regex("[A-Za-z0-9._@:+-]{1,40}").fullmatch(true))).expect("valid key")
}

fn secret(tc: &TestCase) -> Secret {
    Secret::new(tc.draw(gs::text().max_size(8000)))
}

// Requirement: split then join gives back the record, whatever its size, and no entry exceeds the limit.
#[hegel::test]
fn split_join_round_trips_within_the_limit(tc: TestCase) {
    let limit = entry_limit(&tc);
    let record = tc.draw(gs::binary().max_size(12000));
    let entries = split_record(&record, limit);
    assert!(entries.iter().all(|e| e.len() <= limit), "an entry exceeds {limit}");
    assert_eq!(join_entries(&entries).expect("joins"), record);
}

// Requirement: a record is split only when it does not fit one entry, into no more entries than needed.
#[hegel::test]
fn split_uses_the_fewest_entries(tc: TestCase) {
    let limit = entry_limit(&tc);
    let record = tc.draw(gs::binary().max_size(12000));
    let n = split_record(&record, limit).len();
    // Each entry carries at most `limit` bytes and the first also carries the header.
    assert!(n * limit >= record.len() + format!("HR1:{n}:").len());
    if n > 1 {
        let fewer = n - 1;
        assert!(
            fewer * limit < record.len() + format!("HR1:{fewer}:").len(),
            "{n} entries where {fewer} fit"
        );
    }
}

// Requirement: a written secret reads back unchanged through the store, every entry within the limit.
#[hegel::test]
fn store_round_trips_any_secret(tc: TestCase) {
    let limit = entry_limit(&tc);
    let s = store(limit);
    let k = key(&tc);
    let v = secret(&tc);
    s.write(&k, &v).expect("write");
    assert!(s.entries().sizes().iter().all(|n| *n <= limit));
    assert_eq!(s.read(&k).expect("read"), Some(v));
}

// Requirement: an overwrite leaves exactly the entries a fresh write of the new secret makes.
#[hegel::test]
fn overwrite_leaves_no_stale_piece(tc: TestCase) {
    let limit = entry_limit(&tc);
    let k = key(&tc);
    let (old, new) = (secret(&tc), secret(&tc));
    let s = store(limit);
    s.write(&k, &old).expect("write old");
    s.write(&k, &new).expect("write new");
    let fresh = store(limit);
    fresh.write(&k, &new).expect("write fresh");
    assert_eq!(s.entries().names(), fresh.entries().names());
    assert_eq!(s.read(&k).expect("read"), Some(new));
}

// Requirement: deleting an Account's secret leaves no entry behind and does not touch other Accounts.
#[hegel::test]
fn delete_removes_only_that_account(tc: TestCase) {
    let limit = entry_limit(&tc);
    let (a, b) = (key(&tc), key(&tc));
    tc.assume(a != b);
    let (va, vb) = (secret(&tc), secret(&tc));
    let s = store(limit);
    s.write(&a, &va).expect("write a");
    s.write(&b, &vb).expect("write b");
    let only_b = store(limit);
    only_b.write(&b, &vb).expect("write b alone");
    s.delete(&a).expect("delete a");
    assert_eq!(s.read(&a).expect("read a"), None);
    assert_eq!(s.read(&b).expect("read b"), Some(vb));
    assert_eq!(s.entries().names(), only_b.entries().names());
    s.delete(&b).expect("delete b");
    assert!(s.entries().names().is_empty());
}

// Requirement: an Account's pieces are named so no other Account's key can collide with them.
#[hegel::test]
fn distinct_keys_never_share_an_entry_name(tc: TestCase) {
    let (a, b) = (key(&tc), key(&tc));
    tc.assume(a != b);
    let s = store(MAX_ENTRY_BYTES);
    let i = tc.draw(gs::integers::<usize>().max_value(50));
    let j = tc.draw(gs::integers::<usize>().max_value(50));
    assert_ne!(s.entry_name(&a, i), s.entry_name(&b, j));
}

// Requirement: an Account key outside the allowed alphabet is refused, so entry names stay unambiguous.
#[hegel::test]
fn keys_with_separators_are_refused(tc: TestCase) {
    let head = tc.draw(gs::from_regex("[a-z]{0,5}").fullmatch(true));
    let sep = tc.draw(gs::sampled_from(vec!["/", "#", " ", "\0", "é"]));
    let tail = tc.draw(gs::from_regex("[a-z]{0,5}").fullmatch(true));
    assert!(AccountKey::new(format!("{head}{sep}{tail}")).is_err());
}

// Requirement: every Account id of up to 16 characters (at most 192 encoded bytes) maps to a valid
// key, and distinct ids to distinct keys (so two Accounts never share keychain entries).
#[hegel::test]
fn distinct_account_ids_get_distinct_keys(tc: TestCase) {
    // Ids drawn from "+2B a" make escape look-alikes (`a+` vs `a+2B`) likely.
    let ids = || {
        gs::one_of(vec![
            gs::text().max_size(16).boxed(),
            gs::text().alphabet("+2B a").max_size(8).boxed(),
        ])
    };
    let (a, b) = (tc.draw(ids()), tc.draw(ids()));
    tc.assume(!a.is_empty() && !b.is_empty() && a != b);
    let ka = AccountKey::for_account(&AccountId::new(a)).expect("short ids map to a key");
    let kb = AccountKey::for_account(&AccountId::new(b)).expect("short ids map to a key");
    assert_ne!(ka, kb);
}

// Requirement: an id that reads like another id's escaped key still gets its own key (escapes
// cannot be forged by the raw text of an id).
#[hegel::test]
fn an_escaped_looking_id_gets_its_own_key(tc: TestCase) {
    // Up to 4 characters: the key is at most 48 bytes, its look-alike's key at most 144.
    let a = tc.draw(gs::text().min_size(1).max_size(4));
    let ka = AccountKey::for_account(&AccountId::new(a.clone())).expect("short ids map to a key");
    tc.assume(ka.as_str() != a);
    let look_alike = AccountKey::for_account(&AccountId::new(ka.as_str())).expect("key text maps to a key");
    assert_ne!(ka, look_alike);
}

fn token_record(tc: &TestCase) -> TokenRecord {
    TokenRecord {
        access_token: Secret::new(tc.draw(gs::text().max_size(3000))),
        refresh_token: tc.draw(gs::optional(gs::text().max_size(500))).map(Secret::new),
        expires_at: tc.draw(gs::optional(gs::integers::<i64>())).map(UnixTime),
        provider_account_id: tc.draw(gs::optional(gs::text().max_size(100))),
    }
}

// Requirement: a token record decodes to the record that was encoded.
#[hegel::test]
fn token_record_round_trips(tc: TestCase) {
    let r = token_record(&tc);
    assert_eq!(TokenRecord::decode(&r.encode()).expect("decodes"), r);
}

// Requirement: a token record stored and read back through the store is unchanged, at any size.
#[hegel::test]
fn token_record_round_trips_through_the_store(tc: TestCase) {
    let r = token_record(&tc);
    let s = store(MAX_ENTRY_BYTES);
    let k = key(&tc);
    s.write(&k, &r.encode()).expect("write");
    let back = s.read(&k).expect("read").expect("present");
    assert_eq!(TokenRecord::decode(&back).expect("decodes"), r);
}

// Requirement: no token value appears in a token record's debug output (spec, "Secrets").
#[hegel::test]
fn token_record_debug_hides_tokens(tc: TestCase) {
    let token = tc.draw(gs::from_regex("[A-Za-z0-9]{16,64}").fullmatch(true));
    let r = TokenRecord {
        access_token: Secret::new(token.clone()),
        refresh_token: Some(Secret::new(token.clone())),
        expires_at: None,
        provider_account_id: None,
    };
    assert!(!format!("{r:?}").contains(&token));
}

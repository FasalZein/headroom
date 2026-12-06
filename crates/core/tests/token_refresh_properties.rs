//! Property tests (Hegel) for the token refresh of Accounts signed in inside Headroom: single
//! flight per Account, rotation safety, and no Detected Account reaching a token endpoint.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use headroom_core::token_refresh::{REFRESH_MARGIN_SECS, Refresher, SignedInAccount, load};
use headroom_core::{
    AccountId, AccountKey, AccountRecord, AccountSource, ChunkedStore, MAX_ENTRY_BYTES, MemoryEntries, ProviderId,
    Secret, SecretStore, TokenRecord, UnixTime,
};
use hegel::TestCase;
use hegel::generators as gs;

fn store() -> ChunkedStore<MemoryEntries> {
    ChunkedStore::new(MemoryEntries::default(), "test", MAX_ENTRY_BYTES).unwrap()
}

fn signed_in(id: &str) -> SignedInAccount {
    SignedInAccount::new(&AccountRecord {
        id: AccountId::new(id),
        provider: ProviderId::Cursor,
        source: AccountSource::SignedIn,
        label: id.into(),
        hidden: false,
    })
    .unwrap()
}

fn record(n: u32, expires_at: i64) -> TokenRecord {
    TokenRecord {
        access_token: Secret::new(format!("access-{n}")),
        refresh_token: Some(Secret::new(format!("refresh-{n}"))),
        expires_at: Some(UnixTime(expires_at)),
        provider_account_id: Some("user".into()),
    }
}

fn put(secrets: &dyn SecretStore, account: &SignedInAccount, r: &TokenRecord) {
    secrets
        .write(&AccountKey::for_account(account.id()).unwrap(), &r.encode())
        .unwrap();
}

// Requirement (ticket: single-flight refresh): however many reads of one Account ask for its
// token at once while it is expired, the token endpoint is called once and every reader gets
// the record that call returned, which is also the stored record.
#[hegel::test(test_cases = 100)]
fn one_refresh_in_flight_per_account(tc: TestCase) {
    let readers = tc.draw(gs::integers::<usize>().min_value(2).max_value(8));
    let now = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let expired_by = tc.draw(gs::integers::<i64>().min_value(-REFRESH_MARGIN_SECS).max_value(100_000));
    let secrets = store();
    let account = signed_in("cursor:user");
    put(&secrets, &account, &record(0, now - expired_by));
    let refresher = Refresher::new();
    let calls = AtomicUsize::new(0);
    let refresh = |_: &TokenRecord| {
        calls.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(2));
        Ok(record(1, now + 3600))
    };
    let got: Vec<TokenRecord> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..readers)
            .map(|_| s.spawn(|| refresher.current(&account, &secrets, UnixTime(now), &refresh).unwrap()))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(got.iter().all(|r| *r == record(1, now + 3600)));
    assert_eq!(load(&account, &secrets).unwrap(), record(1, now + 3600));
}

// Requirement (ticket: rotation-safe): each refresh token is sent at most once, because the
// rotated record is stored before the next use; the stored record is the last one issued.
#[hegel::test(test_cases = 200)]
fn a_rotated_refresh_token_is_never_sent_again(tc: TestCase) {
    let secrets = store();
    let account = signed_in("claude:uuid");
    let mut now = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    put(&secrets, &account, &record(0, now));
    let refresher = Refresher::new();
    let issued = Mutex::new(0u32);
    let used = Mutex::new(Vec::<String>::new());
    let lifetime = tc.draw(gs::integers::<i64>().min_value(1).max_value(7200));
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(30));
    for _ in 0..steps {
        now += tc.draw(gs::integers::<i64>().min_value(0).max_value(10_000));
        let at = now;
        let refresh = |old: &TokenRecord| {
            let sent = old.refresh_token.as_ref().unwrap().expose().to_owned();
            let mut n = issued.lock().unwrap();
            if sent != format!("refresh-{}", *n) {
                return Err(format!("stale refresh token {sent}"));
            }
            used.lock().unwrap().push(sent);
            *n += 1;
            Ok(record(*n, at + lifetime))
        };
        let got = refresher.current(&account, &secrets, UnixTime(now), &refresh).unwrap();
        assert!(got.expires_at.unwrap().0 > now + REFRESH_MARGIN_SECS || lifetime <= REFRESH_MARGIN_SECS);
    }
    let used = used.into_inner().unwrap();
    let mut unique = used.clone();
    unique.dedup();
    assert_eq!(used, unique);
    let n = issued.into_inner().unwrap();
    assert_eq!(
        load(&account, &secrets).unwrap().refresh_token,
        Some(Secret::new(format!("refresh-{n}")))
    );
}

// Requirement (AGENTS.md, ADR 0003): a Detected (or Proxy Hub) Account never reaches a token
// endpoint: only a SignedIn Account becomes a SignedInAccount, the refresher's only input.
#[hegel::test(test_cases = 100)]
fn only_signed_in_accounts_can_be_refreshed(tc: TestCase) {
    let source = tc.draw(gs::sampled_from(vec![
        AccountSource::SignedIn,
        AccountSource::Detected,
        AccountSource::ProxyHub,
    ]));
    let r = AccountRecord {
        id: AccountId::new("copilot:github.com/octocat"),
        provider: ProviderId::Copilot,
        source,
        label: "octocat".into(),
        hidden: false,
    };
    assert_eq!(SignedInAccount::new(&r).is_some(), source == AccountSource::SignedIn);
}

// Requirement (spec story 30, Remove leaves nothing behind; review-ui P1 stale write): a Remove
// (Refresher::forget) that lands while a refresh of the same Account is in flight leaves no
// keychain entry: the refreshed record is not written back after the delete.
#[hegel::test(test_cases = 50)]
fn forget_during_a_refresh_leaves_no_entry(tc: TestCase) {
    let now = tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40));
    let delay_ms = tc.draw(gs::integers::<u64>().min_value(0).max_value(5));
    let secrets = store();
    let account = signed_in("claude:uuid");
    put(&secrets, &account, &record(0, now));
    let refresher = Refresher::new();
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let started_tx = Mutex::new(started_tx);
    let refresh = |_: &TokenRecord| {
        started_tx.lock().unwrap().send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(delay_ms + 2));
        Ok(record(1, now + 3600))
    };
    std::thread::scope(|s| {
        let read = s.spawn(|| refresher.current(&account, &secrets, UnixTime(now), &refresh));
        started_rx.recv().unwrap();
        refresher.forget(&account, &secrets).unwrap();
        let _ = read.join().unwrap();
    });
    let key = AccountKey::for_account(account.id()).unwrap();
    assert_eq!(
        secrets.read(&key).unwrap(),
        None,
        "the removed Account's entry came back"
    );
    // A read after the Remove finds no login.
    assert!(refresher.current(&account, &secrets, UnixTime(now), &refresh).is_err());
}

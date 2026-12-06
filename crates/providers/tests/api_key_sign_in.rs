//! The shared API-key sign-in (ticket #10 acceptance 1), through each API-key Provider and the
//! recorded-response fake server: a valid key adds an Account and stores the key in the secret
//! store; a refused key is refused with a message naming the Provider and nothing is stored.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use headroom_core::{
    AccountKey, AccountSource, ApiKeyProvider, ChunkedStore, HttpResponse, MAX_ENTRY_BYTES, MemoryEntries,
    RecordedTransport, Secret, SecretStore, SignInError, Store, TokenRecord, UnixTime, sign_in_with_api_key,
};
use headroom_providers::{OllamaProvider, OpenRouterProvider, ZaiProvider};
use hegel::Generator;
use hegel::TestCase;
use hegel::generators as gs;

const NOW: UnixTime = UnixTime(1_796_513_400);

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"))).expect(path)
}

fn fresh_store() -> (Store, PathBuf) {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "headroom-signin-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    (Store::open(&dir.join("state.sqlite3")).expect("state store"), dir)
}

/// A Provider under test: the Provider, its first (validating) URL with that URL's good body,
/// and its other URLs with theirs.
struct Case {
    provider: Box<dyn ApiKeyProvider>,
    url: &'static str,
    good: &'static str,
    others: Vec<(&'static str, &'static str)>,
}

fn provider(i: usize) -> Case {
    let (provider, url, good, others): (Box<dyn ApiKeyProvider>, _, _, _) = match i {
        0 => (
            Box::new(OllamaProvider::new()),
            "https://ollama.com/api/balance",
            "ollama/balance-pro.json",
            vec![("https://ollama.com/api/me", "ollama/me.json")],
        ),
        1 => (
            Box::new(OpenRouterProvider::with_env_key(None)),
            "https://openrouter.ai/api/v1/key",
            "openrouter/key-standard.json",
            vec![("https://openrouter.ai/api/v1/credits", "openrouter/credits.json")],
        ),
        _ => (
            Box::new(ZaiProvider::new()),
            "https://api.z.ai/api/monitor/usage/quota/limit",
            "zai/quota-pro.json",
            vec![("https://api.z.ai/api/biz/subscription/list", "zai/subscription.json")],
        ),
    };
    Case {
        provider,
        url,
        good,
        others,
    }
}

// Acceptance 1: whatever the key and whatever the fake server answers, an Account and its key are
// stored exactly when the validating read succeeds; a refused key (401/403) is refused naming the
// Provider; other failures are not a refusal; a blank key sends no request; nothing is stored on
// any failure.
#[hegel::test(test_cases = 60)]
fn sign_in_stores_exactly_when_the_key_is_accepted(tc: TestCase) {
    let Case {
        provider: p,
        url,
        good,
        others,
    } = provider(tc.draw(gs::integers::<usize>().max_value(2)));
    let status = tc.draw(gs::sampled_from(vec![200u16, 401, 403, 429, 500]));
    let key = tc.draw(gs::one_of(vec![
        gs::text().min_size(1).max_size(80).boxed(),
        gs::sampled_from(vec![String::new(), "   ".into(), " sk-real-key-1234\n".into()]).boxed(),
    ]));
    let body = if status == 200 { fixture(good) } else { b"{}".to_vec() };
    let mut http = RecordedTransport::new().respond(url, HttpResponse::json(status, body));
    for (u, f) in &others {
        http = http.respond(*u, HttpResponse::json(200, fixture(f)));
    }
    let secrets = ChunkedStore::new(
        MemoryEntries::default(),
        "io.github.fasalzein.headroom",
        MAX_ENTRY_BYTES,
    )
    .unwrap();
    let (store, dir) = fresh_store();

    let result = sign_in_with_api_key(p.as_ref(), Secret::new(key.clone()), &http, &secrets, &store, NOW);
    let name = p.id().name();
    let trimmed = key.trim();
    match (&result, trimmed.is_empty(), status) {
        (Err(SignInError::EmptyKey { provider }), true, _) => {
            assert_eq!(*provider, p.id());
            assert!(http.requests().is_empty(), "a blank key sent {:?}", http.requests());
        }
        (Ok(signed), false, 200) => {
            let accounts = store.accounts().unwrap();
            assert_eq!(accounts, std::slice::from_ref(&signed.account));
            assert_eq!(signed.account.source, AccountSource::SignedIn);
            assert_eq!(signed.account.provider, p.id());
            assert!(signed.account.id.as_str().starts_with(&format!("{}:", p.id().key())));
            let stored = secrets
                .read(&AccountKey::for_account(&signed.account.id).unwrap())
                .unwrap()
                .expect("key stored");
            assert_eq!(TokenRecord::decode(&stored).unwrap().access_token.expose(), trimmed);
        }
        (Err(e @ SignInError::KeyRefused { .. }), false, 401 | 403) => {
            assert!(
                e.to_string().starts_with(&format!("{name}: the API key was refused")),
                "{e}"
            );
        }
        (Err(e @ SignInError::ReadFailed(_)), false, 429 | 500) => {
            assert!(e.to_string().contains(name), "{e}");
        }
        (other, _, _) => panic!("status {status}, key {key:?}: {other:?}"),
    }
    if result.is_err() {
        assert!(store.accounts().unwrap().is_empty(), "an Account was added on failure");
        assert!(secrets.entries().names().is_empty(), "a secret was stored on failure");
    }
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

// A second sign-in with a new key of the same Account replaces the stored key and keeps the one
// Account (the user's label and hidden flag stay).
#[test]
fn signing_in_again_replaces_the_key_of_the_same_account() {
    let http = RecordedTransport::new()
        .respond(
            "https://ollama.com/api/balance",
            HttpResponse::json(200, fixture("ollama/balance-pro.json")),
        )
        .respond(
            "https://ollama.com/api/me",
            HttpResponse::json(200, fixture("ollama/me.json")),
        );
    let secrets = ChunkedStore::new(
        MemoryEntries::default(),
        "io.github.fasalzein.headroom",
        MAX_ENTRY_BYTES,
    )
    .unwrap();
    let (store, dir) = fresh_store();
    let p = OllamaProvider::new();
    let first = sign_in_with_api_key(&p, Secret::new("key-one"), &http, &secrets, &store, NOW).unwrap();
    store.set_label(&first.account.id, "Work").unwrap();
    let second = sign_in_with_api_key(&p, Secret::new("key-two"), &http, &secrets, &store, NOW).unwrap();
    assert_eq!(first.account.id, second.account.id);
    let accounts = store.accounts().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].label, "Work");
    let stored = secrets
        .read(&AccountKey::for_account(&first.account.id).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(TokenRecord::decode(&stored).unwrap().access_token.expose(), "key-two");
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

// Requirement (review C settings.rs:211, Replace key… acts on the Account it was opened for): a
// replacement key that belongs to another Account of the same Provider is refused before anything
// is written: the selected Account's key, the other Account's key and the Account list stay as
// they were.
#[test]
fn a_replacement_key_for_another_account_changes_nothing() {
    let http = RecordedTransport::new()
        .respond(
            "https://ollama.com/api/balance",
            HttpResponse::json(200, fixture("ollama/balance-pro.json")),
        )
        .respond(
            "https://ollama.com/api/me",
            HttpResponse::json(200, fixture("ollama/me.json")),
        );
    let secrets = ChunkedStore::new(
        MemoryEntries::default(),
        "io.github.fasalzein.headroom",
        MAX_ENTRY_BYTES,
    )
    .unwrap();
    let (store, dir) = fresh_store();
    let p = OllamaProvider::new();
    // B: the Account the fixture key reads as.
    let b = sign_in_with_api_key(&p, Secret::new("key-b"), &http, &secrets, &store, NOW).unwrap();
    // A: another Ollama Account, the one Replace key… was opened for.
    let a = headroom_core::AccountId::new("ollama:someone-else");
    let a_key = AccountKey::for_account(&a).unwrap();
    secrets.write(&a_key, &Secret::new("a-original")).unwrap();
    let before = store.accounts().unwrap();
    let result =
        headroom_core::sign_in_with_api_key_for(&p, Secret::new("key-new"), &http, &secrets, NOW, Some(&a), |acc| {
            store.add_account_if_new(acc)
        });
    assert!(matches!(result, Err(SignInError::OtherAccount { .. })), "{result:?}");
    assert_eq!(
        secrets.read(&a_key).unwrap().map(|s| s.expose().to_owned()).as_deref(),
        Some("a-original")
    );
    let b_stored = secrets
        .read(&AccountKey::for_account(&b.account.id).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(TokenRecord::decode(&b_stored).unwrap().access_token.expose(), "key-b");
    assert_eq!(store.accounts().unwrap(), before);
    // The same key for B itself replaces B's key.
    headroom_core::sign_in_with_api_key_for(
        &p,
        Secret::new("key-b2"),
        &http,
        &secrets,
        NOW,
        Some(&b.account.id),
        |acc| store.add_account_if_new(acc),
    )
    .unwrap();
    let b_stored = secrets
        .read(&AccountKey::for_account(&b.account.id).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(TokenRecord::decode(&b_stored).unwrap().access_token.expose(), "key-b2");
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

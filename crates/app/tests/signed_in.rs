//! Signed-in Accounts (tickets #7, #9): a stored token record whose access token expired is
//! refreshed at the token endpoint, written back to the secret store, and the Account reads
//! usage with the new token; a missing keychain entry is a broken login; the reads go through the
//! refresh lifecycle. Example-based: it checks the wiring of the secret store, the token endpoint,
//! the lifecycle and the usage read, with fixed recorded answers (the lifecycle and the refresh
//! gate have their own property tests in headroom-core).

use std::sync::Mutex;

use headroom::signed_in::{Readers, reads};
use headroom_core::refresh::{Engine, Trigger, round};
use headroom_core::token_refresh::Refresher;
use headroom_core::{
    AccountId, AccountKey, AccountRecord, AccountSource, AccountStatus, ChunkedStore, HttpResponse, MAX_ENTRY_BYTES,
    MemoryEntries, ProviderError, ProviderId, RecordedTransport, Secret, SecretStore, TokenRecord, UnixTime,
};
use headroom_providers::{
    AmpProvider, ClaudeProvider, CodexProvider, CursorProvider, DevinProvider, GrokProvider, MuseProvider,
    OpenCodeProvider, OpenRouterProvider,
};

/// One round over the signed-in `accounts` with a fresh engine per call unless one is passed.
fn read_claude_accounts(
    accounts: &[AccountRecord],
    claude: &ClaudeProvider,
    http: &RecordedTransport,
    secrets: &dyn SecretStore,
    now: UnixTime,
) -> Vec<headroom_core::AccountSnapshot> {
    read_with(
        &Mutex::new(Engine::new(None)),
        Trigger::Scheduled,
        accounts,
        claude,
        http,
        secrets,
        now,
    )
}

fn read_with(
    engine: &Mutex<Engine>,
    trigger: Trigger,
    accounts: &[AccountRecord],
    claude: &ClaudeProvider,
    http: &RecordedTransport,
    secrets: &dyn SecretStore,
    now: UnixTime,
) -> Vec<headroom_core::AccountSnapshot> {
    let cursor = CursorProvider::with_state_db("/nonexistent/state.vscdb");
    let openrouter = OpenRouterProvider::with_env_key(None);
    let codex = CodexProvider::with_home("/nonexistent");
    let grok = GrokProvider::from_env();
    let devin = DevinProvider::from_env();
    let (amp, muse) = (AmpProvider::new(), MuseProvider::new());
    let opencode = OpenCodeProvider::new().with_auth_file("/nonexistent/auth.json");
    let readers = Readers {
        claude,
        cursor: &cursor,
        openrouter: &openrouter,
        codex: &codex,
        amp: &amp,
        grok: &grok,
        devin: &devin,
        muse: &muse,
        opencode: &opencode,
    };
    let refresher = Refresher::new();
    let clock = move || now;
    let signed = reads(accounts, &readers, http, secrets, &refresher, &clock);
    round(engine, &[], signed, http, trigger, &clock, &|| None)
        .snapshot
        .accounts
}
use headroom_providers::oauth::claude_client;

const NOW: UnixTime = UnixTime(1_796_500_000);
const USAGE: &str = "https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1";
const PROFILE: &str = "https://api.anthropic.com/api/oauth/profile";

fn account() -> AccountRecord {
    AccountRecord {
        id: AccountId::new("claude:u1"),
        provider: ProviderId::Claude,
        source: AccountSource::SignedIn,
        label: "me@example.com".into(),
        hidden: false,
    }
}

fn provider() -> ClaudeProvider {
    let dir = std::env::temp_dir().join(format!("headroom-signed-in-{}", std::process::id()));
    ClaudeProvider::with_sources(&dir, dir.join(".claude.json"), None, None)
}

#[test]
fn expired_signed_in_token_is_refreshed_stored_and_used() {
    let secrets = ChunkedStore::new(MemoryEntries::with_limit(MAX_ENTRY_BYTES), "test", MAX_ENTRY_BYTES).unwrap();
    let key = AccountKey::for_account(&account().id).unwrap();
    let old = TokenRecord {
        access_token: Secret::new("old-access"),
        refresh_token: Some(Secret::new("r1")),
        expires_at: Some(UnixTime(NOW.0 - 5)),
        provider_account_id: Some("u1".into()),
    };
    secrets.write(&key, &old.encode()).unwrap();
    let http = RecordedTransport::new()
        .respond(
            claude_client().token_url,
            HttpResponse::json(
                200,
                r#"{"access_token":"new-access","refresh_token":"r2","expires_in":28800}"#,
            ),
        )
        .respond(
            USAGE,
            HttpResponse::json(200, r#"{"limits":[{"kind":"session","percent":12,"resets_at":null}]}"#),
        )
        .respond(
            PROFILE,
            HttpResponse::json(200, r#"{"organization":{"plan_display_name":"Max"}}"#),
        );
    let snaps = read_claude_accounts(&[account()], &provider(), &http, &secrets, NOW);
    assert_eq!(snaps.len(), 1);
    match &snaps[0].status {
        AccountStatus::Ok(r) => assert_eq!(r.windows.len(), 1),
        other => panic!("expected a reading, got {other:?}"),
    }
    assert_eq!(
        http.requests(),
        [claude_client().token_url, USAGE.into(), PROFILE.into()]
    );
    let stored = TokenRecord::decode(&secrets.read(&key).unwrap().unwrap()).unwrap();
    assert_eq!(stored.access_token.expose(), "new-access");
    assert_eq!(stored.refresh_token.unwrap().expose(), "r2");
    assert_eq!(stored.expires_at, Some(UnixTime(NOW.0 + 28800)));

    // A fresh token is used as stored: no second token request.
    let http2 = RecordedTransport::new()
        .respond(USAGE, HttpResponse::json(200, r#"{"limits":[]}"#))
        .respond(PROFILE, HttpResponse::json(200, "{}"));
    read_claude_accounts(&[account()], &provider(), &http2, &secrets, NOW);
    assert_eq!(http2.requests(), [USAGE, PROFILE]);
}

#[test]
fn signed_in_account_without_keychain_entry_is_login_broken() {
    let secrets = ChunkedStore::new(MemoryEntries::with_limit(MAX_ENTRY_BYTES), "test", MAX_ENTRY_BYTES).unwrap();
    let http = RecordedTransport::new();
    let snaps = read_claude_accounts(&[account()], &provider(), &http, &secrets, NOW);
    assert!(matches!(
        snaps[0].status,
        AccountStatus::Failed(ProviderError::LoginBroken { .. })
    ));
    assert!(http.requests().is_empty());
}

// Requirement (ticket: one path): a signed-in Account whose token refresh is refused is a broken
// login in the refresh lifecycle, so the next scheduled round sends nothing (no token request)
// until Refresh now; Refresh now tries again.
#[test]
fn refused_refresh_is_login_broken_until_refresh_now() {
    let secrets = ChunkedStore::new(MemoryEntries::with_limit(MAX_ENTRY_BYTES), "test", MAX_ENTRY_BYTES).unwrap();
    let key = AccountKey::for_account(&account().id).unwrap();
    let old = TokenRecord {
        access_token: Secret::new("old-access"),
        refresh_token: Some(Secret::new("r1")),
        expires_at: Some(UnixTime(NOW.0 - 5)),
        provider_account_id: Some("u1".into()),
    };
    secrets.write(&key, &old.encode()).unwrap();
    let http = RecordedTransport::new().respond(claude_client().token_url, HttpResponse::json(400, "{}"));
    let engine = Mutex::new(Engine::new(None));
    let first = read_with(
        &engine,
        Trigger::Scheduled,
        &[account()],
        &provider(),
        &http,
        &secrets,
        NOW,
    );
    assert!(matches!(
        first[0].status,
        AccountStatus::Failed(ProviderError::LoginBroken { .. })
    ));
    assert_eq!(http.requests().len(), 1);
    let second = read_with(
        &engine,
        Trigger::Scheduled,
        &[account()],
        &provider(),
        &http,
        &secrets,
        NOW,
    );
    assert_eq!(
        http.requests().len(),
        1,
        "a broken login is not retried by a scheduled round"
    );
    assert_eq!(second[0].status, first[0].status);
    read_with(
        &engine,
        Trigger::RefreshNow,
        &[account()],
        &provider(),
        &http,
        &secrets,
        NOW,
    );
    assert_eq!(http.requests().len(), 2);
}

// Requirement (ticket: Cursor signed-in Accounts are read): a stored Cursor record is read with
// its access token at GetCurrentPeriodUsage.
#[test]
fn signed_in_cursor_account_is_read() {
    let secrets = ChunkedStore::new(MemoryEntries::with_limit(MAX_ENTRY_BYTES), "test", MAX_ENTRY_BYTES).unwrap();
    let cursor_account = AccountRecord {
        id: AccountId::new("cursor:user_1"),
        provider: ProviderId::Cursor,
        source: AccountSource::SignedIn,
        label: "Grok Build (Cursor) user_1".into(),
        hidden: false,
    };
    let record = TokenRecord {
        access_token: Secret::new("cursor-access"),
        refresh_token: Some(Secret::new("cursor-refresh")),
        expires_at: Some(UnixTime(NOW.0 + 3600)),
        provider_account_id: Some("user_1".into()),
    };
    secrets
        .write(&AccountKey::for_account(&cursor_account.id).unwrap(), &record.encode())
        .unwrap();
    let usage = CursorProvider::with_state_db("/nonexistent/state.vscdb").usage_url();
    let http = RecordedTransport::new().respond(&usage, HttpResponse::json(500, "{}"));
    let snaps = read_with(
        &Mutex::new(Engine::new(None)),
        Trigger::Scheduled,
        &[cursor_account],
        &provider(),
        &http,
        &secrets,
        NOW,
    );
    assert_eq!(http.requests(), [usage]);
    assert_eq!(snaps[0].id, "cursor:user_1");
}

// Requirement (round-2 brief item 3): a token refresh that gets no answer is a network failure,
// not a broken login: the Account is read again on the next scheduled round.
#[test]
fn unreachable_token_endpoint_is_retried_not_login_broken() {
    let secrets = ChunkedStore::new(MemoryEntries::with_limit(MAX_ENTRY_BYTES), "test", MAX_ENTRY_BYTES).unwrap();
    let key = AccountKey::for_account(&account().id).unwrap();
    let old = TokenRecord {
        access_token: Secret::new("old-access"),
        refresh_token: Some(Secret::new("r1")),
        expires_at: Some(UnixTime(NOW.0 - 5)),
        provider_account_id: Some("u1".into()),
    };
    secrets.write(&key, &old.encode()).unwrap();
    // No recorded answer for the token URL: the transport fails as with no network.
    let http = RecordedTransport::new();
    let engine = Mutex::new(Engine::new(None));
    let first = read_with(
        &engine,
        Trigger::Scheduled,
        &[account()],
        &provider(),
        &http,
        &secrets,
        NOW,
    );
    assert!(
        matches!(first[0].status, AccountStatus::Failed(ProviderError::Network { .. })),
        "{:?}",
        first[0].status
    );
    read_with(
        &engine,
        Trigger::Scheduled,
        &[account()],
        &provider(),
        &http,
        &secrets,
        UnixTime(NOW.0 + 600),
    );
    assert_eq!(
        http.requests().len(),
        2,
        "the next scheduled round tries the refresh again"
    );
    assert_eq!(TokenRecord::decode(&secrets.read(&key).unwrap().unwrap()).unwrap(), old);
}

// Requirement (round-2 brief item 4): an Amp Account signed in inside Headroom is read through the
// same path; its 5-minute access token is refreshed at WorkOS first and the rotated refresh token
// is stored before the usage read.
#[test]
fn signed_in_amp_account_refreshes_then_reads() {
    let secrets = ChunkedStore::new(MemoryEntries::with_limit(MAX_ENTRY_BYTES), "test", MAX_ENTRY_BYTES).unwrap();
    let amp_account = AccountRecord {
        id: AccountId::new("amp:user_1"),
        provider: ProviderId::Amp,
        source: AccountSource::SignedIn,
        label: "amp@example.com".into(),
        hidden: false,
    };
    let key = AccountKey::for_account(&amp_account.id).unwrap();
    let old = TokenRecord {
        access_token: Secret::new("old"),
        refresh_token: Some(Secret::new("rt-1")),
        expires_at: Some(UnixTime(NOW.0 + 30)),
        provider_account_id: Some("user_1".into()),
    };
    secrets.write(&key, &old.encode()).unwrap();
    let amp = AmpProvider::new();
    let token_url = amp.device_client().token_url;
    let http = RecordedTransport::new()
        .respond(
            &token_url,
            HttpResponse::json(200, r#"{"access_token":"new","refresh_token":"rt-2","expires_in":300}"#),
        )
        .respond(
            amp.balance_url(),
            HttpResponse::json(
                200,
                r#"{"result":{"displayText":"Signed in as amp@example.com (x)\nAmp Free: 61% remaining today (resets daily)"}}"#,
            ),
        );
    let snaps = read_with(
        &Mutex::new(Engine::new(None)),
        Trigger::Scheduled,
        &[amp_account],
        &provider(),
        &http,
        &secrets,
        NOW,
    );
    assert_eq!(http.requests(), [token_url, amp.balance_url()]);
    assert!(matches!(snaps[0].status, AccountStatus::Ok(_)), "{:?}", snaps[0].status);
    let stored = TokenRecord::decode(&secrets.read(&key).unwrap().unwrap()).unwrap();
    assert_eq!(stored.refresh_token, Some(Secret::new("rt-2")));
    assert_eq!(stored.expires_at, Some(UnixTime(NOW.0 + 300)));
}

// Requirement (#6 report): a 2xx token answer Headroom cannot parse is an unexpected response
// (the endpoint changed; the login may be fine), while a 2xx that refuses the refresh (Cursor's
// shouldLogout, an OAuth error body) and a 400 stay a broken login.
#[test]
fn unparsable_2xx_refresh_answer_is_unexpected_response_not_login_broken() {
    use headroom::signed_in::refresh_failure;
    let failure = |status: u16, body: &str| {
        refresh_failure(
            ProviderId::Claude,
            Some(&Ok(HttpResponse::json(status, body))),
            "POST token: parse failed".into(),
        )
    };
    for body in ["<html>maintenance</html>", "{}", r#"{"access_token": 5}"#] {
        assert!(
            matches!(failure(200, body), ProviderError::UnexpectedResponse { .. }),
            "{body}: {:?}",
            failure(200, body)
        );
    }
    for body in [r#"{"shouldLogout": true}"#, r#"{"error": "invalid_grant"}"#] {
        assert!(
            matches!(failure(200, body), ProviderError::LoginBroken { .. }),
            "{body}: {:?}",
            failure(200, body)
        );
    }
    assert!(matches!(failure(400, "{}"), ProviderError::LoginBroken { .. }));
}

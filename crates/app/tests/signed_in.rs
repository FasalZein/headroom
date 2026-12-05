//! Signed-in Claude Accounts (ticket #7): a stored token record whose access token expired is
//! refreshed at the token endpoint, written back to the secret store, and the Account reads
//! usage with the new token; a missing keychain entry is a broken login. Example-based: it checks
//! the wiring of the secret store, the token endpoint and the usage read, with fixed recorded answers.

use headroom::signed_in::read_claude_accounts;
use headroom_core::{
    AccountId, AccountKey, AccountRecord, AccountSource, AccountStatus, ChunkedStore, HttpResponse, MAX_ENTRY_BYTES,
    MemoryEntries, ProviderError, ProviderId, RecordedTransport, Secret, SecretStore, TokenRecord, UnixTime,
};
use headroom_providers::ClaudeProvider;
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

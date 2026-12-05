//! Claude Provider through the Provider trait with a recorded transport (ticket #7): Detected
//! Account sources, no token-endpoint request for a Detected Account, Reset Credit count, and a
//! changed response shape marking only the Claude Account. Example-based: these check the
//! wiring of fixed sources and fixed recorded answers, which no property or reference covers.

use std::path::Path;

use headroom_core::{
    AccountStatus, HttpResponse, Provider, ProviderError, ProviderId, RecordedTransport, Secret, Snapshot, UnixTime,
};
use headroom_providers::claude::{ClaudeProvider, KeychainReader};
use headroom_providers::{CodexProvider, oauth};

const NOW: UnixTime = UnixTime(1_796_500_000);
const USAGE: &str = "https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1";
const PROFILE: &str = "https://api.anthropic.com/api/oauth/profile";

struct FakeKeychain(Option<String>);
impl KeychainReader for FakeKeychain {
    fn read(&self, service: &str) -> Result<Option<Vec<u8>>, String> {
        assert_eq!(service, "Claude Code-credentials");
        Ok(self.0.clone().map(String::into_bytes))
    }
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude")
            .join(name),
    )
    .unwrap()
}

fn creds(expires_ms: i64) -> String {
    format!(
        r#"{{"claudeAiOauth":{{"accessToken":"tok-a","refreshToken":"tok-r","expiresAt":{expires_ms},"scopes":["user:inference"]}}}}"#
    )
}

fn provider(dir: &Path, keychain: Option<String>, env: Option<&str>) -> ClaudeProvider {
    std::fs::write(
        dir.join(".claude.json"),
        r#"{"oauthAccount":{"emailAddress":"me@example.com","accountUuid":"acct-1"}}"#,
    )
    .unwrap();
    ClaudeProvider::with_sources(
        dir,
        dir.join(".claude.json"),
        env.map(Secret::new),
        Some(Box::new(FakeKeychain(keychain))),
    )
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("headroom-claude-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn keychain_login_is_detected_with_label_and_read_without_any_token_endpoint_request() {
    let dir = tmp("kc");
    // The credentials file holds only MCP OAuth, as on the owner's Mac.
    std::fs::write(dir.join(".credentials.json"), r#"{"mcpOAuth":{}}"#).unwrap();
    let p = provider(&dir, Some(creds((NOW.0 + 3600) * 1000)), None);
    let found = p.detect().unwrap();
    assert_eq!(found.len(), 1);
    let a = &found[0];
    assert_eq!(a.label, "me@example.com");
    assert_eq!(a.provider_account_id.as_deref(), Some("acct-1"));
    assert_eq!(a.expires_at, Some(UnixTime(NOW.0 + 3600)));
    assert_eq!(a.access_token.expose(), "tok-a");

    let http = RecordedTransport::new()
        .respond(USAGE, HttpResponse::json(200, fixture("usage-live-max.json")))
        .respond(PROFILE, HttpResponse::json(200, fixture("profile-live-max.json")));
    let report = p.read_usage(a, &http, NOW).unwrap();
    assert_eq!(report.subscription.as_deref(), Some("Ultra"));
    assert_eq!(report.reset_credits, Some(0), "ineligible account has no Reset Credits");
    let labels: Vec<_> = report.windows.iter().map(|w| w.label.as_str()).collect();
    assert_eq!(labels, ["Weekly", "Weekly · Fable"]);
    // Only the two usage reads: no token endpoint (oauth.rs token_url) for a Detected Account.
    assert_eq!(http.requests(), [USAGE, PROFILE]);
    assert!(!http.requests().iter().any(|u| u.contains("token")));
}

#[test]
fn file_and_env_sources_and_expired_detected_token_sends_nothing() {
    let dir = tmp("file");
    std::fs::write(dir.join(".credentials.json"), creds((NOW.0 - 10) * 1000)).unwrap();
    let p = provider(&dir, None, None);
    let found = p.detect().unwrap();
    assert_eq!(found[0].source, dir.join(".credentials.json"));
    let http = RecordedTransport::new();
    match p.read_usage(&found[0], &http, NOW) {
        Err(ProviderError::LoginBroken { reason, .. }) => assert!(reason.contains("Claude Code"), "{reason}"),
        other => panic!("expected login broken, got {other:?}"),
    }
    assert!(
        http.requests().is_empty(),
        "no refresh, no request: {:?}",
        http.requests()
    );

    let env = provider(&dir, Some(creds(0)), Some("env-tok")).detect().unwrap();
    assert_eq!(env[0].access_token.expose(), "env-tok");
    assert_eq!(env[0].expires_at, None);

    let none = tmp("none");
    assert!(provider(&none, None, None).detect().unwrap().is_empty());
}

#[test]
fn available_reset_credits_are_counted_from_cedar_ember_grants() {
    let dir = tmp("credits");
    let p = provider(&dir, Some(creds((NOW.0 + 3600) * 1000)), None);
    let a = &p.detect().unwrap()[0];
    let future = "2026-12-20T00:00:00Z";
    let usage = format!(
        r#"{{"limits":[],"cedar_ember":{{"eligible":true,"grants":[
          {{"id":"g1","type":"session","resets_left":2,"ends_at":"{future}"}},
          {{"id":"g2","gives_back_weekly":true,"resets_left":1,"ends_at":"{future}"}},
          {{"id":"g3","clears":["five_hour","seven_day"],"resets_left":1,"ends_at":"{future}"}},
          {{"id":"g4","type":"weekly","resets_left":0,"ends_at":"{future}"}},
          {{"id":"g5","type":"weekly","resets_left":3,"ends_at":"2020-01-01T00:00:00Z"}},
          {{"id":"g6","type":"mystery","resets_left":3,"ends_at":"{future}"}}]}}}}"#
    );
    let http = RecordedTransport::new()
        .respond(USAGE, HttpResponse::json(200, usage))
        .respond(PROFILE, HttpResponse::json(200, fixture("profile-pro.json")));
    assert_eq!(p.read_usage(a, &http, NOW).unwrap().reset_credits, Some(4));
}

#[test]
fn a_changed_response_shape_marks_only_the_claude_account() {
    let claude_dir = tmp("shape");
    let claude = provider(&claude_dir, Some(creds((NOW.0 + 3600) * 1000)), None);
    let codex_home = tmp("shape-codex");
    std::fs::write(
        codex_home.join("auth.json"),
        r#"{"tokens":{"access_token":"x.eyJleHAiOjE3OTk5OTk5OTl9.y","account_id":"c1"}}"#,
    )
    .unwrap();
    let codex = CodexProvider::with_home(&codex_home);
    let http = RecordedTransport::new()
        .respond(USAGE, HttpResponse::json(200, r#"{"limits":{"weekly":57}}"#))
        .respond(PROFILE, HttpResponse::json(200, fixture("profile-live-max.json")))
        .respond(
            codex.usage_url(),
            HttpResponse::json(200, r#"{"plan_type":"plus","rate_limit":null}"#),
        );
    let providers: [&dyn Provider; 2] = [&codex, &claude];
    let snap = Snapshot::read_all(&providers, &http, NOW);
    let status = |id: ProviderId| &snap.accounts.iter().find(|a| a.provider == id).unwrap().status;
    assert!(matches!(status(ProviderId::Codex), AccountStatus::Ok(_)));
    match status(ProviderId::Claude) {
        AccountStatus::Failed(ProviderError::UnexpectedResponse { url, reason, .. }) => {
            assert_eq!(url, USAGE);
            assert!(reason.contains("limits"), "{reason}");
        }
        other => panic!("expected unexpected response, got {other:?}"),
    }
}

#[test]
fn token_responses_map_to_records_and_refresh_keeps_the_refresh_token() {
    let first = oauth::map_token_response(
        br#"{"access_token":"a1","refresh_token":"r1","expires_in":28800,"account":{"uuid":"u1"}}"#,
        NOW,
        None,
    )
    .unwrap();
    assert_eq!(first.expires_at, Some(UnixTime(NOW.0 + 28800)));
    assert_eq!(first.provider_account_id.as_deref(), Some("u1"));
    let refreshed = oauth::map_token_response(br#"{"access_token":"a2","expires_in":60}"#, NOW, Some(&first)).unwrap();
    assert_eq!(refreshed.access_token.expose(), "a2");
    assert_eq!(refreshed.refresh_token, first.refresh_token);
    assert_eq!(refreshed.provider_account_id.as_deref(), Some("u1"));
    assert!(oauth::map_token_response(b"{}", NOW, None).is_err());
}

#[test]
fn refresh_posts_to_the_token_endpoint_of_a_signed_in_record() {
    let client = oauth::claude_client();
    let record = oauth::map_token_response(br#"{"access_token":"a1","refresh_token":"r1"}"#, NOW, None).unwrap();
    let http = RecordedTransport::new().respond(
        client.token_url.clone(),
        HttpResponse::json(200, r#"{"access_token":"a2","refresh_token":"r2","expires_in":10}"#),
    );
    let next = oauth::refresh(&client, &record, &http, NOW).unwrap();
    assert_eq!(next.refresh_token.unwrap().expose(), "r2");
    assert_eq!(http.requests(), [client.token_url]);
}

/// RFC 7636 Appendix B: the published verifier/challenge pair.
#[test]
fn pkce_challenge_matches_rfc_7636_example() {
    assert_eq!(
        oauth::pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

//! Copilot through the Provider trait (ticket #8): Detected Accounts from apps.json and gh, usage
//! read on the Account's host (github.com or GHE.com), no token-endpoint request for a Detected
//! Account, and the device-code sign-in (approved adds an Account; expired adds nothing).

mod common;

use std::path::{Path, PathBuf};

use common::{FakeClock, ScriptedTransport};
use headroom_core::http::Method;
use headroom_core::{AccountStatus, HttpResponse, Provider, RecordedTransport, Snapshot, UnixTime};
use headroom_providers::CopilotProvider;
use headroom_providers::copilot::{GhKeyring, GitHubHost, SignInError};
use headroom_providers::device_code::DeviceFlowError;

const NOW: i64 = 1_796_400_000;

struct FakeKeyring(Vec<(String, String, String)>);

impl GhKeyring for FakeKeyring {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        Ok(self
            .0
            .iter()
            .find(|(s, a, _)| s == service && a == account)
            .map(|(_, _, v)| v.clone()))
    }
}

fn temp_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("headroom-copilot-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("github-copilot")).unwrap();
    std::fs::create_dir_all(dir.join("gh")).unwrap();
    dir
}

fn provider(dir: &Path, keyring: FakeKeyring) -> CopilotProvider {
    CopilotProvider::with_sources(dir.join("github-copilot"), dir.join("gh"), Box::new(keyring))
}

fn usage_body() -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/copilot/pro-partial.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn assert_no_token_endpoint(urls: &[String]) {
    for url in urls {
        assert!(url.ends_with("/copilot_internal/user"), "unexpected request {url}");
    }
}

#[test]
fn apps_json_and_gh_logins_are_detected_once_per_host_and_login() {
    let dir = temp_dir("detect");
    std::fs::write(
        dir.join("github-copilot/apps.json"),
        r#"{"github.com:Iv1.b507a08c87ecfe98":{"user":"Octocat","oauth_token":"gho_apps","githubAppId":"Iv1.b507a08c87ecfe98"},
            "octo.ghe.com:Iv1.b507a08c87ecfe98":{"user":"mona","oauth_token":"ghu_ghe"}}"#,
    )
    .unwrap();
    // gh: same github.com login (kept once, from apps.json) plus a second host whose token is in the keychain.
    std::fs::write(
        dir.join("gh/hosts.yml"),
        "github.com:\n    git_protocol: https\n    users:\n        octocat:\n        other:\n    user: octocat\nacme.ghe.com:\n    users:\n        hubot:\n    user: hubot\n",
    )
    .unwrap();
    let keyring = FakeKeyring(vec![(
        "gh:acme.ghe.com".into(),
        "hubot".into(),
        // go-keyring-base64 of "gho_keychain"
        "go-keyring-base64:Z2hvX2tleWNoYWlu".into(),
    )]);
    let found = provider(&dir, keyring).detect().unwrap();
    let ids: Vec<_> = found.iter().map(|a| a.provider_account_id.clone().unwrap()).collect();
    assert_eq!(ids, ["github.com/Octocat", "octo.ghe.com/mona", "acme.ghe.com/hubot"]);
    assert_eq!(found[2].access_token.expose(), "gho_keychain");
    assert_eq!(found[2].source, dir.join("gh/hosts.yml"));
    assert!(found.iter().all(|a| a.expires_at.is_none()));
}

#[test]
fn ghe_host_account_reads_usage_from_its_api_host_and_never_refreshes() {
    let dir = temp_dir("ghe");
    std::fs::write(
        dir.join("github-copilot/apps.json"),
        r#"{"octo.ghe.com:Iv1.b507a08c87ecfe98":{"user":"mona","oauth_token":"ghu_ghe"}}"#,
    )
    .unwrap();
    let p = provider(&dir, FakeKeyring(Vec::new()));
    let http = RecordedTransport::new().respond(
        "https://api.octo.ghe.com/copilot_internal/user",
        HttpResponse::json(200, usage_body()),
    );
    let snapshot = Snapshot::read_all(&[&p], &http, UnixTime(NOW));
    assert_eq!(snapshot.accounts.len(), 1);
    let a = &snapshot.accounts[0];
    assert_eq!(a.id, "copilot:octo.ghe.com/mona");
    assert_eq!(a.label, "mona (octo.ghe.com)");
    let AccountStatus::Ok(report) = &a.status else {
        panic!("{:?}", a.status)
    };
    assert_eq!(report.windows.len(), 1);
    assert_eq!(http.requests(), ["https://api.octo.ghe.com/copilot_internal/user"]);
}

#[test]
fn refused_detected_token_is_a_broken_login_with_no_token_request() {
    let dir = temp_dir("refused");
    std::fs::write(
        dir.join("github-copilot/apps.json"),
        r#"{"github.com:Iv1.b507a08c87ecfe98":{"user":"octocat","oauth_token":"gho_old"}}"#,
    )
    .unwrap();
    let p = provider(&dir, FakeKeyring(Vec::new()));
    let http = RecordedTransport::new().respond(
        "https://api.github.com/copilot_internal/user",
        HttpResponse::json(401, r#"{"message":"Bad credentials"}"#),
    );
    let snapshot = Snapshot::read_all(&[&p], &http, UnixTime(NOW));
    assert!(matches!(
        snapshot.accounts[0].status,
        AccountStatus::Failed(headroom_core::ProviderError::LoginBroken { .. })
    ));
    assert_no_token_endpoint(&http.requests());
}

#[test]
fn ghe_host_input_is_accepted_and_other_hosts_are_refused() {
    assert_eq!(GitHubHost::parse("").unwrap(), GitHubHost::GitHub);
    assert_eq!(GitHubHost::parse("https://github.com/").unwrap(), GitHubHost::GitHub);
    assert_eq!(
        GitHubHost::parse(" https://Octo.GHE.com/enterprises/x ").unwrap(),
        GitHubHost::Enterprise("octo.ghe.com".into())
    );
    assert_eq!(
        GitHubHost::parse("octo").unwrap().api_url("/x"),
        "https://api.octo.ghe.com/x"
    );
    assert!(GitHubHost::parse("github.example.com").is_err());
    assert!(GitHubHost::parse("-bad.ghe.com").is_err());
}

const GHE_START: &str = "https://octo.ghe.com/login/device/code";
const GHE_TOKEN: &str = "https://octo.ghe.com/login/oauth/access_token";

fn device_start() -> HttpResponse {
    HttpResponse::json(
        200,
        r#"{"device_code":"dc-1","user_code":"ABCD-1234","verification_uri":"https://octo.ghe.com/login/device","expires_in":900,"interval":5}"#,
    )
}

#[test]
fn approved_device_code_returns_the_account_and_its_token_record() {
    let clock = FakeClock::at(NOW);
    let http = ScriptedTransport::new(clock.clone())
        .answer(GHE_START, device_start())
        .answer(
            GHE_TOKEN,
            HttpResponse::json(200, r#"{"error":"authorization_pending"}"#),
        )
        .answer(
            GHE_TOKEN,
            HttpResponse::json(
                200,
                r#"{"access_token":"ghu_new","token_type":"bearer","scope":"read:user"}"#,
            ),
        )
        .answer(
            "https://api.octo.ghe.com/user",
            HttpResponse::json(200, r#"{"login":"mona","id":7}"#),
        );
    let dir = temp_dir("signin");
    let p = provider(&dir, FakeKeyring(Vec::new()));
    let mut shown = Vec::new();
    let host = GitHubHost::parse("octo.ghe.com").unwrap();
    let signed = p
        .sign_in(&host, &http, &clock, &mut |code| {
            shown.push((code.user_code.clone(), code.link().to_owned()))
        })
        .unwrap();
    assert_eq!(
        shown,
        [("ABCD-1234".to_string(), "https://octo.ghe.com/login/device".to_string())]
    );
    assert_eq!(signed.label, "mona (octo.ghe.com)");
    assert_eq!(signed.record.access_token.expose(), "ghu_new");
    assert_eq!(signed.record.provider_account_id.as_deref(), Some("octo.ghe.com/mona"));
    let sent = http.sent();
    assert_eq!(sent[0].method, Method::Post);
    assert!(sent[0].body.contains("client_id=Iv1.b507a08c87ecfe98") && sent[0].body.contains("scope=read%3Auser"));
    assert_eq!(sent.last().unwrap().authorization.as_deref(), Some("ghu_new"));
}

#[test]
fn expired_device_code_reports_expiry_and_returns_no_account() {
    let clock = FakeClock::at(NOW);
    let http = ScriptedTransport::new(clock.clone())
        .answer(GHE_START, device_start())
        .answer(
            GHE_TOKEN,
            HttpResponse::json(200, r#"{"error":"authorization_pending"}"#),
        )
        .answer(GHE_TOKEN, HttpResponse::json(200, r#"{"error":"expired_token"}"#));
    let dir = temp_dir("expired");
    let p = provider(&dir, FakeKeyring(Vec::new()));
    let host = GitHubHost::parse("octo.ghe.com").unwrap();
    let err = p.sign_in(&host, &http, &clock, &mut |_| {}).unwrap_err();
    assert_eq!(err, SignInError::Device(DeviceFlowError::Expired));
    assert!(http.sent().iter().all(|s| !s.url.ends_with("/user")));
    // It stops at the server's expired_token answer instead of polling on.
    assert_eq!(http.sent().iter().filter(|s| s.url == GHE_TOKEN).count(), 2);
}

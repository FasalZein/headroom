//! OpenRouter Detected Account from OPENROUTER_API_KEY (ticket #10 acceptance 2, below the UI):
//! the key in the variable becomes a Detected Account read like any other, and is never sent
//! anywhere but OpenRouter's usage endpoints.

use headroom_core::{
    AccountSource, AccountStatus, HttpResponse, Provider, RecordedTransport, Secret, Snapshot, UnixTime,
};
use headroom_providers::OpenRouterProvider;

const NOW: UnixTime = UnixTime(1_796_513_400);

fn fixture(path: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"))).expect(path)
}

#[test]
fn key_in_the_environment_variable_is_a_detected_account() {
    let p = OpenRouterProvider::with_env_key(Some(Secret::new("sk-or-v1-test")));
    let http = RecordedTransport::new()
        .respond(
            "https://openrouter.ai/api/v1/key",
            HttpResponse::json(200, fixture("openrouter/key-standard.json")),
        )
        .respond(
            "https://openrouter.ai/api/v1/credits",
            HttpResponse::json(200, fixture("openrouter/credits.json")),
        );
    let providers: [&dyn Provider; 1] = [&p];
    let snap = Snapshot::read_all(&providers, &http, NOW);
    assert_eq!(snap.accounts.len(), 1);
    let a = &snap.accounts[0];
    assert_eq!(
        (a.id.as_str(), a.label.as_str()),
        ("openrouter:OPENROUTER_API_KEY", "OPENROUTER_API_KEY")
    );
    assert_eq!(a.source, AccountSource::Detected);
    let AccountStatus::Ok(report) = &a.status else {
        panic!("{:?}", a.status)
    };
    assert_eq!(report.windows.len(), 3);
    assert_eq!(report.balances.len(), 1);
    assert_eq!(
        http.requests(),
        [
            "https://openrouter.ai/api/v1/key",
            "https://openrouter.ai/api/v1/credits"
        ]
    );
}

#[test]
fn unset_or_blank_variable_detects_nothing() {
    for key in [None, Some(Secret::new("")), Some(Secret::new("  "))] {
        assert!(OpenRouterProvider::with_env_key(key).detect().unwrap().is_empty());
    }
}

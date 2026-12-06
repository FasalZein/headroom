//! Property tests (Hegel) for Proxy Hub auth-files parsing (ticket #17): arbitrary auth-files
//! entries give one Account per file of a Provider Headroom reads, disabled or not, with ids that
//! do not depend on the order of the files, and loopback-only hub URLs.

use std::net::Ipv4Addr;

use headroom_core::proxy_hub::{HubUrl, parse_auth_files, provider_of};
use hegel::TestCase;
use hegel::generators as gs;
use serde_json::{Value, json};

fn opt_text(tc: &TestCase, pool: Vec<&'static str>) -> Option<String> {
    if tc.draw(gs::booleans()) {
        Some(tc.draw(gs::sampled_from(pool)).to_owned())
    } else {
        None
    }
}

fn entry(tc: &TestCase, i: usize) -> Value {
    let provider = tc.draw(gs::sampled_from(vec![
        "claude", "codex", "xai", "gemini", "qwen", "CODEX", "",
    ]));
    let mut e = json!({
        "name": format!("file-{i}.json"),
        "provider": provider,
        "auth_index": format!("idx-{i}"),
        "disabled": tc.draw(gs::booleans()),
    });
    if let Some(email) = opt_text(tc, vec!["a@example.com", "b@example.com", " ", "c@example.com"]) {
        e["email"] = json!(email);
    }
    if let Some(id) = opt_text(tc, vec!["acct-1", "acct-2", ""]) {
        e["id_token"] = json!({ "chatgpt_account_id": id });
    }
    if tc.draw(gs::booleans()) {
        e["extra"] = json!(tc.draw(gs::text()));
    }
    e
}

#[hegel::test]
fn one_account_per_supported_auth_file_with_order_independent_ids(tc: TestCase) {
    let n = tc.draw(gs::integers::<usize>().max_value(8));
    let files: Vec<Value> = (0..n).map(|i| entry(&tc, i)).collect();
    let body = json!({ "files": files }).to_string();
    let accounts = parse_auth_files(body.as_bytes(), "fixture").unwrap();

    let supported: Vec<&Value> = files
        .iter()
        .filter(|f| provider_of(f["provider"].as_str().unwrap()).is_some())
        .collect();
    assert_eq!(accounts.len(), supported.len(), "one Account per supported file");
    for (a, f) in accounts.iter().zip(&supported) {
        assert_eq!(a.auth_index, f["auth_index"].as_str().unwrap());
        assert_eq!(a.disabled, f["disabled"].as_bool().unwrap());
        assert_eq!(Some(a.provider), provider_of(f["provider"].as_str().unwrap()));
        // The id rule (proxy_hub.rs HubAccount::key): the Provider's account id, else the
        // e-mail, else the hub's auth_index, each trimmed and only when not blank.
        let given = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let key = given(&f["id_token"]["chatgpt_account_id"])
            .or_else(|| given(&f["email"]))
            .unwrap_or_else(|| format!("proxy-hub/{}", f["auth_index"].as_str().unwrap()));
        assert_eq!(a.id(), format!("{}:{key}", a.provider.key()));
    }

    // Reversed file order: the same id for each auth file.
    let reversed: Vec<Value> = files.iter().rev().cloned().collect();
    let again = parse_auth_files(json!({ "files": reversed }).to_string().as_bytes(), "fixture").unwrap();
    for a in &accounts {
        let b = again.iter().find(|b| b.auth_index == a.auth_index).unwrap();
        assert_eq!(a.id(), b.id(), "stable id");
    }

    // Files with no e-mail and no account id never share an id.
    let anonymous: Vec<_> = accounts
        .iter()
        .filter(|a| a.email.is_none() && a.provider_account_id.is_none())
        .map(|a| a.id())
        .collect();
    let mut unique = anonymous.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), anonymous.len());
}

#[hegel::test]
fn only_loopback_ipv4_hub_urls_are_accepted(tc: TestCase) {
    let ip = Ipv4Addr::from(tc.draw(gs::integers::<u32>()));
    let port = tc.draw(gs::integers::<u16>().min_value(1));
    let url = format!("http://{ip}:{port}");
    match HubUrl::parse(&url) {
        Ok(hub) => {
            assert!(ip.is_loopback(), "{url} accepted");
            assert_eq!(hub.as_str(), url);
        }
        Err(e) => {
            assert!(!ip.is_loopback(), "{url} refused: {e}");
            assert!(e.to_string().contains(&url));
        }
    }
}

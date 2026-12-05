//! Property tests (Hegel) for ticket #7: the PKCE challenge is a valid S256 challenge for any
//! RFC 7636 verifier; the Claude window mapping keeps every reported kind (one window per limit
//! with a reading, in order) and percent used stays within 0–100.

use headroom_core::UnixTime;
use headroom_providers::claude::map_usage;
use headroom_providers::oauth::{pkce_challenge, random_token};
use hegel::Generator;
use hegel::TestCase;
use hegel::generators as gs;
use serde_json::{Value, json};

const UNRESERVED: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";

#[hegel::test]
fn pkce_challenge_is_a_valid_s256_challenge_for_any_verifier(tc: TestCase) {
    let len = tc.draw(gs::integers::<usize>().min_value(43).max_value(128));
    let chars: Vec<char> = UNRESERVED.chars().collect();
    let verifier: String = (0..len)
        .map(|_| chars[tc.draw(gs::integers::<usize>().max_value(chars.len() - 1))])
        .collect();
    let c = pkce_challenge(&verifier);
    // BASE64URL of a 32-byte SHA-256 digest without padding: 43 characters of the URL-safe alphabet.
    assert_eq!(c.len(), 43);
    assert!(
        c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "{c}"
    );
    assert_eq!(pkce_challenge(&verifier), c, "deterministic");
    let mut other = verifier.clone();
    other.push('a');
    if other.len() <= 128 {
        assert_ne!(pkce_challenge(&other), c);
    }
}

#[hegel::test]
fn generated_verifiers_are_valid_rfc_7636_verifiers(tc: TestCase) {
    let _ = tc.draw(gs::booleans());
    let v = random_token(32).unwrap();
    assert_eq!(v.len(), 43);
    assert!(v.chars().all(|c| UNRESERVED.contains(c)));
}

fn kind(tc: &TestCase) -> String {
    tc.draw(gs::one_of(vec![
        gs::sampled_from(vec![
            "session".to_string(),
            "weekly_all".into(),
            "weekly_scoped".into(),
            "monthly_x".into(),
        ])
        .boxed(),
        gs::text().min_size(1).max_size(8).boxed(),
    ]))
}

#[hegel::test]
fn window_mapping_keeps_every_reported_kind_and_percent_stays_in_range(tc: TestCase) {
    let n = tc.draw(gs::integers::<usize>().max_value(6));
    let mut limits = Vec::new();
    let mut reported = Vec::new();
    for _ in 0..n {
        let k = kind(&tc);
        let pct: Option<f64> = tc
            .draw(gs::booleans())
            .then(|| tc.draw(gs::floats::<f64>().allow_nan(false).allow_infinity(false)));
        let scope = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => Value::Null,
            1 => json!({"model": {"display_name": tc.draw(gs::text().max_size(8))}}),
            _ => json!({"model": null, "surface": tc.draw(gs::text().max_size(8))}),
        };
        if let Some(p) = pct {
            reported.push((k.clone(), p));
        }
        limits.push(json!({"kind": k, "percent": pct, "resets_at": null, "scope": scope}));
    }
    let body = json!({ "limits": limits }).to_string();
    let report = map_usage(body.as_bytes(), "gen", UnixTime(0)).expect("well-formed body maps");
    assert_eq!(
        report.windows.len(),
        reported.len(),
        "one window per limit with a reading"
    );
    for (w, (k, p)) in report.windows.iter().zip(&reported) {
        let v = w.percent_used.value();
        assert!((0.0..=100.0).contains(&v), "{v}");
        assert_eq!(v, p.clamp(0.0, 100.0));
        assert!(w.id.starts_with("claude:"));
        assert!(
            w.id["claude:".len()..].starts_with(k.as_str()),
            "window id {} keeps kind {k}",
            w.id
        );
    }
}

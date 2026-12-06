//! Property tests (Hegel) for ticket #7: the PKCE challenge is a valid S256 challenge for any
//! RFC 7636 verifier; the Claude window mapping keeps every reported kind (one window per limit
//! with a reading, in order), with the id, label and Window Reset time the spec gives it, and
//! percent used stays within 0–100.

use chrono::{DateTime, FixedOffset};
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

/// A Window Reset time as the API may send it: null, epoch seconds (possibly fractional), or an
/// RFC 3339 string at any UTC offset with or without a fraction. Returns the JSON value and the
/// whole second it names.
fn reset_time(tc: &TestCase) -> (Value, Option<i64>) {
    let secs = tc.draw(gs::integers::<i64>().min_value(0).max_value(4_000_000_000));
    match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => (Value::Null, None),
        1 => {
            let millis = tc.draw(gs::integers::<u16>().max_value(999));
            let v = if millis == 0 {
                json!(secs)
            } else {
                json!(secs as f64 + f64::from(millis) / 1000.0)
            };
            (v, Some(secs))
        }
        _ => {
            let micros = tc.draw(gs::integers::<u32>().max_value(999_999));
            let offset_min = tc.draw(gs::integers::<i32>().min_value(-14 * 60).max_value(14 * 60));
            let text = DateTime::from_timestamp(secs, micros * 1000)
                .unwrap()
                .with_timezone(&FixedOffset::east_opt(offset_min * 60).unwrap())
                .to_rfc3339();
            (json!(text), Some(secs))
        }
    }
}

/// The window id suffix and label the spec gives a limit (docs/spec.md, Providers: "session →
/// 5-hour, weekly_all → Weekly, weekly_scoped with a model scope → 'Weekly · <model>', any other
/// kind kept with its own label"); a scope is the model's display name, else the surface, when
/// non-empty. Another kind with a scope is labelled by the scope; without one, by its own name
/// with underscores as spaces.
fn expected_id_and_label(kind: &str, scope: Option<&str>) -> (String, String) {
    match (kind, scope) {
        ("session", _) => ("session".into(), "5-hour".into()),
        ("weekly_all", _) => ("weekly_all".into(), "Weekly".into()),
        ("weekly_scoped", Some(s)) => (format!("weekly_scoped:{s}"), format!("Weekly · {s}")),
        (k, Some(s)) => (format!("{k}:{s}"), s.to_owned()),
        (k, None) => (k.to_owned(), k.replace('_', " ")),
    }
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
        let (scope, scope_name) = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => (Value::Null, None),
            1 => {
                let name = tc.draw(gs::text().max_size(8));
                (
                    json!({"model": {"display_name": name}}),
                    Some(name).filter(|s| !s.is_empty()),
                )
            }
            _ => {
                let surface = tc.draw(gs::text().max_size(8));
                (
                    json!({"model": null, "surface": surface}),
                    Some(surface).filter(|s| !s.is_empty()),
                )
            }
        };
        let (reset_json, reset) = reset_time(&tc);
        if let Some(p) = pct {
            let (id, label) = expected_id_and_label(&k, scope_name.as_deref());
            reported.push((k.clone(), p, format!("claude:{id}"), label, reset));
        }
        limits.push(json!({"kind": k, "percent": pct, "resets_at": reset_json, "scope": scope}));
    }
    let body = json!({ "limits": limits }).to_string();
    let report = map_usage(body.as_bytes(), "gen", UnixTime(0)).expect("well-formed body maps");
    assert_eq!(
        report.windows.len(),
        reported.len(),
        "one window per limit with a reading"
    );
    for (w, (k, p, id, label, reset)) in report.windows.iter().zip(&reported) {
        let v = w.percent_used.value();
        assert!((0.0..=100.0).contains(&v), "{v}");
        assert_eq!(v, p.clamp(0.0, 100.0));
        assert_eq!(&w.id, id, "window id for kind {k}");
        assert_eq!(&w.label, label, "label for kind {k}");
        assert_eq!(w.resets_at, reset.map(UnixTime), "Window Reset of kind {k}");
    }
}

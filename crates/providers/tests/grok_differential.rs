//! Differential test (ticket #14): Headroom's Grok (xAI) billing mapper against herdr's usage-limits
//! xAI adapter on the same recorded billing?format=credits responses. The herdr outputs
//! (*.herdr.json) are made by scripts/herdr-grok-reference.mjs from herdr's own code (52f3fef),
//! not from this mapper. The bodies are shaped from OpenUsage v0.8's Grok decoder tests (98d8243):
//! no live Grok answer was available on 2026-12-06 (the only local xAI token got HTTP 401).
//!
//! herdr rounds percent used to a whole number (JavaScript Math.round: half up) and floors the
//! Window Reset; the comparison rounds Headroom's percent the same way. herdr names every window
//! `grok:weekly` "Weekly"; Headroom's id is `grok:credits` and its label follows currentPeriod.type,
//! so labels are compared on weekly periods only.
//!
//! Deliberate differences (DIFFERS_FROM_HERDR), where herdr shows no window:
//! - creditUsagePercent left out: proto-JSON omits zero values (OpenUsage reads it as 0 %), so
//!   Headroom shows 0 %.
//! - creditUsagePercent over 100: Headroom clamps to 100 % (the pool is used up), as every mapper.
//! - no config: Headroom reports an unexpected response naming `config` (spec, Provider trait).

use std::path::Path;

use headroom_core::ProviderError;
use headroom_providers::grok::map_billing;
use serde_json::Value;

enum Differs {
    /// Headroom shows this percent where herdr shows no window.
    Percent(f64),
    /// Headroom reports an unexpected response naming this field.
    Unexpected(&'static str),
}

const DIFFERS_FROM_HERDR: &[(&str, Differs)] = &[
    ("zero-omitted.json", Differs::Percent(0.0)),
    ("over-limit.json", Differs::Percent(100.0)),
    ("missing-config.json", Differs::Unexpected("config")),
];

#[test]
fn grok_mapper_agrees_with_herdr_on_every_recorded_response() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/grok");
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .expect("fixture dir")
        .map(|e| e.expect("entry").path())
        .collect();
    names.sort();
    let mut compared = 0;
    for path in names {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".json") || name.ends_with(".herdr.json") {
            continue;
        }
        let body = std::fs::read(&path).unwrap();
        let herdr: Value =
            serde_json::from_slice(&std::fs::read(path.with_extension("herdr.json")).expect("herdr reference exists"))
                .unwrap();
        let doc: Value = serde_json::from_slice(&body).unwrap();
        compared += 1;
        if let Some((_, differs)) = DIFFERS_FROM_HERDR.iter().find(|(n, _)| *n == name) {
            assert_eq!(herdr["windows"], serde_json::json!([]), "{name}: herdr shows no window");
            match (differs, map_billing(&body, "fixture")) {
                (Differs::Percent(p), Ok(report)) => {
                    assert_eq!(report.windows.len(), 1, "{name}");
                    assert_eq!(report.windows[0].percent_used.value(), *p, "{name}: percent");
                }
                (Differs::Unexpected(field), Err(ProviderError::UnexpectedResponse { reason, .. })) => {
                    assert!(reason.contains(field), "{name}: reason {reason:?} names {field}")
                }
                (_, other) => panic!("{name}: unexpected result {other:?}"),
            }
            continue;
        }
        let report = map_billing(&body, "fixture").unwrap_or_else(|e| panic!("{name}: {e}"));
        let want = herdr["windows"].as_array().unwrap();
        assert_eq!(report.windows.len(), want.len(), "{name}: window count");
        for (got, want) in report.windows.iter().zip(want) {
            if doc["config"]["currentPeriod"]["type"] == "USAGE_PERIOD_TYPE_WEEKLY" {
                assert_eq!(got.label, want["long"].as_str().unwrap(), "{name}: label");
            }
            assert_eq!(
                (got.percent_used.value() + 0.5).floor() as i64,
                want["percent"].as_i64().unwrap(),
                "{name}: percent"
            );
            assert_eq!(got.resets_at.map(|t| t.0), want["resetsAt"].as_i64(), "{name}: reset");
            assert_eq!(got.duration_secs, want["durationSec"].as_u64(), "{name}: duration");
        }
    }
    assert!(compared >= 7, "compared {compared} fixtures");
}

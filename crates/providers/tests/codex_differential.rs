//! Differential test (ticket #2): Headroom's Codex mapper against herdr's usage-limits Codex
//! parser on the same recorded wham/usage responses. The herdr outputs (*.herdr.json) are made by
//! scripts/herdr-codex-reference.mjs from herdr's own code, not from this mapper.
//!
//! herdr rounds percent used to a whole number and floors the Window Reset time; the comparison
//! rounds Headroom's unrounded percent the same way (JavaScript Math.round: half up).

use std::path::Path;

use headroom_providers::codex::map_usage;
use serde_json::Value;

#[test]
fn codex_mapper_agrees_with_herdr_on_every_recorded_response() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex");
    let mut compared = 0;
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .expect("fixture dir")
        .map(|e| e.expect("entry").path())
        .collect();
    names.sort();
    for path in names {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".json") || name.ends_with(".herdr.json") {
            continue;
        }
        let body = std::fs::read(&path).unwrap();
        let herdr: Value =
            serde_json::from_slice(&std::fs::read(path.with_extension("herdr.json")).expect("herdr reference exists"))
                .unwrap();
        let report = map_usage(&body, "fixture").unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            report.subscription.as_deref(),
            herdr["plan"].as_str(),
            "{name}: subscription"
        );
        let want = herdr["windows"].as_array().unwrap();
        assert_eq!(report.windows.len(), want.len(), "{name}: window count");
        for (got, want) in report.windows.iter().zip(want) {
            assert_eq!(got.id, want["id"].as_str().unwrap(), "{name}: id");
            assert_eq!(got.label, want["long"].as_str().unwrap(), "{name}: label");
            assert_eq!(
                (got.percent_used.value() + 0.5).floor() as i64,
                want["percent"].as_i64().unwrap(),
                "{name}: percent"
            );
            assert_eq!(got.resets_at.map(|t| t.0), want["resetsAt"].as_i64(), "{name}: reset");
            assert_eq!(got.duration_secs, want["durationSec"].as_u64(), "{name}: duration");
        }
        compared += 1;
    }
    assert!(
        compared >= 6,
        "expected at least 6 recorded responses, compared {compared}"
    );
}

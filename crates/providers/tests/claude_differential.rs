//! Differential test (ticket #7): Headroom's Claude mapper against herdr's usage-limits Claude
//! adapter on the same recorded api/oauth/usage and /profile responses, including the older
//! five_hour/seven_day shape. The herdr outputs (*.herdr.json) come from
//! scripts/herdr-claude-reference.mjs running herdr's own code, not from this mapper.
//!
//! herdr rounds percent used (JavaScript Math.round, half up) and floors the Window Reset time;
//! the comparison rounds Headroom's unrounded percent the same way. herdr's window ids carry no
//! Provider prefix; Headroom's are `claude:<herdr id>`.

use std::path::Path;

use headroom_core::UnixTime;
use headroom_providers::claude::{map_profile, map_usage};
use serde_json::Value;

#[test]
fn claude_mapper_agrees_with_herdr_on_every_recorded_response() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude");
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .expect("fixture dir")
        .map(|e| e.expect("entry").path())
        .collect();
    names.sort();
    let (mut usage, mut profile) = (0, 0);
    for path in names {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".json") || name.ends_with(".herdr.json") {
            continue;
        }
        let body = std::fs::read(&path).unwrap();
        let herdr: Value =
            serde_json::from_slice(&std::fs::read(path.with_extension("herdr.json")).expect("herdr reference exists"))
                .unwrap();
        if name.starts_with("profile-") {
            let plan = map_profile(&body, "fixture").unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(plan.as_deref(), herdr["plan"].as_str(), "{name}: subscription");
            profile += 1;
            continue;
        }
        let report = map_usage(&body, "fixture", UnixTime(0)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let want = herdr["windows"].as_array().unwrap();
        assert_eq!(report.windows.len(), want.len(), "{name}: window count");
        for (got, want) in report.windows.iter().zip(want) {
            assert_eq!(got.id, format!("claude:{}", want["id"].as_str().unwrap()), "{name}: id");
            assert_eq!(got.label, want["long"].as_str().unwrap(), "{name}: label");
            assert_eq!(
                (got.percent_used.value() + 0.5).floor() as i64,
                want["percent"].as_i64().unwrap(),
                "{name}: percent"
            );
            assert_eq!(got.resets_at.map(|t| t.0), want["resetsAt"].as_i64(), "{name}: reset");
            assert_eq!(got.duration_secs, want["durationSec"].as_u64(), "{name}: duration");
        }
        usage += 1;
    }
    assert!(
        usage >= 4 && profile >= 4,
        "compared {usage} usage and {profile} profile fixtures"
    );
}

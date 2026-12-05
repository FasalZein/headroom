//! Property tests (Hegel) for the Codex mapper (ticket #2): percent used is clamped to 0–100, the
//! Window Reset time is preserved, both windows come out in primary-then-secondary order, and a
//! response that does not match the expected shape is an "unexpected response" (spec, Provider
//! trait) naming the bad field.

use headroom_core::ProviderError;
use headroom_providers::codex::map_usage;
use hegel::Generator;
use hegel::TestCase;
use hegel::generators as gs;
use hegel::generators::BoxedGenerator;
use serde_json::{Map, Value, json};

const SLOTS: [&str; 2] = ["primary", "secondary"];

/// A field of a generated body: left out, explicit null, or a value.
#[derive(Clone, Debug)]
enum Field {
    Absent,
    Null,
    Set(Value),
}

fn draw_field(tc: &TestCase, value: BoxedGenerator<'static, Value>) -> Field {
    match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => Field::Absent,
        1 => Field::Null,
        _ => Field::Set(tc.draw(value)),
    }
}

fn put(obj: &mut Map<String, Value>, key: &str, field: &Field) {
    match field {
        Field::Absent => {}
        Field::Null => {
            obj.insert(key.into(), Value::Null);
        }
        Field::Set(v) => {
            obj.insert(key.into(), v.clone());
        }
    }
}

fn percent() -> BoxedGenerator<'static, Value> {
    gs::floats::<f64>()
        .allow_nan(false)
        .allow_infinity(false)
        .map(|v| json!(v))
        .boxed()
}

fn seconds() -> BoxedGenerator<'static, Value> {
    gs::one_of(vec![
        gs::sampled_from(vec![0u64, 18_000, 604_800]).boxed(),
        gs::integers::<u64>().max_value(u64::from(u32::MAX)).boxed(),
    ])
    .map(|v| json!(v))
    .boxed()
}

/// Whole and fractional Unix times within f64's exact-integer range.
fn reset_at() -> BoxedGenerator<'static, Value> {
    gs::one_of(vec![
        gs::integers::<i64>()
            .min_value(-(1 << 52))
            .max_value(1 << 52)
            .map(|v| json!(v))
            .boxed(),
        // A whole second plus a fraction: negative and positive times with a real fractional part.
        gs::tuples2(
            gs::integers::<i32>(),
            gs::floats::<f64>().min_value(0.0).max_value_exclusive(1.0),
        )
        .map(|(whole, frac)| json!(f64::from(whole) + frac))
        .boxed(),
    ])
    .boxed()
}

/// A wham/usage window object whose used_percent key is always present (null or a number).
fn draw_window(tc: &TestCase) -> Value {
    let mut w = Map::new();
    let used = match draw_field(tc, percent()) {
        Field::Absent => Field::Null,
        f => f,
    };
    put(&mut w, "used_percent", &used);
    put(&mut w, "limit_window_seconds", &draw_field(tc, seconds()));
    put(&mut w, "reset_at", &draw_field(tc, reset_at()));
    Value::Object(w)
}

/// A well-formed body: rate_limit present (null or an object), each slot absent, null or a window.
fn draw_body(tc: &TestCase) -> String {
    let mut body = Map::new();
    put(
        &mut body,
        "plan_type",
        &draw_field(tc, gs::text().map(Value::String).boxed()),
    );
    if tc.draw(gs::booleans()) {
        body.insert("rate_limit".into(), Value::Null);
    } else {
        let mut rl = Map::new();
        for slot in SLOTS {
            let window = match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => Field::Absent,
                1 => Field::Null,
                _ => Field::Set(draw_window(tc)),
            };
            put(&mut rl, &format!("{slot}_window"), &window);
        }
        body.insert("rate_limit".into(), Value::Object(rl));
    }
    Value::Object(body).to_string()
}

fn unexpected_reason(body: &str) -> String {
    match map_usage(body.as_bytes(), "generated") {
        Err(ProviderError::UnexpectedResponse { reason, .. }) => reason,
        other => panic!("{body}: expected an unexpected response, got {other:?}"),
    }
}

// Requirement (#2): every window that reports used_percent maps to one Usage Window, primary then
// secondary, with the percent clamped to 0–100 (the value itself when in range), the Window Reset
// time floored to whole seconds, and the window length kept. The expected values are read from the
// same JSON text the mapper parses, so f64 parsing cannot differ by an ULP.
#[hegel::test(test_cases = 2000)]
fn mapped_windows_pin_percent_reset_duration_and_order(tc: TestCase) {
    let body = draw_body(&tc);
    let doc: Value = serde_json::from_str(&body).expect("generated body is JSON");
    let report = map_usage(body.as_bytes(), "generated").unwrap_or_else(|e| panic!("{body}: {e}"));
    assert_eq!(report.subscription.as_deref(), doc["plan_type"].as_str(), "{body}");
    let want: Vec<(&str, &Value)> = SLOTS
        .iter()
        .filter_map(|slot| {
            let w = &doc["rate_limit"][format!("{slot}_window")];
            (!w["used_percent"].is_null()).then_some((*slot, w))
        })
        .collect();
    assert_eq!(report.windows.len(), want.len(), "{body}");
    for (got, (slot, w)) in report.windows.iter().zip(want) {
        assert_eq!(got.id, format!("codex:{slot}"), "{body}");
        let used = w["used_percent"].as_f64().expect("number");
        assert_eq!(got.percent_used.value(), used.clamp(0.0, 100.0), "{body}");
        let secs = w["limit_window_seconds"].as_u64();
        assert_eq!(got.duration_secs, secs.filter(|s| *s > 0), "{body}");
        match secs {
            Some(18_000) => assert_eq!(got.label, "5-hour"),
            Some(604_800) => assert_eq!(got.label, "Weekly"),
            _ => {}
        }
        let reset = w["reset_at"].as_f64().map(|r| r.floor() as i64);
        assert_eq!(got.resets_at.map(|t| t.0), reset, "{body}");
    }
}

/// A JSON value of a type that none of the mapped fields accepts as a number.
fn non_number() -> BoxedGenerator<'static, Value> {
    gs::one_of(vec![
        gs::text().map(Value::String).boxed(),
        gs::booleans().map(Value::Bool).boxed(),
        gs::just(json!([])).boxed(),
        gs::just(json!({})).boxed(),
    ])
    .boxed()
}

// Requirement (spec, Provider trait): a wrong-typed field is an unexpected response whose reason
// names the field.
#[hegel::test(test_cases = 2000)]
fn wrong_typed_field_is_unexpected_response_naming_it(tc: TestCase) {
    let slot = tc.draw(gs::sampled_from(SLOTS.to_vec()));
    let key = format!("{slot}_window");
    let mut window = json!({ "used_percent": 10.0, "limit_window_seconds": 18000, "reset_at": 1 });
    let mut body = json!({ "plan_type": "plus", "rate_limit": { key.as_str(): null } });
    let field = tc.draw(gs::sampled_from(vec![
        "body",
        "rate_limit",
        "used_percent",
        "limit_window_seconds",
        "reset_at",
        "window",
    ]));
    match field {
        "body" => {
            body = tc.draw(gs::one_of(vec![
                non_number().filter(|v| !v.is_object()).boxed(),
                percent().boxed(),
                gs::just(Value::Null).boxed(),
            ]))
        }
        "rate_limit" => body["rate_limit"] = tc.draw(non_number().filter(|v| !v.is_object())),
        "used_percent" => window["used_percent"] = tc.draw(non_number()),
        "limit_window_seconds" => {
            window["limit_window_seconds"] = tc.draw(gs::one_of(vec![
                non_number().boxed(),
                gs::integers::<i64>().max_value(-1).map(|v| json!(v)).boxed(),
                gs::floats::<f64>()
                    .allow_nan(false)
                    .allow_infinity(false)
                    .filter(|v| v.fract() != 0.0)
                    .map(|v| json!(v))
                    .boxed(),
            ]))
        }
        "reset_at" => window["reset_at"] = tc.draw(non_number()),
        _ => {
            window = tc.draw(gs::one_of(vec![
                non_number().filter(|v| !v.is_object()).boxed(),
                percent(),
            ]))
        }
    }
    if body.is_object() && body["rate_limit"].is_object() {
        body["rate_limit"][key.as_str()] = window;
    }
    let reason = unexpected_reason(&body.to_string());
    assert!(
        reason.contains(field),
        "{body}: reason {reason:?} does not name {field}"
    );
}

// Requirement (spec, Provider trait; decision on review note 4): a body without the rate_limit
// key, or a window object without used_percent, no longer matches the endpoint's shape and is an
// unexpected response naming the missing field, not an empty window list. herdr skips both
// silently; codex_differential.rs records that deliberate difference.
#[hegel::test(test_cases = 2000)]
fn missing_rate_limit_or_used_percent_is_unexpected_response(tc: TestCase) {
    let mut body = Map::new();
    put(
        &mut body,
        "plan_type",
        &draw_field(&tc, gs::text().map(Value::String).boxed()),
    );
    let missing = if tc.draw(gs::booleans()) {
        "rate_limit"
    } else {
        let slot = tc.draw(gs::sampled_from(SLOTS.to_vec()));
        let mut w = draw_window(&tc);
        w.as_object_mut().expect("window object").remove("used_percent");
        body.insert("rate_limit".into(), json!({ format!("{slot}_window"): w }));
        "used_percent"
    };
    let body = Value::Object(body).to_string();
    let reason = unexpected_reason(&body);
    assert!(
        reason.contains(missing),
        "{body}: reason {reason:?} does not name {missing}"
    );
}

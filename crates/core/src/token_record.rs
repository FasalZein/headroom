//! The record stored for an Account signed in inside Headroom (spec, "Secrets"): only what is
//! needed, the access token, refresh token, expiry and the Provider's account id.

use std::fmt;

use serde_json::{Map, Value, json};

use crate::{Secret, UnixTime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenRecord {
    pub access_token: Secret,
    pub refresh_token: Option<Secret>,
    pub expires_at: Option<UnixTime>,
    pub provider_account_id: Option<String>,
}

/// Why a stored value is not a [`TokenRecord`]. Never carries the value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordError(&'static str);

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "stored token record is invalid: {}", self.0)
    }
}
impl std::error::Error for RecordError {}

impl TokenRecord {
    /// The record as compact JSON with keys in this order: `{"a":…,"e":…,"i":…,"r":…,"v":1}`,
    /// absent fields left out. Stored bytes; pinned by crates/core/tests/secret_store_format.rs.
    pub fn encode(&self) -> Secret {
        let mut map = Map::new();
        map.insert("v".into(), json!(1));
        map.insert("a".into(), json!(self.access_token.expose()));
        if let Some(r) = &self.refresh_token {
            map.insert("r".into(), json!(r.expose()));
        }
        if let Some(e) = self.expires_at {
            map.insert("e".into(), json!(e.0));
        }
        if let Some(i) = &self.provider_account_id {
            map.insert("i".into(), json!(i));
        }
        Secret::new(Value::Object(map).to_string())
    }

    pub fn decode(stored: &Secret) -> Result<Self, RecordError> {
        let value: Value = serde_json::from_str(stored.expose()).map_err(|_| RecordError("not JSON"))?;
        let map = value.as_object().ok_or(RecordError("not a JSON object"))?;
        if map.get("v").and_then(Value::as_i64) != Some(1) {
            return Err(RecordError("unknown version"));
        }
        let text = |key: &str| -> Result<Option<String>, RecordError> {
            match map.get(key) {
                None => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.clone())),
                Some(_) => Err(RecordError("a text field holds another type")),
            }
        };
        let access_token = text("a")?.ok_or(RecordError("no access token"))?;
        let expires_at = match map.get("e") {
            None => None,
            Some(v) => Some(UnixTime(v.as_i64().ok_or(RecordError("expiry is not an integer"))?)),
        };
        Ok(Self {
            access_token: Secret::new(access_token),
            refresh_token: text("r")?.map(Secret::new),
            expires_at,
            provider_account_id: text("i")?,
        })
    }
}

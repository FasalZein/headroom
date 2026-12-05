//! Reads claims from a JWT payload without verifying it: Headroom only needs the expiry and
//! the e-mail of a token another tool saved, never to trust it.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;

/// The decoded payload, or a reason naming what was wrong.
pub fn claims(token: &str) -> Result<Value, String> {
    let payload = token.split('.').nth(1).ok_or("token is not a JWT (no payload part)")?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .map_err(|e| format!("JWT payload is not base64url: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("JWT payload is not JSON: {e}"))
}

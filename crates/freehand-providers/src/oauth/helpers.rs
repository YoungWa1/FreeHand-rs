//! Small Python-compatible helpers shared by the sign-in flow: base64url, query parsing, JWT claims and
//! timestamps.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use freehand_core::py::{py_str, truthy as py_truthy};

use super::policy;
use super::AuthError;

pub fn uuid4() -> String {
    let mut bytes = [0u8; 16];
    if !fill_random(&mut bytes) {
        let mixed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos() as u64)
            .unwrap_or(0)
            ^ ((std::process::id() as u64) << 32)
            ^ 0x9E37_79B9_7F4A_7C15;
        let mut state = mixed | 1;
        for byte in bytes.iter_mut() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *byte = (state & 0xFF) as u8;
        }
    }
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

pub(super) fn py_float(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::String(text) => text.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

#[cfg(unix)]
pub(super) fn fill_random(buffer: &mut [u8]) -> bool {
    use std::io::Read;
    match fs::File::open("/dev/urandom") {
        Ok(mut source) => source.read_exact(buffer).is_ok(),
        Err(_) => false,
    }
}

#[cfg(windows)]
pub(super) fn fill_random(buffer: &mut [u8]) -> bool {
    use std::ffi::c_void;
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(algorithm: *mut c_void, bytes: *mut u8, count: u32, flags: u32) -> i32;
    }
    /// `BCRYPT_USE_SYSTEM_PREFERRED_RNG`.
    const SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    // SAFETY: `buffer` is a live mutable slice and the call writes at most `len` bytes into it; the status is
    // checked before the bytes are used.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            SYSTEM_PREFERRED_RNG,
        )
    };
    status >= 0
}

#[cfg(not(any(unix, windows)))]
pub(super) fn fill_random(_buffer: &mut [u8]) -> bool {
    false
}

// ----------------------------------------------------------------------------------------------------------------- //
// Small Python-compatible helpers
// ----------------------------------------------------------------------------------------------------------------- //

/// `base64.urlsafe_b64encode(...).rstrip(b"=")` (`auth._PRIVATE_HOMES`).
pub fn b64url(data: &[u8]) -> String {
    freehand_core::encoding::base64url_encode(data)
}

/// The inverse of [`b64url`], tolerant about padding as Python's `urlsafe_b64decode` is once the padding is added.
pub fn b64url_decode(text: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u32> {
        match byte {
            b'A'..=b'Z' => Some((byte - b'A') as u32),
            b'a'..=b'z' => Some((byte - b'a') as u32 + 26),
            b'0'..=b'9' => Some((byte - b'0') as u32 + 52),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    }
    let trimmed = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(trimmed.len() / 4 * 3 + 2);
    let mut bits = 0u32;
    let mut have = 0u32;
    for byte in trimmed.bytes() {
        let digit = value(byte)?;
        bits = (bits << 6) | digit;
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push(((bits >> have) & 0xFF) as u8);
        }
    }
    Some(out)
}

/// `urllib.parse.quote_plus`: everything but `A-Za-z0-9_.-~` escaped, space as `+` (`auth.py` uses `urlencode`).
pub fn quote_plus(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(byte as char),
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// `urllib.parse.urlencode(fields)`: the order given is the order written, which the fixture comparison needs.
pub fn form_urlencode(fields: &[(&str, String)]) -> String {
    fields
        .iter()
        .map(|(name, value)| format!("{}={}", quote_plus(name), quote_plus(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// `urllib.parse.unquote_plus` over the bytes of one query component.
pub(super) fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            // Decode over bytes, never by slicing &str at byte offsets (X C6): a non-ASCII byte next to '%' used to
            // land the slice inside a multi-byte character and panic.
            b'%' if index + 2 < bytes.len() => {
                let high = (bytes[index + 1] as char).to_digit(16);
                let low = (bytes[index + 2] as char).to_digit(16);
                match (high, low) {
                    (Some(high), Some(low)) => {
                        out.push((high * 16 + low) as u8);
                        index += 3;
                    }
                    _ => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `urllib.parse.parse_qs(query, keep_blank_values=False)` reduced to `{k: v[0]}` (`auth._Callback`).
///
/// The blank-value filter is not decoration: `?code=&state=x` has no `code` upstream, and a `Some("")` here would
/// change which of the 400 pages the browser is shown.
pub fn parse_query(query: &str) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for part in query.split('&') {
        if part.is_empty() {
            continue;
        }
        let (raw_name, raw_value) = part.split_once('=').unwrap_or((part, ""));
        let name = percent_decode(raw_name);
        let value = percent_decode(raw_value);
        if value.is_empty() {
            continue;
        }
        if !pairs.iter().any(|(existing, _)| existing == &name) {
            pairs.push((name, value));
        }
    }
    pairs
}

/// `urllib.parse.urlsplit` for the one URL shape the loopback server sees: `path` and `query`, fragment dropped.
pub(super) fn split_target(target: &str) -> (String, String) {
    let without_fragment = target.split('#').next().unwrap_or(target);
    match without_fragment.split_once('?') {
        Some((path, query)) => (path.to_string(), query.to_string()),
        None => (without_fragment.to_string(), String::new()),
    }
}

/// `auth.error_code`, including the `or` that skips falsy codes.
///
/// A body that is not a JSON object, or an `error` that is neither a dict nor a string and has no top-level
/// `code`, is `None`. `Some("")` is possible (a top-level `{"error": ""}`): Python returns the empty string and the
/// callers then apply `or "no error code"` themselves.
pub fn error_code(body: &str) -> Option<String> {
    let data: Value = serde_json::from_str(body).ok()?;
    let object = data.as_object()?;
    match object.get("error") {
        Some(Value::Object(inner)) => truthy_text(inner.get("code")).or_else(|| truthy_text(inner.get("type"))),
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => None,
        None => object.get("code").map(py_str),
    }
}

/// Python truthiness of a `str(...)`-able value: empty, zero, `false`, `null` and empty containers are falsy.
pub(super) fn truthy_text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(value) if py_truthy(value) => Some(py_str(value)),
        _ => None,
    }
}

/// `auth.auth_base()`: `$FREEHAND_AUTH_BASE` or `https://auth.openai.com`, without a trailing slash.
pub fn auth_base() -> String {
    let configured = std::env::var("FREEHAND_AUTH_BASE").unwrap_or_default();
    if configured.is_empty() {
        "https://auth.openai.com".to_string()
    } else {
        let trimmed = configured.trim_end_matches('/');
        // 0.2.2.3: an auth base that would send the authorization code / refresh token over plain HTTP to a remote
        // host is refused (only https, or http on loopback for a local relay/test server).
        if policy::auth_base_allowed(trimmed) {
            trimmed.to_string()
        } else {
            "https://auth.openai.com".to_string()
        }
    }
}

/// `jwt_claims` (`auth.jwt_claims`): the payload segment, padded to a multiple of four before decoding.
pub fn jwt_claims(token: &str) -> Result<Value, AuthError> {
    let payload = match token.split('.').nth(1) {
        Some(payload) => payload,
        None => return Err(AuthError::new("malformed ID token (the token is not a three-part JWT)")),
    };
    let bytes =
        b64url_decode(payload).ok_or_else(|| AuthError::new("malformed ID token (the payload is not base64url)"))?;
    serde_json::from_slice(&bytes).map_err(|err| AuthError::new(format!("malformed ID token ({err})")))
}

/// `check_id_token` (`auth.check_id_token`): claims only, no signature.
///
/// The docstring of the original gives the reason this is enough: the token arrives over TLS straight from the
/// token endpoint, which OpenID Connect Core 3.1.3.7 accepts where a signature verifier is unavailable, and the
/// standard library has no RS256 verifier.
pub fn check_id_token(id_token: &str, client_id: &str, nonce: &str, base: &str, now: f64) -> Result<Value, AuthError> {
    let claims = jwt_claims(id_token)?;
    if claims.get("iss").map(py_str).as_deref() != Some(base) {
        return Err(AuthError::new("ID token issuer does not match"));
    }
    let audience_ok = match claims.get("aud") {
        Some(Value::String(audience)) => audience == client_id,
        Some(Value::Array(items)) => items.iter().any(|item| item.as_str() == Some(client_id)),
        _ => false,
    };
    if !audience_ok {
        return Err(AuthError::new("ID token audience does not match the issued client ID"));
    }
    // The 60 seconds of slack are upstream's clock-skew allowance (`auth.check_id_token`).
    if py_float(claims.get("exp").unwrap_or(&Value::Null)) < now - 60.0 {
        return Err(AuthError::new("ID token has expired"));
    }
    if claims.get("nonce").and_then(Value::as_str) != Some(nonce) {
        return Err(AuthError::new("ID token nonce does not match this sign-in"));
    }
    match claims.get("sub") {
        Some(value) if py_truthy(value) => Ok(claims),
        _ => Err(AuthError::new("ID token has no subject")),
    }
}

/// `time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(t))`, the `saved_at` format (`auth.check_id_token`).
pub fn utc_stamp(unix: f64) -> String {
    let seconds = unix.floor() as i64;
    let days = seconds.div_euclid(86_400);
    let part = seconds.rem_euclid(86_400);
    let (year, month, day) = freehand_core::civil::civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        part / 3600,
        (part % 3600) / 60,
        part % 60
    )
}

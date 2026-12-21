//! The ChatGPT browser sign-in: OAuth 2 authorization code + PKCE on `127.0.0.1`.
//!
//! Ported from `runtime/auth.py`. Upstream this module is not separate: `login`, `Store.access_token`,
//! `logout`, the loopback `_Callback` and the token helpers all live in `auth.py`. They are split out here for one
//! reason only: the flow needs a browser, an HTTPS client and a clock, and every one of them has to be injectable
//! so a test never opens a real browser or a socket to the internet. `auth.rs` keeps the on-disk `Store` and the
//! command surface, and declares this module (`#[path = "oauth.rs"] pub(crate) mod oauth;`) so the M4 acceptance
//! test that compiles `auth.rs` on its own keeps seeing a self-contained module tree.
//!
//! What is a byte-for-byte contract, and what is not:
//!
//! * `auth.json` — bytes, field names, field order, `indent=1` ASCII escaping, atomic replace and `0600` — is the
//!   same contract `auth.rs::Store::save` already implements; this module only decides *what* to write.
//! * The authorize URL's parameter order and the form bodies are compared field by field: the Python
//!   `urlencode` of the same ordered list.
//! * The loopback pages (`Signed in. …`, `Not found.`, …) are compared literally.
//! * `AuthError` messages other than the token-exchange paths are reproduced literally; Rust cannot reproduce
//!   Python exception text embedded in `malformed ID token (…)`, which is recorded in the module docs upstream
//!   (`docs/06-impl-session.md` §T-A9).
//!
//! Failure semantics follow `auth.NeedLogin` and `auth.AuthError`: an `AuthError` is a sign-in that may be tried
//! again, a `TokenError::NeedLogin` is one only `freehand login` clears.  Both are strings to the person.

// The injected seams (`CallbackServer::port`, `random_token`, `form_urlencode`, …) are the test and integration
// surface of a flow whose two callers are `auth.rs` and the tests; "not called from the binary yet" is not dead
// code, the same reason `auth.rs` allows this.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use freehand_core::py::{py_str, truthy as py_truthy};

/// A sign-in problem, in the words shown to the person (`auth.AuthError`). It lives in the shared OAuth module so
/// the CLI and the web server use one flow and one type.
#[derive(Debug)]
pub struct AuthError(String);

impl AuthError {
    pub fn new(message: impl Into<String>) -> Self {
        AuthError(message.into())
    }

    /// The sentence, for callers that print it without the error wrapper (`TokenError::message`).
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AuthError {}

impl From<std::io::Error> for AuthError {
    fn from(err: std::io::Error) -> Self {
        AuthError(err.to_string())
    }
}

/// The store operations the browser sign-in and token lifecycle need from `auth.json` (`auth.Store`): the CLI's
/// `Store` and the web server's home-backed store both implement it.
pub trait LoginStore {
    fn host_id(&self) -> Result<String, AuthError>;
    fn active(&self) -> Result<Option<Value>, AuthError>;
    fn load(&self) -> Result<Value, AuthError>;
    fn save(&self, data: &Value) -> Result<(), AuthError>;
    fn lock(&self, timeout_ms: u64) -> Result<freehand_core::lock::Guard, AuthError>;
}

/// The wait for `auth.lock` during a refresh (`auth.Store.has_login`).
pub const LOCK_TIMEOUT_MS: u64 = 30_000;

/// `uuid.uuid4()` in the dashed spelling `auth.Store.host_id` uses (`urn:uuid:…`).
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

fn py_float(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::String(text) => text.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn active_account(data: &Value) -> Option<Value> {
    let subject = data.get("active")?.as_str()?;
    data.get("accounts")?
        .get(subject)
        .filter(|account| account.is_object())
        .cloned()
}

fn account_mut(data: &mut Value) -> Option<&mut Value> {
    let subject = data.get("active")?.as_str()?.to_string();
    data.get_mut("accounts")?.get_mut(&subject)
}

#[cfg(unix)]
fn fill_random(buffer: &mut [u8]) -> bool {
    use std::io::Read;
    match fs::File::open("/dev/urandom") {
        Ok(mut source) => source.read_exact(buffer).is_ok(),
        Err(_) => false,
    }
}

#[cfg(windows)]
fn fill_random(buffer: &mut [u8]) -> bool {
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
fn fill_random(_buffer: &mut [u8]) -> bool {
    false
}

/// The name shown in the sign-in page and sent as `agent_name_hint` on the first registration (`auth.fcntl`).
pub const AGENT_NAME: &str = "Freehand";
/// The public client ID the first sign-in starts with; OpenAI answers with the issued ID (`auth.fcntl`).
pub const DYNAMIC_CLIENT_ID: &str = "dynamic_agent_client";
/// The API the access token is for (`auth.fcntl`).
pub const RESOURCE: &str = "https://api.openai.com/v1";
/// The scope that lets the token draw on the person's ChatGPT plan (`auth.fcntl`).
pub const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
/// Everything the token endpoint is asked for, in this order (the order is visible in `auth.json:scopes`).
pub const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
/// The one path the loopback server answers; every other path is a 404 and the server keeps listening
/// (`auth.SCOPE`, `auth.SCOPE`).
pub const CALLBACK_PATH: &str = "/auth/callback";
/// Upstream's fixed callback port; the auction URL falls back to a system-assigned one when it is taken
/// (`auth.SCOPE`, `auth.SCOPE`).
pub const DEFAULT_PORT: u16 = 1455;
/// Refresh this long before expiry so that no request starts with a token about to lapse (`auth.SCOPE`).
pub const REFRESH_MARGIN_S: f64 = 300.0;
/// Refresh errors that mean the token set is gone for good; the tokens are cleared and `login` is required
/// (`auth.login`).
pub const TERMINAL_REFRESH_ERRORS: &[&str] = &[
    "invalid_grant",
    "invalid_refresh_token",
    "token_expired",
    "refresh_token_expired",
    "refresh_token_invalidated",
    "refresh_token_reused",
];
/// The default wait for the browser, in seconds (`auth.login(..., timeout=600)`).
pub const LOGIN_TIMEOUT_S: u64 = 600;

// ----------------------------------------------------------------------------------------------------------------- //
// Small Python-compatible helpers
// ----------------------------------------------------------------------------------------------------------------- //

/// `base64.urlsafe_b64encode(...).rstrip(b"=")` (`auth._PRIVATE_HOMES`).
pub fn b64url(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let first = chunk[0] as u32;
        let second = chunk.get(1).copied().unwrap_or(0) as u32;
        let third = chunk.get(2).copied().unwrap_or(0) as u32;
        let bits = (first << 16) | (second << 8) | third;
        out.push(ALPHABET[((bits >> 18) & 0x3F) as usize] as char);
        out.push(ALPHABET[((bits >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((bits >> 6) & 0x3F) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(bits & 0x3F) as usize] as char);
        }
    }
    out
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
fn percent_decode(text: &str) -> String {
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
fn split_target(target: &str) -> (String, String) {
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
fn truthy_text(value: Option<&Value>) -> Option<String> {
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
        configured.trim_end_matches('/').to_string()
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
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        part / 3600,
        (part % 3600) / 60,
        part % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ----------------------------------------------------------------------------------------------------------------- //
// Injected dependencies
// ----------------------------------------------------------------------------------------------------------------- //

/// A failed HTTP call, split the way urllib splits it.
#[derive(Debug, Clone)]
pub struct HttpError {
    /// `Some(status)` for an HTTP status the service answered with; `None` for a transport failure.
    pub status: Option<u16>,
    /// The reply body (`HTTPError`) or the transport error's text.
    pub body: String,
    /// The Python exception class name the message carries: `HTTPError`, `URLError`, `TimeoutError`,
    /// `ConnectionError` or `JSONDecodeError`.
    pub kind: &'static str,
}

impl HttpError {
    /// A reply with a status outside 2xx (`urllib.error.HTTPError`).
    pub fn status(status: u16, body: impl Into<String>) -> Self {
        HttpError {
            status: Some(status),
            body: body.into(),
            kind: "HTTPError",
        }
    }

    /// A transport failure (`URLError` and friends).
    pub fn transport(kind: &'static str, body: impl Into<String>) -> Self {
        HttpError {
            status: None,
            body: body.into(),
            kind,
        }
    }
}

/// `post_form` / `get_json` (`auth.post_form`), injected so a test never reaches the network.
pub trait HttpClient {
    /// `urllib.parse.urlencode(fields)` as the body of an `application/x-www-form-urlencoded` POST.
    fn post_form(&self, url: &str, fields: &[(&str, String)]) -> Result<Value, HttpError>;
    /// A GET whose reply is JSON, with an optional Bearer token.
    fn get_json(&self, url: &str, token: Option<&str>) -> Result<Value, HttpError>;
}

/// A clock, injected for the 300-second refresh boundary, `expires_at` and `logout`'s 1/2/3-second waits.
pub trait Clock {
    /// `time.time()`: seconds since the epoch, fraction included.
    fn now(&self) -> f64;
    /// `time.sleep(seconds)`.
    fn sleep(&self, seconds: f64);
}

/// A random source, injected so the PKCE verifier, the state and the nonce can be made deterministic in a test.
pub trait Rng {
    fn bytes(&self, count: usize) -> Vec<u8>;
}

/// Everything `login` talks to besides the store, in the one place a test replaces it.
pub struct Deps<'a> {
    pub http: &'a dyn HttpClient,
    pub clock: &'a dyn Clock,
    pub rng: &'a dyn Rng,
    /// `None` is upstream's `--no-browser`: print the link and do not start anything.
    pub open_browser: Option<&'a dyn Fn(&str)>,
    /// Upstream's `notify`: the sentence and the URL, printed before the wait starts.
    pub notify: &'a dyn Fn(&str),
    pub timeout: Duration,
    pub port: u16,
    pub new_account: bool,
}

impl Deps<'static> {
    /// The real dependencies: reqwest over rustls, the system clock and RNG, the platform browser, stdout.
    ///
    /// The return type has a `'static` lifetime because every referent is a `static`; callers can still override
    /// one field (the CLI clears `open_browser` on a remote machine) before calling [`login`].
    pub fn real() -> Deps<'static> {
        Deps {
            http: &REAL_HTTP,
            clock: &SYSTEM_CLOCK,
            rng: &SYSTEM_RNG,
            open_browser: Some(&BROWSER_OPENER),
            notify: &PRINT_NOTIFY,
            timeout: Duration::from_secs(LOGIN_TIMEOUT_S),
            port: DEFAULT_PORT,
            new_account: false,
        }
    }
}

/// The production clock; a test uses its own and never waits.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs_f64())
            .unwrap_or(0.0)
    }

    fn sleep(&self, seconds: f64) {
        if seconds > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(seconds));
        }
    }
}

/// The production random source: the same OS entropy `Store::host_id`'s `uuid4` already uses.
pub struct SystemRng;

impl Rng for SystemRng {
    fn bytes(&self, count: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; count];
        if !fill_random(&mut bytes) {
            // No system source: mix the clock and the process so the values stay unique to this run. A repeated
            // verifier would still be unusable to an attacker only through a collision across processes, and a
            // failed sign-in says so, so this is a fallback rather than an abort.
            let mixed = SystemClock.now().to_bits() ^ ((std::process::id() as u64) << 32) ^ 0xD1B5_4A32_D192_ED03;
            let mut state = mixed | 1;
            for byte in bytes.iter_mut() {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                *byte = (state & 0xFF) as u8;
            }
        }
        bytes
    }
}

/// `secrets.token_urlsafe(32)`: 32 random bytes base64url, 43 characters.
pub fn random_token(rng: &dyn Rng) -> String {
    b64url(&rng.bytes(32))
}

/// `b64url(hashlib.sha256(verifier.encode()).digest())` (`auth.b64url`).
pub fn code_challenge(verifier: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    b64url(&hasher.finalize())
}

// ----------------------------------------------------------------------------------------------------------------- //
// Loopback callback server
// ----------------------------------------------------------------------------------------------------------------- //

/// One callback the browser made with the expected `state`.
#[derive(Debug, Clone)]
pub struct CallbackResult {
    query: Vec<(String, String)>,
    /// The page the server answered with (200 or 400).
    pub status: u16,
    /// The page's `<p>` text.
    pub text: String,
}

impl CallbackResult {
    /// `{k: v[0]}[name]`: the first value for a query name, non-empty.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// `auth._Callback`: a `127.0.0.1` listener started before the browser opens.
pub struct CallbackServer {
    port: u16,
    redirect_uri: String,
    result: Receiver<CallbackResult>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl CallbackServer {
    /// Bind the requested port, falling back to a system-assigned one when it is taken (`auth._Callback.__init__.Handler._page`).
    ///
    /// Only the port may vary: the address is always `127.0.0.1`, never `localhost`, because a browser may resolve
    /// that to `::1` and the IPv4 listener would then never see the callback (`auth._Callback.__init__.Handler._page`).
    pub fn bind(port: u16, state: String) -> Result<Self, AuthError> {
        let listener = match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => listener,
            Err(_) if port != 0 => TcpListener::bind(("127.0.0.1", 0)).map_err(|err| {
                AuthError::new(format!(
                    "could not listen on 127.0.0.1 for the sign-in callback ({err})"
                ))
            })?,
            Err(err) => {
                return Err(AuthError::new(format!(
                    "could not listen on 127.0.0.1 for the sign-in callback ({err})"
                )))
            }
        };
        let port = listener
            .local_addr()
            .map_err(|err| AuthError::new(format!("could not read the callback's port ({err})")))?
            .port();
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, result) = mpsc::channel();
        let worker_stop = Arc::clone(&stop);
        let worker_state = state.clone();
        let worker = std::thread::spawn(move || serve(listener, worker_state, worker_stop, sender));
        Ok(CallbackServer {
            port,
            redirect_uri: format!("http://127.0.0.1:{port}{CALLBACK_PATH}"),
            result,
            stop,
            worker: Some(worker),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// `http://127.0.0.1:{actual port}/auth/callback`, the value both the authorize URL and the token exchange use.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Wait for a callback with the expected `state`, up to `timeout` (`cb.done.wait(timeout)`).
    pub fn wait(&self, timeout: Duration) -> Result<CallbackResult, AuthError> {
        match self.result.recv_timeout(timeout) {
            Ok(result) => Ok(result),
            Err(RecvTimeoutError::Timeout) => Err(AuthError::new("timed out waiting for the browser sign-in")),
            Err(RecvTimeoutError::Disconnected) => {
                Err(AuthError::new("the sign-in callback server stopped unexpectedly"))
            }
        }
    }
}

impl Drop for CallbackServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Answer loopback connections until the server is stopped. Only a callback whose `state` matches produces a
/// result; every other request is answered and the loop keeps going, which is what lets `/favicon.ico` arrive
/// before the callback without swallowing it (`auth._apply_token_response`).
fn serve(listener: TcpListener, state: String, stop: Arc<AtomicBool>, sender: mpsc::Sender<CallbackResult>) {
    let _ = listener.set_nonblocking(true);
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(result) = handle_connection(stream, &state) {
                    let _ = sender.send(result);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break,
        }
    }
}

/// Read one HTTP/1.x request, decide the page, answer it, and return the callback when the state matched.
fn handle_connection(mut stream: TcpStream, state: &str) -> Option<CallbackResult> {
    let request = read_request(&mut stream)?;
    let first_line = request.lines().next().unwrap_or_default();
    let mut words = first_line.split_whitespace();
    let method = words.next().unwrap_or_default();
    let target = words.next().unwrap_or_default();
    if method != "GET" {
        // Upstream's BaseHTTPRequestHandler only implements do_GET; every other method is not this server's job.
        let _ = stream.write_all(&page(404, "Not Found", "Not found."));
        return None;
    }
    let (path, query) = split_target(target);
    if path != CALLBACK_PATH {
        let _ = stream.write_all(&page(404, "Not Found", "Not found."));
        return None;
    }
    let mut pairs = parse_query(&query);
    let found = |pairs: &Vec<(String, String)>, name: &str| {
        pairs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    if found(&pairs, "state").as_deref() != Some(state) {
        let text = "This sign-in link does not match the pending Freehand sign-in.";
        let _ = stream.write_all(&page(400, "Bad Request", text));
        return None;
    }
    let (status, text) = if found(&pairs, "error").is_some() {
        (400, "ChatGPT was not connected. You can close this window.")
    } else if found(&pairs, "code").is_none() {
        // `login` reads `result["error"]`, so a missing code is rewritten into the same my-outcome key
        // (`auth.login`).
        pairs.push(("error".to_string(), "missing_code".to_string()));
        (400, "The callback did not contain an authorization code.")
    } else {
        (200, "Signed in. You can close this window and return to the terminal.")
    };
    let _ = stream.write_all(&page(status, reason(status), text));
    Some(CallbackResult {
        query: pairs,
        status,
        text: text.to_string(),
    })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        _ => "Not Found",
    }
}

/// The literal page upstream writes (`auth._apply_token_response`); the body text is the only variable part.
fn page(status: u16, reason: &str, text: &str) -> Vec<u8> {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Freehand</title>\
         <body style='font-family:system-ui;padding:3em'><p>{text}</p></body>"
    );
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut response = head.into_bytes();
    response.extend_from_slice(body.as_bytes());
    response
}

/// Read up to the end of the request's headers. A browser may keep the connection open, so the head is what
/// decides when the request is complete.
///
/// A connection that opens but never sends a complete head (a browser preconnect, or a client descheduled under load)
/// is dropped without a response. Answering it with `404 Not found.` used to leave that 404 queued on the socket, so
/// the real callback sent on the same connection read `404` instead of its `200` page — the intermittent
/// `oauth_login` failure under parallel test load.
fn read_request(stream: &mut TcpStream) -> Option<String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut data = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                data.extend_from_slice(&buffer[..count]);
                if data.windows(4).any(|window| window == b"\r\n\r\n") || data.len() > 16 * 1024 {
                    break;
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return None;
            }
            Err(_) => return None,
        }
    }
    if data.is_empty() {
        return None;
    }
    String::from_utf8(data).ok()
}

// ----------------------------------------------------------------------------------------------------------------- //
// Real HTTP and browser
// ----------------------------------------------------------------------------------------------------------------- //

/// The production [`HttpClient`]: `reqwest`'s blocking client on a thread of its own.
///
/// The thread is the point. `login` and `access_token` are synchronous, and the CLI calls them from inside a tokio
/// runtime; a blocking client created there would be dropped on an async thread, which tokio rejects. A short-lived
/// thread has no runtime of its own to conflict with.
pub struct ReqwestAuthHttp;

impl ReqwestAuthHttp {
    pub fn new() -> Self {
        ReqwestAuthHttp
    }
}

impl Default for ReqwestAuthHttp {
    fn default() -> Self {
        ReqwestAuthHttp
    }
}

impl HttpClient for ReqwestAuthHttp {
    fn post_form(&self, url: &str, fields: &[(&str, String)]) -> Result<Value, HttpError> {
        let url = url.to_string();
        let body = form_urlencode(fields);
        request_on_thread(move || {
            let client = blocking_client()?;
            let response = client
                .post(&url)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Accept", "application/json")
                .body(body)
                .send();
            finish(response)
        })
    }

    fn get_json(&self, url: &str, token: Option<&str>) -> Result<Value, HttpError> {
        let url = url.to_string();
        let token = token.map(str::to_string);
        request_on_thread(move || {
            let client = blocking_client()?;
            let mut request = client.get(&url).header("Accept", "application/json");
            if let Some(token) = token {
                request = request.header("Authorization", format!("Bearer {token}"));
            }
            finish(request.send())
        })
    }
}

fn blocking_client() -> Result<reqwest::blocking::Client, HttpError> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|err| HttpError::transport("URLError", err.to_string()))
}

/// Classify a reqwest result and turn a 2xx JSON body into a value (`auth.post_form`/`get_json`).
fn finish(response: Result<reqwest::blocking::Response, reqwest::Error>) -> Result<Value, HttpError> {
    let response = response.map_err(|err| {
        let kind = if err.is_timeout() {
            "TimeoutError"
        } else if err.is_connect() {
            "ConnectionError"
        } else {
            "URLError"
        };
        HttpError::transport(kind, err.to_string())
    })?;
    let status = response.status().as_u16();
    let body = response.text().unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(HttpError::status(status, body));
    }
    if body.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    serde_json::from_str(&body).map_err(|_| HttpError::transport("JSONDecodeError", body))
}

fn request_on_thread<T, F>(work: F) -> T
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    match std::thread::spawn(work).join() {
        Ok(value) => value,
        Err(_) => panic!("the sign-in request thread panicked"),
    }
}

/// `webbrowser.open(url)`: start the platform's handler and ignore whether it was found.
///
/// Upstream ignores the return value too: the URL is printed either way, so a machine with no browser can still
/// finish the sign-in by opening the link elsewhere. Also used by `login copilot`, whose device-code notice opens the
/// verification page unless `--no-browser` was given (`cli.login_copilot`).
pub fn open_url(url: &str) {
    // ShellExecuteW on Windows (via the shared `shell_open`): a URL with `&` in its query string is one argument,
    // never a cmd command line (F12/F76). Unix gets `open`/`xdg-open` without waiting. Both ignore failures: the
    // URL is printed either way.
    let _ = freehand_core::win::shell_open(std::path::Path::new(url));
}

fn print_notify(text: &str) {
    println!("{text}");
}

/// The production HTTP client, shared by `login`, `logout` and `Store::access_token`.
pub static REAL_HTTP: ReqwestAuthHttp = ReqwestAuthHttp;
/// The production clock, shared for the same reason.
pub static SYSTEM_CLOCK: SystemClock = SystemClock;
static SYSTEM_RNG: SystemRng = SystemRng;
static BROWSER_OPENER: fn(&str) = open_url;
static PRINT_NOTIFY: fn(&str) = print_notify;

// ----------------------------------------------------------------------------------------------------------------- //
// login
// ----------------------------------------------------------------------------------------------------------------- //

/// `auth.login(store, ...)` (`auth.login`): the browser sign-in, returning the account record and whether
/// this registration is the account's first.
pub fn login<S: LoginStore + ?Sized>(store: &S, deps: &Deps) -> Result<(Value, bool), AuthError> {
    let host_id = store.host_id()?;
    let existing = if deps.new_account { None } else { store.active()? };
    let reauth = existing
        .as_ref()
        .map(|account| py_truthy(account.get("client_id").unwrap_or(&Value::Null)))
        .unwrap_or(false);
    let client_id = if reauth {
        existing
            .as_ref()
            .and_then(|account| account.get("client_id"))
            .map(py_str)
            .unwrap_or_else(|| DYNAMIC_CLIENT_ID.to_string())
    } else {
        DYNAMIC_CLIENT_ID.to_string()
    };
    let verifier = random_token(deps.rng);
    let state = random_token(deps.rng);
    let nonce = random_token(deps.rng);
    // The listener starts before the browser opens: a browser that answered faster than the server started would
    // otherwise hit a closed port (`auth.login`).
    let callback = CallbackServer::bind(deps.port, state.clone())?;
    let base = auth_base();
    let mut params: Vec<(&str, String)> = vec![
        ("client_id", client_id.clone()),
        ("response_type", "code".to_string()),
        ("redirect_uri", callback.redirect_uri().to_string()),
        ("scope", SCOPE.to_string()),
        ("resource", RESOURCE.to_string()),
        ("state", state.clone()),
        ("nonce", nonce.clone()),
        ("code_challenge", code_challenge(&verifier)),
        ("code_challenge_method", "S256".to_string()),
        ("ext_agent_host_id", host_id.clone()),
    ];
    if reauth {
        if let Some(email) = existing
            .as_ref()
            .and_then(|account| account.get("email"))
            .filter(|email| py_truthy(email))
        {
            params.push(("login_hint", py_str(email)));
        }
    } else {
        // A hint, not a parameter the service requires: it is what names the registration "Freehand".
        params.push(("agent_name_hint", AGENT_NAME.to_string()));
    }
    let url = format!("{base}/api/accounts/authorize?{}", form_urlencode(&params));
    (deps.notify)(&format!(
        "Continue with ChatGPT in your browser. If it does not open, visit:\n{url}"
    ));
    if let Some(open_browser) = deps.open_browser {
        open_browser(&url);
    }
    let result = callback.wait(deps.timeout)?;
    if let Some(error) = result.get("error") {
        return Err(AuthError::new(format!("ChatGPT sign-in was not completed ({error})")));
    }
    let issued = result
        .get("client_id")
        .filter(|issued| !issued.is_empty())
        .map(str::to_string);
    let issued = if reauth {
        if issued.as_ref().is_some_and(|issued| *issued != client_id) {
            return Err(AuthError::new(
                "the callback returned a different client ID than this registration; not saved",
            ));
        }
        client_id
    } else {
        match issued {
            Some(issued) if issued != DYNAMIC_CLIENT_ID => issued,
            _ => {
                return Err(AuthError::new(
                    "registration incomplete: the callback did not contain an issued client ID",
                ))
            }
        }
    };
    let code = result.get("code").unwrap_or_default().to_string();
    let token = match (deps.http).post_form(
        &format!("{base}/api/accounts/oauth/token"),
        &[
            ("grant_type", "authorization_code".to_string()),
            ("client_id", issued.clone()),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", callback.redirect_uri().to_string()),
            ("resource", RESOURCE.to_string()),
        ],
    ) {
        Ok(token) => token,
        Err(err) => match err.status {
            Some(status) => {
                let code = error_code(&err.body).unwrap_or_else(|| "no error code".to_string());
                return Err(AuthError::new(format!(
                    "code exchange failed (HTTP {status}, {code}); run `freehand login` again"
                )));
            }
            // Upstream lets a transport failure escape; the CLI can only print it, so it is wrapped here.
            None => return Err(AuthError::new(format!("token exchange failed ({})", err.kind))),
        },
    };
    let id_token = match token.get("id_token").filter(|token| py_truthy(token)) {
        Some(token) => py_str(token),
        None => return Err(AuthError::new("token response did not contain an ID token")),
    };
    let claims = check_id_token(&id_token, &issued, &nonce, &base, (deps.clock).now())?;
    let subject = py_str(claims.get("sub").unwrap_or(&Value::Null));
    if reauth {
        if let Some(previous) = existing
            .as_ref()
            .and_then(|account| account.get("subject"))
            .filter(|subject| py_truthy(subject))
        {
            if py_str(previous) != subject {
                return Err(AuthError::new(
                    "signed in as a different account; use `freehand login --new-account` to add it",
                ));
            }
        }
    }
    let mut data = store.load()?;
    let mut account = data
        .get("accounts")
        .and_then(|accounts| accounts.get(&subject))
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let first = !account.get("client_id").map(py_truthy).unwrap_or(false);
    if let Some(object) = account.as_object_mut() {
        object.insert("subject".to_string(), Value::String(subject.clone()));
        object.insert("email".to_string(), claims.get("email").cloned().unwrap_or(Value::Null));
        object.insert("issuer".to_string(), claims.get("iss").cloned().unwrap_or(Value::Null));
        object.insert("client_id".to_string(), Value::String(issued));
        object.insert("ext_agent_host_id".to_string(), Value::String(host_id.clone()));
    }
    apply_token_response(&mut account, &token, (deps.clock).now())?;
    let object = data
        .as_object_mut()
        .ok_or_else(|| AuthError::new("auth.json must hold a JSON object"))?;
    match object.get_mut("accounts") {
        Some(Value::Object(accounts)) => {
            accounts.insert(subject.clone(), account.clone());
        }
        Some(_) => return Err(AuthError::new("auth.json:accounts must hold a JSON object")),
        None => {
            let mut accounts = Map::new();
            accounts.insert(subject.clone(), account.clone());
            object.insert("accounts".to_string(), Value::Object(accounts));
        }
    }
    object.insert("active".to_string(), Value::String(subject));
    store.save(&data)?;
    Ok((account, first))
}

/// `_apply_token_response` (`auth._apply_token_response`): replace the access token, expiry, scopes and rotated refresh token
/// together, so the file never holds a mismatched pair.
pub fn apply_token_response(account: &mut Value, token: &Value, now: f64) -> Result<(), AuthError> {
    for field in ["access_token", "refresh_token", "expires_in"] {
        let value = token.get(field).unwrap_or(&Value::Null);
        if !py_truthy(value) {
            return Err(AuthError::new(format!("token response is missing {field}")));
        }
    }
    let access_token = py_str(token.get("access_token").unwrap_or(&Value::Null));
    let refresh_token = py_str(token.get("refresh_token").unwrap_or(&Value::Null));
    let expires_in = py_float(token.get("expires_in").unwrap_or(&Value::Null));
    let token_type = match token.get("token_type").filter(|kind| py_truthy(kind)) {
        Some(kind) => py_str(kind),
        None => "Bearer".to_string(),
    };
    // `str(token.get("scope") or "").split() or acct.get("scopes") or []`: a refresh that returns no scope keeps
    // the scopes the sign-in granted (`auth.Store.access_token`).
    let mut scopes: Vec<Value> = match token.get("scope").filter(|scope| py_truthy(scope)) {
        Some(scope) => py_str(scope)
            .split_whitespace()
            .map(|scope| Value::String(scope.to_string()))
            .collect(),
        None => Vec::new(),
    };
    if scopes.is_empty() {
        if let Some(Value::Array(previous)) = account.get("scopes").filter(|scopes| py_truthy(scopes)) {
            scopes = previous.clone();
        }
    }
    let plan_usage = scopes.iter().any(|scope| scope.as_str() == Some(PLAN_SCOPE));
    let object = account
        .as_object_mut()
        .ok_or_else(|| AuthError::new("auth.json account record must hold a JSON object"))?;
    object.insert("access_token".to_string(), Value::String(access_token));
    object.insert("refresh_token".to_string(), Value::String(refresh_token));
    object.insert("token_type".to_string(), Value::String(token_type));
    object.insert("expires_at".to_string(), number(now + expires_in));
    object.insert("scopes".to_string(), Value::Array(scopes));
    object.insert("plan_usage".to_string(), Value::Bool(plan_usage));
    object.insert("saved_at".to_string(), Value::String(utc_stamp(now)));
    if let Some(id_token) = token.get("id_token").filter(|token| py_truthy(token)) {
        object.insert("id_token".to_string(), id_token.clone());
    }
    Ok(())
}

/// `json!(f64)` that keeps an integral float integral, as Python's `json.dumps(1300.0)` does (`1300.0`).
fn number(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// `_clear_tokens` (`auth._clear_tokens`): only these four keys go; the issued client ID and the host ID survive, which
/// is what lets a later sign-in reuse the registration.
pub fn clear_tokens(account: &mut Value) {
    if let Some(object) = account.as_object_mut() {
        for key in ["access_token", "refresh_token", "id_token", "expires_at"] {
            object.remove(key);
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------- //
// access_token: refresh with the 300-second margin and the double check
// ----------------------------------------------------------------------------------------------------------------- //

/// Why an access token could not be produced.
#[derive(Debug)]
pub enum TokenError {
    /// A temporary problem (`auth.AuthError`): the credential is still there.
    Auth(AuthError),
    /// No usable credential (`auth.NeedLogin`): `freehand login` is the only fix.
    NeedLogin(AuthError),
}

impl std::fmt::Display for TokenError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TokenError::Auth(error) | TokenError::NeedLogin(error) => error.fmt(formatter),
        }
    }
}

impl From<AuthError> for TokenError {
    fn from(error: AuthError) -> Self {
        TokenError::Auth(error)
    }
}

impl TokenError {
    /// The sentence a command prints, without the type distinction.
    pub fn message(&self) -> &str {
        match self {
            TokenError::Auth(error) | TokenError::NeedLogin(error) => error.as_str(),
        }
    }
}

/// `Store.access_token` (`auth.Store.access_token`): a valid access token, refreshed when it is near expiry (or forced).
///
/// The lock and the second `load` are the whole point: refresh tokens rotate, and two processes refreshing at once
/// would invalidate one of them, so a process that finds the token already rotated by another uses that one.
pub fn access_token<S: LoginStore + ?Sized>(
    store: &S,
    http: &dyn HttpClient,
    clock: &dyn Clock,
    force_refresh: bool,
) -> Result<String, TokenError> {
    access_token_from(store, http, clock, force_refresh, None)
}

/// [`access_token`] with the account as a caller already read it (`auth.Store.access_token`'s `acct`).
///
/// The first read is a parameter so the double-check (`auth.Store.access_token`) is observable: a caller that read the
/// account with `Store::active` and then waited for another process can hand that stale copy in, and the function
/// compares it against what the file holds once the lock is taken. The public wrapper reads it itself.
pub fn access_token_from<S: LoginStore + ?Sized>(
    store: &S,
    http: &dyn HttpClient,
    clock: &dyn Clock,
    force_refresh: bool,
    first_read: Option<Value>,
) -> Result<String, TokenError> {
    let account = match first_read {
        Some(account) => account,
        None => match store.active() {
            Ok(Some(account)) => account,
            Ok(None) => return Err(not_signed_in()),
            Err(error) => return Err(TokenError::Auth(error)),
        },
    };
    if !py_truthy(account.get("refresh_token").unwrap_or(&Value::Null)) {
        return Err(not_signed_in());
    }
    if !force_refresh && py_float(account.get("expires_at").unwrap_or(&Value::Null)) - REFRESH_MARGIN_S > clock.now() {
        if let Some(token) = account.get("access_token").filter(|token| py_truthy(token)) {
            return Ok(py_str(token));
        }
    }
    let seen = account.get("access_token").filter(|token| py_truthy(token)).map(py_str);
    let _guard = store.lock(LOCK_TIMEOUT_MS).map_err(TokenError::Auth)?;
    let mut data = store.load().map_err(TokenError::Auth)?;
    let subject = match data.get("active").and_then(Value::as_str) {
        Some(subject) => subject.to_string(),
        None => return Err(not_signed_in()),
    };
    let current = data
        .get("accounts")
        .and_then(|accounts| accounts.get(&subject))
        .filter(|account| account.is_object());
    let current = match current {
        Some(account) if py_truthy(account.get("refresh_token").unwrap_or(&Value::Null)) => account.clone(),
        _ => return Err(not_signed_in()),
    };
    let fresh = py_float(current.get("expires_at").unwrap_or(&Value::Null)) - REFRESH_MARGIN_S > clock.now();
    if fresh {
        let current_token = current.get("access_token").filter(|token| py_truthy(token)).map(py_str);
        // Forced refresh that another process already did: theirs is the valid one, and refreshing again would
        // burn the rotated token.
        if !force_refresh || current_token != seen {
            if let Some(token) = current_token {
                return Ok(token);
            }
        }
    }
    let client_id = py_str(current.get("client_id").unwrap_or(&Value::Null));
    let refresh_token = py_str(current.get("refresh_token").unwrap_or(&Value::Null));
    let token = match http.post_form(
        &format!("{}/api/accounts/oauth/token", auth_base()),
        &[
            ("grant_type", "refresh_token".to_string()),
            ("client_id", client_id),
            ("refresh_token", refresh_token),
            // No scope: refreshing keeps the grant the sign-in made (`auth.Store._locked`).
            ("resource", RESOURCE.to_string()),
        ],
    ) {
        Ok(token) => token,
        Err(error) => match error.status {
            Some(status) => {
                let code = error_code(&error.body);
                match code.as_deref() {
                    Some(code) if TERMINAL_REFRESH_ERRORS.contains(&code) => {
                        if let Some(Value::Object(accounts)) = data.get_mut("accounts") {
                            if let Some(account) = accounts.get_mut(&subject) {
                                clear_tokens(account);
                            }
                        }
                        store.save(&data).map_err(TokenError::Auth)?;
                        return Err(TokenError::NeedLogin(AuthError::new(format!(
                            "the ChatGPT sign-in is no longer valid ({code}); run `freehand login`"
                        ))));
                    }
                    _ => {
                        return Err(TokenError::Auth(AuthError::new(format!(
                            "token refresh failed (HTTP {status}, {})",
                            code.unwrap_or_else(|| "no error code".to_string())
                        ))))
                    }
                }
            }
            None => {
                return Err(TokenError::Auth(AuthError::new(format!(
                    "token refresh failed ({})",
                    error.kind
                ))))
            }
        },
    };
    {
        let Some(Value::Object(accounts)) = data.get_mut("accounts") else {
            return Err(TokenError::Auth(AuthError::new(
                "auth.json:accounts must hold a JSON object",
            )));
        };
        let Some(account) = accounts.get_mut(&subject) else {
            return Err(not_signed_in());
        };
        apply_token_response(account, &token, clock.now()).map_err(TokenError::Auth)?;
        let access = account.get("access_token").map(py_str).unwrap_or_default();
        store.save(&data).map_err(TokenError::Auth)?;
        Ok(access)
    }
}

fn not_signed_in() -> TokenError {
    TokenError::NeedLogin(AuthError::new("not signed in with ChatGPT; run `freehand login`"))
}

// ----------------------------------------------------------------------------------------------------------------- //
// logout: revoke the refresh token, then clear the tokens
// ----------------------------------------------------------------------------------------------------------------- //

/// `auth.logout`: revoke, then clear. Returns whether revocation was confirmed.
///
/// The issued client ID and the host ID survive (that is [`clear_tokens`]'s contract), and the file is saved even
/// when revocation failed — otherwise a credential the service already refused would stay on disk.
pub fn logout<S: LoginStore + ?Sized>(store: &S, http: &dyn HttpClient, clock: &dyn Clock) -> Result<bool, AuthError> {
    let mut data = store.load()?;
    let account = match active_account(&data) {
        Some(account) if py_truthy(account.get("refresh_token").unwrap_or(&Value::Null)) => account,
        _ => return Ok(true),
    };
    let refresh_token = py_str(account.get("refresh_token").unwrap_or(&Value::Null));
    let client_id = py_str(account.get("client_id").unwrap_or(&Value::Null));
    let mut revoked = false;
    for attempt in 0..3 {
        let endpoint = http
            .get_json(&format!("{}/.well-known/openid-configuration", auth_base()), None)
            .ok()
            .and_then(|document| {
                document
                    .get("revocation_endpoint")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
        if let Some(endpoint) = endpoint {
            match http.post_form(
                &endpoint,
                &[
                    ("token", refresh_token.clone()),
                    ("token_type_hint", "refresh_token".to_string()),
                    ("client_id", client_id.clone()),
                ],
            ) {
                Ok(_) => {
                    revoked = true;
                    break;
                }
                Err(error) => {
                    // A 4xx is the service saying "this token is not revocable", which retrying cannot fix; only
                    // 5xx and transport failures are worth the 1/2/3-second waits (`auth.logout`).
                    if let Some(status) = error.status {
                        if status < 500 {
                            break;
                        }
                    }
                }
            }
        }
        clock.sleep(1.0 * (attempt + 1) as f64);
    }
    if let Some(account) = account_mut(&mut data) {
        clear_tokens(account);
    }
    store.save(&data)?;
    Ok(revoked)
}

// ----------------------------------------------------------------------------------------------------------------- //
// tests
// ----------------------------------------------------------------------------------------------------------------- //

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_is_unpadded_and_round_trips() {
        assert_eq!(b64url(b""), "");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(b64url(b"foob"), "Zm9vYg");
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
        for raw in [&b"a"[..], b"ab", b"abc", b"abcd", &[0u8, 255, 128, 1, 2]] {
            assert_eq!(b64url_decode(&b64url(raw)).unwrap(), raw);
        }
    }

    #[test]
    fn the_pkce_challenge_matches_rfc_7636() {
        // RFC 7636 Appendix B: the verifier and the challenge it must produce.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(code_challenge(verifier), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn form_encoding_is_python_quote_plus() {
        let fields = vec![
            ("scope", SCOPE.to_string()),
            ("redirect_uri", "http://127.0.0.1:56082/auth/callback".to_string()),
            ("resource", RESOURCE.to_string()),
            ("ext_agent_host_id", "urn:uuid:x".to_string()),
        ];
        assert_eq!(
            form_urlencode(&fields),
            "scope=openid+profile+email+offline_access+resource.invoke+chatgpt.tokens.use.direct&\
             redirect_uri=http%3A%2F%2F127.0.0.1%3A56082%2Fauth%2Fcallback&\
             resource=https%3A%2F%2Fapi.openai.com%2Fv1&ext_agent_host_id=urn%3Auuid%3Ax"
        );
        assert_eq!(quote_plus("a~b_c.d-e"), "a~b_c.d-e");
        assert_eq!(quote_plus("\u{4e2d}"), "%E4%B8%AD");
    }

    #[test]
    fn query_parsing_drops_blank_values_and_keeps_the_first() {
        let pairs = parse_query("code=abc&state=x&code=second&empty=&flag");
        assert_eq!(
            pairs,
            vec![
                ("code".to_string(), "abc".to_string()),
                ("state".to_string(), "x".to_string())
            ]
        );
        assert_eq!(percent_decode("a%20b+c"), "a b c");
        assert_eq!(
            split_target("/auth/callback?x=1#frag"),
            ("/auth/callback".to_string(), "x=1".to_string())
        );
    }

    #[test]
    fn error_code_skips_falsy_codes_like_python() {
        // The seven bodies the porting spec measured (docs/06-impl-session.md §3.7).
        assert_eq!(
            error_code(r#"{"error":{"code":"c","type":"t"}}"#),
            Some("c".to_string())
        );
        assert_eq!(
            error_code(r#"{"error":{"code":"","type":"t1"}}"#),
            Some("t1".to_string())
        );
        assert_eq!(error_code(r#"{"error":{"code":0}}"#), None);
        assert_eq!(error_code(r#"{"error":"estr"}"#), Some("estr".to_string()));
        assert_eq!(error_code(r#"{"code":"top"}"#), Some("top".to_string()));
        assert_eq!(error_code("notjson"), None);
        assert_eq!(error_code("[]"), None);
        assert_eq!(error_code(r#"{"error":""}"#), Some(String::new()));
    }

    #[test]
    fn utc_stamp_formats_saved_at_like_strftime() {
        assert_eq!(utc_stamp(0.0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_stamp(1000.0), "1970-01-01T00:16:40Z");
        assert_eq!(utc_stamp(1_767_225_600.0), "2026-01-01T00:00:00Z");
        assert_eq!(utc_stamp(1_767_225_600.9), "2026-01-01T00:00:00Z");
    }

    #[test]
    fn the_id_token_checks_are_the_five_upstream_ones() {
        let claims = serde_json::json!({
            "iss": "https://auth.openai.com", "aud": "issued-client", "exp": 2000.0,
            "nonce": "nonce", "sub": "sub-1", "email": "a@example.com"
        });
        let token = format!(
            "header.{}.signature",
            b64url(serde_json::to_string(&claims).unwrap().as_bytes())
        );
        let base = "https://auth.openai.com";
        assert!(check_id_token(&token, "issued-client", "nonce", base, 1000.0).is_ok());

        let wrong = |key: &str, value: Value| {
            let mut altered = claims.clone();
            altered[key] = value;
            let token = format!(
                "header.{}.signature",
                b64url(serde_json::to_string(&altered).unwrap().as_bytes())
            );
            check_id_token(&token, "issued-client", "nonce", base, 1000.0).unwrap_err()
        };
        assert_eq!(
            wrong("iss", serde_json::json!("https://other")).to_string(),
            "ID token issuer does not match"
        );
        assert_eq!(
            wrong("aud", serde_json::json!("other-client")).to_string(),
            "ID token audience does not match the issued client ID"
        );
        assert_eq!(
            wrong("exp", serde_json::json!(939.0)).to_string(),
            "ID token has expired"
        );
        assert_eq!(
            wrong("nonce", serde_json::json!("other")).to_string(),
            "ID token nonce does not match this sign-in"
        );
        assert_eq!(
            wrong("sub", serde_json::json!("")).to_string(),
            "ID token has no subject"
        );
        // The 60-second allowance: 941 is still accepted at 1000.
        let mut near = claims.clone();
        near["exp"] = serde_json::json!(941.0);
        let token = format!(
            "header.{}.signature",
            b64url(serde_json::to_string(&near).unwrap().as_bytes())
        );
        assert!(check_id_token(&token, "issued-client", "nonce", base, 1000.0).is_ok());
    }

    #[test]
    fn a_connection_that_stalls_before_its_request_is_dropped_without_a_404() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(address).unwrap();
        let (server, _) = listener.accept().unwrap();
        let worker = std::thread::spawn(move || handle_connection(server, "state"));
        // Wait past the 2 s request-head timeout. Under parallel test load the client can be descheduled between
        // `connect` and `write_all`; the server must drop that quiet socket instead of writing `404 Not found.`.
        std::thread::sleep(Duration::from_millis(2_300));
        let mut response = String::new();
        let _ = client.read_to_string(&mut response);
        assert!(worker.join().unwrap().is_none(), "a quiet socket is not a callback");
        assert!(
            !response.contains("404"),
            "a stalled connection received a premature response: {response:?}"
        );
    }
}

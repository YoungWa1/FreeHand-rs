//! Injected seams (HTTP, clock, RNG, browser) and their production implementations for the sign-in flow.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::helpers::{b64url, fill_random, form_urlencode};
use super::policy;
use super::{DEFAULT_PORT, LOGIN_TIMEOUT_S};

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
        for _ in 0..3 {
            if fill_random(&mut bytes) {
                return bytes;
            }
        }
        // Upstream `secrets.token_urlsafe` raises when the OS entropy source fails; a time/pid-seeded fallback
        // would silently weaken the PKCE verifier, state and nonce. Fail loudly instead (R7-19).
        panic!("the operating system's random source is unavailable; cannot generate a sign-in secret");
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
    // Same TLS 1.2+ policy and root store as the model transport (R7-12): the built-in webpki roots plus
    // system/`SSL_CERT_FILE`/`SSL_CERT_DIR` extras from `ws_tls`.
    let builder = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        // 0.2.2.3: like the model transport, never follow redirects with a token-bearing form body.
        .redirect(reqwest::redirect::Policy::none())
        .min_tls_version(reqwest::tls::Version::TLS_1_2);
    let builder = crate::ws_tls::with_blocking_reqwest_roots(builder)
        .map_err(|err| HttpError::transport("URLError", err.to_string()))?;
    builder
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
    // 0.2.2.3: only http(s) URLs are handed to the OS launcher; a `file:`/custom-scheme URL from an untrusted
    // source (e.g. a bridge notification) must not start a local handler.
    if !policy::openable_url(url) {
        return;
    }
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

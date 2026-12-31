//! `mcp_oauth`: OAuth for MCP servers reached over HTTP (0.2.0).
//!
//! Ported from `mcp_oauth.py`, which `cli.cmd_mcp` names in its `login` and `logout` actions. A server that wants
//! OAuth answers 401 with `WWW-Authenticate: Bearer resource_metadata="..."`; `freehand mcp login NAME` follows the
//! MCP authorization spec: find the server's authorization server (RFC 9728, then RFC 8414), register a public client
//! there (RFC 7591) unless `config.json` gives a `client_id`, send the person's browser through the authorization
//! code flow with PKCE (RFC 7636) and a loopback redirect, and keep the tokens in `$FREEHAND_HOME/mcp-oauth.json`.
//!
//! ```json
//! "docs": {"url": "https://example.com/mcp",
//!          "oauth": {"client_id": "...", "client_secret": "${SECRET}", "scope": "mcp"}}
//! ```
//!
//! `oauth` is optional: it is only for a server that does not allow registering a client. A server with an
//! `Authorization` header of its own in `config.json` never uses this.
//!
//! # Scope of the port
//!
//! The token store, discovery, sign-in and renewal are all here and reachable through `freehand mcp login`/`logout`
//! and the `(signed in)` tag of `freehand mcp` (`cli.cmd_mcp`). Attaching the token to each MCP message and retrying
//! a 401 (`mcp.Http.send`/`_post`) belongs to the MCP transport, which lives in `freehand-workbench`'s engine
//! (`crates/freehand-workbench/src/mcp`), so it is that crate's half of this upstream change (`docs/18`).

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use freehand_providers::oauth::{self as pkce, random_token, SystemRng};

mod discover;
pub use discover::*;

/// `mcp_oauth.STORE`: the token file under Freehand's home, written mode 0600.
pub const STORE: &str = "mcp-oauth.json";
/// `mcp_oauth.SKEW_S`: renew a token this long before it expires.
pub const SKEW_S: f64 = 60.0;
/// `mcp_oauth.CLIENT_NAME`: the name a dynamically registered client gives itself.
const CLIENT_NAME: &str = "freehand";
/// `mcp_oauth._fetch`'s default: how long a discovery, registration or token request may take.
const FETCH_TIMEOUT_S: f64 = 30.0;
/// `mcp_oauth.OAuthError`: what went wrong signing in or renewing a token, in words for whoever ran the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthError(String);

impl OAuthError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    /// The sentence, which is what `cli.cmd_mcp` prints as `{server}: {message}`.
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for OAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for OAuthError {}

// ----------------------------------------------------------------------------------------------------------------------
// The token file

/// `mcp_oauth.store_path`: `$FREEHAND_HOME/mcp-oauth.json`.
pub fn store_path(home: &Path) -> PathBuf {
    home.join(STORE)
}

/// `mcp_oauth._load`: the saved sign-ins, or `{}` when the file is missing or unreadable.
fn load(home: &Path) -> Map<String, Value> {
    freehand_core::fsutil::read_text(store_path(home))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// `mcp_oauth._save`: the whole file, atomically, mode 0600 — it holds bearer tokens.
fn save(home: &Path, data: &Map<String, Value>) {
    let path = store_path(home);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let text = format!("{}\n", indent_one(&Value::Object(data.clone())));
    let _ = freehand_core::fsutil::write_atomic_unique(&path, text.as_bytes());
    crate::auth::restrict(&path, false);
}

/// `mcp_oauth._locked`: one process at a time renews or signs in — a rotating refresh token can be used once, and two
/// calls that both find no sign-in should open the browser once. The second finds what the first saved.
struct Held {
    _guard: Option<freehand_core::lock::Guard>,
}

thread_local! {
    /// `_held = threading.local()` + `depth`: this thread already holds the lock, and a second descriptor would wait
    /// for itself.
    static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn with_lock<T>(home: &Path, work: impl FnOnce() -> T) -> T {
    if DEPTH.with(|depth| depth.get()) > 0 {
        return work();
    }
    let path = home.join("mcp-oauth.lock");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // The store is small and the critical section is a JSON read/write, so a short bounded wait is plenty; a
    // sign-in holds it for as long as the browser takes, which is why the wait is generous rather than infinite.
    let guard = freehand_core::lock::acquire_path(&path, 300_000).ok();
    let held = Held { _guard: guard };
    DEPTH.with(|depth| depth.set(1));
    let out = work();
    DEPTH.with(|depth| depth.set(0));
    drop(held);
    out
}

/// `mcp_oauth._valid_for`: a missing expiry is treated as valid until the server says otherwise.
fn valid_for(saved: &Value, seconds: f64) -> bool {
    match saved.get("expires_at") {
        Some(Value::Number(number)) => number.as_f64().map(|at| at > now() + seconds).unwrap_or(true),
        _ => true,
    }
}

/// `time.time()`.
fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// `mcp_oauth.entry`: the saved sign-in for this server; none if it was made for another URL (the server changed).
pub fn entry(home: &Path, name: &str, url: &str) -> Option<Map<String, Value>> {
    let data = load(home);
    let saved = data.get(name)?.as_object()?;
    if saved.get("url").and_then(Value::as_str) != Some(url) {
        return None;
    }
    let token = saved.get("access_token").and_then(Value::as_str)?;
    if token.is_empty() {
        return None;
    }
    Some(saved.clone())
}

/// `mcp_oauth.forget`: drop this server's sign-in; `false` when there was none.
pub fn forget(home: &Path, name: &str) -> bool {
    with_lock(home, || {
        let mut data = load(home);
        if !data.contains_key(name) {
            return false;
        }
        data.remove(name);
        save(home, &data);
        true
    })
}

// ----------------------------------------------------------------------------------------------------------------------
// http

/// `mcp_oauth._validate_url`: OAuth URLs are https, except a loopback http address (the local callback, and the
/// tests' own server). Anything with whitespace, a control character, a backslash, a fragment, user information or
/// port 0 is refused before a request is made.
pub fn validate_url(url: &str) -> Result<(), OAuthError> {
    if url.is_empty()
        || url
            .chars()
            .any(|ch| ch <= ' ' || ch == '\u{7f}' || ch == '\\' || ch == '#')
    {
        return Err(OAuthError::new("invalid OAuth URL"));
    }
    let parts = split_url(url).ok_or_else(|| OAuthError::new("invalid OAuth host or port"))?;
    if parts.host.is_empty() || parts.userinfo.is_some() || parts.port == 0 {
        return Err(OAuthError::new(
            "OAuth URLs require a host without user information and a valid port",
        ));
    }
    if parts.scheme == "http" && is_loopback_authority(&parts.authority) {
        return Ok(());
    }
    if parts.scheme != "https" {
        return Err(OAuthError::new("OAuth requires HTTPS except on 127.0.0.1 or [::1]"));
    }
    Ok(())
}

/// What `urlsplit` splits an address into, as far as OAuth needs it.
struct UrlParts {
    scheme: String,
    /// `host:port` as written, which is what the loopback test matches.
    authority: String,
    host: String,
    port: u16,
    userinfo: Option<String>,
    path: String,
}

fn split_url(url: &str) -> Option<UrlParts> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let (authority, path) = match rest.find(['/', '?']) {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    let path = path.split(['?', '#']).next().unwrap_or("").to_string();
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((user, rest)) => (Some(user.to_string()), rest),
        None => (None, authority),
    };
    // `[::1]:8080` keeps its brackets; anything else splits at the last colon.
    let (host, port_text) = if let Some(close) = hostport.rfind(']') {
        let host = hostport[..=close].to_string();
        let port = hostport[close + 1..].strip_prefix(':').unwrap_or("").to_string();
        (host, port)
    } else {
        match hostport.rsplit_once(':') {
            Some((host, port)) => (host.to_string(), port.to_string()),
            None => (hostport.to_string(), String::new()),
        }
    };
    let port = if port_text.is_empty() {
        match scheme.as_str() {
            "https" => 443,
            "http" => 80,
            _ => 0,
        }
    } else {
        port_text.parse::<u16>().ok()?
    };
    Some(UrlParts {
        scheme,
        authority: authority.to_string(),
        host,
        port,
        userinfo,
        path,
    })
}

/// `re.fullmatch(r"(?:127\.0\.0\.1|\[::1\])(?::[0-9]+)?", netloc)`.
fn is_loopback_authority(authority: &str) -> bool {
    // A bracketed IPv6 host keeps its colons; only the port after `]` is split off.
    let (host, port) = match authority.rfind(']') {
        Some(close) => (&authority[..=close], authority[close + 1..].strip_prefix(':')),
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    if host != "127.0.0.1" && host != "[::1]" {
        return false;
    }
    match port {
        None => true,
        Some(port) => !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()),
    }
}

/// One HTTP answer: the status, the headers it carried and the JSON body, if the body was JSON.
pub struct Fetched {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Value>,
}

/// `mcp_oauth._fetch`: an HTTP error status is returned, not raised. Redirects are not followed: an OAuth endpoint
/// that redirects is refused rather than allowed to move the request to an address nobody validated.
fn fetch(
    url: &str,
    form: Option<&[(&str, String)]>,
    js: Option<&Value>,
    headers: &[(&str, &str)],
    timeout_s: f64,
) -> Result<Fetched, OAuthError> {
    validate_url(url)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs_f64(timeout_s.max(0.1)))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| OAuthError::new(format!("could not reach {url} ({error})")))?;
    let mut request = client
        .request(
            if form.is_some() || js.is_some() {
                reqwest::Method::POST
            } else {
                reqwest::Method::GET
            },
            url,
        )
        .header("Accept", "application/json")
        .header("User-Agent", format!("freehand/{}", freehand_core::PRODUCT_VERSION));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if let Some(fields) = form {
        request = request
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(pkce::form_urlencode(fields));
    } else if let Some(body) = js {
        request = request
            .header("Content-Type", "application/json")
            .body(body.to_string());
    }
    let response = request
        .send()
        .map_err(|error| OAuthError::new(format!("could not reach {url} ({error})")))?;
    let status = response.status().as_u16();
    let mut collected = BTreeMap::new();
    for (name, value) in response.headers() {
        let value = value.to_str().unwrap_or("").to_string();
        collected.insert(name.as_str().to_ascii_lowercase(), value);
    }
    let text = response
        .text()
        .map_err(|error| OAuthError::new(format!("could not reach {url} ({error})")))?;
    Ok(Fetched {
        status,
        headers: collected,
        body: serde_json::from_str(&text).ok(),
    })
}

/// `mcp_oauth._problem`: `{what} answered HTTP {status}` plus the `error`/`error_description` the body carries.
fn problem(what: &str, status: u16, body: Option<&Value>) -> OAuthError {
    let mut detail = String::new();
    if let Some(object) = body.and_then(Value::as_object) {
        let parts: Vec<String> = ["error", "error_description"]
            .iter()
            .filter_map(|key| object.get(*key).filter(|value| truthy(value)).map(py_str))
            .collect();
        if !parts.is_empty() {
            detail = format!(": {}", parts.join(" - "));
        }
    }
    OAuthError::new(format!("{what} answered HTTP {status}{detail}"))
}

// ----------------------------------------------------------------------------------------------------------------------
// sign in

/// `mcp_oauth.expand`: `${NAME}` from the environment; a name that is not set becomes nothing.
pub fn expand(value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..end];
        let valid = !name.is_empty()
            && !name.starts_with(|ch: char| ch.is_ascii_digit())
            && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        if valid {
            out.push_str(&std::env::var(name).unwrap_or_default());
        } else {
            // Not a variable name: the pattern does not match, so the text stays as it was.
            out.push_str(&rest[start..start + 2 + end + 1]);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// How one `freehand mcp login` was run: what a caller may vary, and what the tests inject.
pub struct LoginOptions<'a> {
    /// `--no-browser`: print the link instead of opening a browser.
    pub open_browser: bool,
    /// `--port`: the local port for the browser to come back to; `0` takes any free one.
    pub port: u16,
    /// `--timeout`: seconds to wait for the sign-in.
    pub timeout: f64,
    /// Where the link and the progress lines go (`print` by default).
    pub say: &'a dyn Fn(&str),
    /// The `WWW-Authenticate` the server already sent; without it one is asked for.
    pub header: Option<&'a str>,
}

/// What one sign-in saved, without the tokens: `mcp_oauth.login`'s answer.
#[derive(Debug, Clone, PartialEq)]
pub struct SignedIn {
    pub url: String,
    pub scope: String,
    pub expires_at: Option<f64>,
    pub refreshable: bool,
}

/// `mcp_oauth.login`: sign in to the server called *name* and save the tokens.
pub fn login(home: &Path, name: &str, spec: &Value, options: &LoginOptions) -> Result<SignedIn, OAuthError> {
    let url = spec
        .get("url")
        .map(py_str)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| OAuthError::new("this server has no url to sign in to"))?;
    let conf = spec
        .get("oauth")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let challenge_header = match options.header {
        Some(header) => header.to_string(),
        None => challenge(&url)?,
    };
    let found = discover(&url, &challenge_header)?;
    let scope = conf
        .get("scope")
        .map(py_str)
        .filter(|scope| !scope.is_empty())
        .unwrap_or_else(|| found.scope.clone());
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, options.port))).map_err(|error| {
        OAuthError::new(format!(
            "could not listen on 127.0.0.1:{} for the sign-in ({error})",
            options.port
        ))
    })?;
    let port = listener
        .local_addr()
        .map_err(|error| OAuthError::new(error.to_string()))?
        .port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let mut client_id = conf.get("client_id").map(py_str).unwrap_or_default();
    let mut secret = expand(&conf.get("client_secret").map(py_str).unwrap_or_default());
    if client_id.is_empty() {
        let Some(registration) = found.registration_endpoint.clone() else {
            return Err(OAuthError::new(format!(
                "the server does not allow registering a client; put a client_id under \"oauth\" for {name} in config.json"
            )));
        };
        let mut body = Map::new();
        body.insert("client_name".into(), Value::String(CLIENT_NAME.into()));
        body.insert("redirect_uris".into(), serde_json::json!([redirect]));
        body.insert(
            "grant_types".into(),
            serde_json::json!(["authorization_code", "refresh_token"]),
        );
        body.insert("response_types".into(), serde_json::json!(["code"]));
        body.insert("token_endpoint_auth_method".into(), Value::String("none".into()));
        if !scope.is_empty() {
            body.insert("scope".into(), Value::String(scope.clone()));
        }
        let answer = fetch(&registration, None, Some(&Value::Object(body)), &[], FETCH_TIMEOUT_S)?;
        let registered = answer.body.as_ref().and_then(Value::as_object);
        let id = registered
            .and_then(|object| object.get("client_id"))
            .map(py_str)
            .unwrap_or_default();
        if answer.status >= 300 || id.is_empty() {
            return Err(problem("the client registration", answer.status, answer.body.as_ref()));
        }
        client_id = id;
        secret = registered
            .and_then(|object| object.get("client_secret"))
            .map(py_str)
            .unwrap_or_default();
    }
    let verifier = random_token(&SystemRng);
    let state = random_token(&SystemRng);
    let mut query_fields: Vec<(&str, String)> = vec![
        ("response_type", "code".to_string()),
        ("client_id", client_id.clone()),
        ("redirect_uri", redirect.clone()),
        ("state", state.clone()),
        ("code_challenge", pkce::code_challenge(&verifier)),
        ("code_challenge_method", "S256".to_string()),
        ("resource", url.clone()),
    ];
    if !scope.is_empty() {
        query_fields.push(("scope", scope.clone()));
    }
    let separator = if found.authorization_endpoint.contains('?') {
        '&'
    } else {
        '?'
    };
    let link = format!(
        "{}{separator}{}",
        found.authorization_endpoint,
        pkce::form_urlencode(&query_fields)
    );
    (options.say)(&format!(
        "Sign in to {name} in your browser. If it does not open, visit:\n{link}"
    ));
    if options.open_browser {
        pkce::open_url(&link);
    }
    let result = wait_for_callback(listener, options.timeout, &state);
    let Some(result) = result else {
        return Err(OAuthError::new(format!(
            "no sign-in came back within {} seconds",
            options.timeout
        )));
    };
    if result.get("state").map(String::as_str) != Some(state.as_str()) {
        return Err(OAuthError::new("the sign-in came back with the wrong state; try again"));
    }
    if let Some(error) = result.get("error") {
        let description = result.get("error_description").cloned().unwrap_or_default();
        let why = format!("{error} {description}").trim().to_string();
        return Err(OAuthError::new(format!("the server refused the sign-in: {why}")));
    }
    let code = result.get("code").cloned().unwrap_or_default();
    let mut form: Vec<(&str, String)> = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code),
        ("redirect_uri", redirect.clone()),
        ("client_id", client_id.clone()),
        ("code_verifier", verifier.clone()),
        ("resource", url.clone()),
    ];
    if !secret.is_empty() {
        form.push(("client_secret", secret.clone()));
    }
    let answer = fetch(&found.token_endpoint, Some(&form), None, &[], FETCH_TIMEOUT_S)?;
    let token = answer.body.as_ref().and_then(Value::as_object);
    let access = token
        .and_then(|object| object.get("access_token"))
        .map(py_str)
        .unwrap_or_default();
    if answer.status >= 300 || access.is_empty() {
        return Err(problem("the token endpoint", answer.status, answer.body.as_ref()));
    }
    let token = token.cloned().unwrap_or_default();
    let mut saved = Map::new();
    saved.insert("url".into(), Value::String(url.clone()));
    saved.insert("client_id".into(), Value::String(client_id));
    saved.insert("token_endpoint".into(), Value::String(found.token_endpoint.clone()));
    saved.insert("scope".into(), Value::String(scope.clone()));
    // A secret the person's config names stays there (${NAME} is expanded at each use); one the registration handed
    // out has to be kept.
    if !secret.is_empty() && !conf.get("client_secret").is_some_and(truthy) {
        saved.insert("client_secret".into(), Value::String(secret));
    }
    saved.extend(tokens(&token, &Map::new()));
    with_lock(home, || {
        let mut data = load(home);
        data.insert(name.to_string(), Value::Object(saved.clone()));
        save(home, &data);
    });
    Ok(SignedIn {
        url,
        scope,
        expires_at: saved.get("expires_at").and_then(Value::as_f64),
        refreshable: saved
            .get("refresh_token")
            .and_then(Value::as_str)
            .is_some_and(|token| !token.is_empty()),
    })
}

/// `mcp_oauth._tokens`: the token fields to keep from a token response; a refresh that returns no new refresh token
/// keeps the old one.
fn tokens(token: &Map<String, Value>, old: &Map<String, Value>) -> Map<String, Value> {
    let access = text_or_empty(token.get("access_token"));
    let refresh = Some(text_or_empty(token.get("refresh_token")))
        .filter(|value| !value.is_empty())
        .or_else(|| Some(text_or_empty(old.get("refresh_token"))).filter(|value| !value.is_empty()));
    let expires = token.get("expires_in").and_then(Value::as_f64);
    let mut out = Map::new();
    out.insert("access_token".into(), Value::String(access));
    out.insert(
        "refresh_token".into(),
        match refresh {
            Some(value) => Value::String(value),
            None => Value::Null,
        },
    );
    out.insert(
        "expires_at".into(),
        match expires {
            Some(seconds) => json_f64(now() + seconds),
            None => Value::Null,
        },
    );
    out
}

/// `mcp_oauth._Callback`: wait for the browser's `GET /callback?code=...&state=...`, answer it with one line, and
/// return the query. A request whose `state` is missing or differs from *state* is answered `400` and ignored: any
/// other local process (or a stray browser request) must not be able to end or abort the sign-in in progress; the
/// wait continues until the matching callback arrives or *timeout* seconds pass. `None` on timeout.
fn wait_for_callback(listener: TcpListener, timeout: f64, state: &str) -> Option<BTreeMap<String, String>> {
    let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        // `httpd.timeout = 0.5`: a short poll keeps the loop responsive to the deadline.
        listener.set_nonblocking(true).ok()?;
        let accepted = match listener.accept() {
            Ok((stream, _)) => Some(stream),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => None,
            Err(_) => return None,
        };
        let Some(stream) = accepted else {
            std::thread::sleep(Duration::from_millis(20).min(remaining));
            continue;
        };
        let answer = answer_callback(stream, state);
        if let Some(query) = answer {
            return Some(query);
        }
    }
}

/// One request on the callback socket: `/callback` with `code` or `error` and the sign-in's `state` is the sign-in's
/// answer (an OAuth error callback carries the same `state`); anything else is answered and ignored
/// (`_Callback.do_GET` sets `server.result` only for the matching callback). A callback with another or no state is
/// told `400 Bad Request`.
fn answer_callback(stream: TcpStream, expected_state: &str) -> Option<BTreeMap<String, String>> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return None;
    }
    // Consume the headers so the client is not reset before it reads the answer.
    let mut header = String::new();
    loop {
        header.clear();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
            break;
        }
    }
    let target = line.split_whitespace().nth(1).unwrap_or("").to_string();
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, query),
        None => (target.as_str(), ""),
    };
    let parsed: BTreeMap<String, String> = pkce::parse_query(query)
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .collect();
    let callback = path == "/callback" && (parsed.contains_key("code") || parsed.contains_key("error"));
    let matched = parsed.get("state").map(String::as_str) == Some(expected_state);
    let finished = b"Freehand: sign-in finished. You can close this tab.";
    let rejected = b"Freehand: this sign-in callback did not match the sign-in in progress. You can close this tab.";
    let (status, body): (&str, &[u8]) = if callback && !matched {
        ("400 Bad Request", rejected.as_slice())
    } else {
        ("200 OK", finished.as_slice())
    };
    let mut stream = stream;
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(body);
    let _ = stream.flush();
    // 0.2.2.5: send a graceful FIN before the socket is dropped so a Windows client reading the answer gets EOF
    // instead of an occasional connection reset (the reset made the callback test flaky under load).
    let _ = stream.shutdown(std::net::Shutdown::Write);
    if callback && matched {
        return Some(parsed);
    }
    None
}

// ----------------------------------------------------------------------------------------------------------------------
// using the token

/// `mcp_oauth.refresh`: trade the refresh token for a new access token and save it. `None` when there is nothing to
/// refresh with or the server refuses (the person must sign in again).
///
/// The read-refresh-write cycle holds the sign-in lock: a rotating refresh token can be used once, and two
/// concurrent refreshes would otherwise both read the old token and the second would overwrite the first one's new
/// token. `access_token`/`renew` already hold the lock when they call this; `with_lock` re-enters without re-locking.
pub fn refresh(home: &Path, name: &str, url: &str, spec: Option<&Value>) -> Option<String> {
    with_lock(home, || refresh_locked(home, name, url, spec))
}

fn refresh_locked(home: &Path, name: &str, url: &str, spec: Option<&Value>) -> Option<String> {
    let data = load(home);
    let saved = data.get(name)?.as_object()?.clone();
    if saved.get("url").and_then(Value::as_str) != Some(url) {
        return None;
    }
    let refresh_token = saved.get("refresh_token").and_then(Value::as_str)?;
    if refresh_token.is_empty() {
        return None;
    }
    let conf = spec
        .and_then(|spec| spec.get("oauth"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let from_config = expand(&conf.get("client_secret").map(py_str).unwrap_or_default());
    let secret = if from_config.is_empty() {
        saved.get("client_secret").map(py_str).unwrap_or_default()
    } else {
        from_config
    };
    let mut form: Vec<(&str, String)> = vec![
        ("grant_type", "refresh_token".to_string()),
        ("refresh_token", refresh_token.to_string()),
        ("client_id", saved.get("client_id").map(py_str).unwrap_or_default()),
        ("resource", url.to_string()),
    ];
    if !secret.is_empty() {
        form.push(("client_secret", secret));
    }
    let endpoint = saved.get("token_endpoint").map(py_str).unwrap_or_default();
    let answer = fetch(&endpoint, Some(&form), None, &[], FETCH_TIMEOUT_S).ok()?;
    let token = answer
        .body
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let access = token.get("access_token").map(py_str).unwrap_or_default();
    if answer.status >= 300 || access.is_empty() {
        return None;
    }
    let mut updated = saved.clone();
    updated.extend(tokens(&token, &saved));
    let mut data = load(home);
    data.insert(name.to_string(), Value::Object(updated));
    save(home, &data);
    Some(data[name].get("access_token").map(py_str).unwrap_or_default())
}

/// `mcp_oauth.access_token`: a bearer token for this server that should still work, renewed first if it is about to
/// expire.
///
/// The caller upstream is `mcp.Http._post`, which lives in `freehand-workbench`'s MCP transport rather than in the
/// CLI, so nothing in this crate reaches it yet; it is here, tested, so that half has one counterpart to call.
#[allow(dead_code)]
pub fn access_token(home: &Path, name: &str, url: &str, spec: Option<&Value>) -> Option<String> {
    let saved = entry(home, name, url)?;
    let saved = Value::Object(saved);
    if valid_for(&saved, SKEW_S) {
        return saved.get("access_token").map(py_str);
    }
    with_lock(home, || {
        // Another call may have renewed it while this one waited.
        let saved = entry(home, name, url)?;
        let saved = Value::Object(saved);
        if !valid_for(&saved, SKEW_S) {
            if let Some(token) = refresh(home, name, url, spec) {
                return Some(token);
            }
            // A failed refresh may have taken the rest of the token's lifetime.
            if !valid_for(&saved, 0.0) {
                return None;
            }
        }
        saved.get("access_token").map(py_str)
    })
}

/// `mcp_oauth.renew`: a token to try again with after the server answered 401 to *stale* (`None`: no token was
/// sent). Another call's new token if there is one, else a renewed one, else, when allowed, a new sign-in.
///
/// Like [`access_token`] this is `mcp.Http.send`'s helper, whose caller is the MCP transport in
/// `freehand-workbench` (`docs/18`).
#[allow(dead_code)]
pub fn renew(
    home: &Path,
    name: &str,
    url: &str,
    spec: &Value,
    stale: Option<&str>,
    header: &str,
    say: &dyn Fn(&str),
    signin: bool,
) -> Result<Option<String>, OAuthError> {
    with_lock(home, || {
        if let Some(saved) = entry(home, name, url) {
            let current = saved.get("access_token").map(py_str).unwrap_or_default();
            if Some(current.as_str()) != stale && valid_for(&Value::Object(saved), 0.0) {
                return Ok(Some(current));
            }
        }
        if let Some(token) = refresh(home, name, url, Some(spec)) {
            return Ok(Some(token));
        }
        if !signin {
            return Ok(None);
        }
        login(
            home,
            name,
            spec,
            &LoginOptions {
                open_browser: true,
                port: 0,
                timeout: 300.0,
                say,
                header: Some(header),
            },
        )?;
        Ok(entry(home, name, url).map(|saved| saved.get("access_token").map(py_str).unwrap_or_default()))
    })
}

// ----------------------------------------------------------------------------------------------------------------------
// small helpers

fn truthy(value: &Value) -> bool {
    freehand_core::py::truthy(value)
}

/// `str(value or "")`: a missing, null or otherwise falsy field becomes nothing rather than Python's `"None"`.
fn text_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(value) if truthy(value) => py_str(value),
        _ => String::new(),
    }
}

fn py_str(value: &Value) -> String {
    freehand_core::py::py_str(value)
}

/// A JSON float, so `expires_at` is a number a later read finds. `json!` keeps the `f64` as it is.
fn json_f64(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// `json.dumps(data, indent=1)`: one space per level, keys in insertion order, as every state file is written.
pub fn indent_one(value: &Value) -> String {
    let text = freehand_agent::transcript::py_dumps_indent(value);
    text.strip_suffix('\n').unwrap_or(&text).to_string()
}

#[cfg(test)]
mod tests;

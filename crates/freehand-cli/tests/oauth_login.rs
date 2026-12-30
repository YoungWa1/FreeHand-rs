//! The ChatGPT browser sign-in, end to end against a fake authorization service and a fake browser.
//!
//! Every test in this file runs offline: HTTP is [`FakeHttp`] (no socket leaves the process), the browser is a
//! closure that calls the loopback listener directly over `127.0.0.1`, and the clock and RNG are fixed so the
//! `auth.json` bytes, the authorize URL and the refreshes are all reproducible. The listener itself is real — a
//! `TcpListener` on `127.0.0.1` — because that is the part a fake cannot prove.
//!
//! Field-for-field expectations come from `runtime/auth.py` (login 325-387, access_token 194-225, logout 390-413)
//! and the measured values in `docs/06-impl-session.md` §3 and Appendix A.7.

#[path = "../src/auth.rs"]
mod auth;

// `auth.rs` names the service presets and the Copilot bridge as `crate::…`; the binary root declares them in
// `main.rs`, so this test crate has to declare the same two modules for the included file to resolve.
#[path = "../src/copilot.rs"]
mod copilot;
#[path = "../src/service.rs"]
mod service;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use auth::oauth::{self, Clock, Deps, HttpClient, HttpError, Rng, CALLBACK_PATH, DYNAMIC_CLIENT_ID, SCOPE};
use auth::Store;
use serde_json::{json, Value};

const HOST_ID: &str = "urn:uuid:test-host";
/// The fixed clock: every `expires_at` and `saved_at` below is derived from it.
const NOW: f64 = 1_000.0;
/// `ConstRng`'s byte; the verifier, state and nonce all become `b64url([0x42; 32])`.
const RNG_BYTE: u8 = 0x42;

/// `FREEHAND_ENCRYPT_AUTH` 是进程级开关，已打包的桌面壳会在子进程环境里设置它。显式设为 `0` 关闭加封（Windows 上默认已开启 DPAPI）来固定明文写入的契约，并在结束时恢复原值。
struct PlaintextEnv(Option<std::ffi::OsString>);

impl PlaintextEnv {
    fn new() -> Self {
        let previous = std::env::var_os("FREEHAND_ENCRYPT_AUTH");
        // Explicitly force plain text: the platform default on Windows now seals (DPAPI).
        std::env::set_var("FREEHAND_ENCRYPT_AUTH", "0");
        Self(previous)
    }
}

impl Drop for PlaintextEnv {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var("FREEHAND_ENCRYPT_AUTH", value),
            None => std::env::remove_var("FREEHAND_ENCRYPT_AUTH"),
        }
    }
}

fn scratch(tag: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let count = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("fh-oauth-{tag}-{}-{count}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // A fixed host ID makes `ext_agent_host_id` and therefore the whole `auth.json` byte-comparable.
    fs::write(dir.join("host_id"), format!("{HOST_ID}\n")).unwrap();
    dir
}

fn store_at(dir: &PathBuf) -> Store {
    Store::at(dir)
}

/// The clock `status` and the double-check under `auth.lock` read: `time.time()`, which a test cannot inject.
fn wall_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|age| age.as_secs_f64())
        .unwrap_or(0.0)
}

fn write_auth(store: &Store, data: Value) {
    fs::create_dir_all(store.root()).unwrap();
    fs::write(store.path(), serde_json::to_string(&data).unwrap()).unwrap();
}

fn fixed_value() -> String {
    oauth::b64url(&[RNG_BYTE; 32])
}

// ---- injected doubles ------------------------------------------------------------------------------------------- //

/// A clock that never moves and records every `sleep` (`logout`'s 1/2/3-second waits).
struct FakeClock {
    seconds: f64,
    sleeps: Mutex<Vec<f64>>,
}

impl FakeClock {
    fn new(seconds: f64) -> Self {
        FakeClock {
            seconds,
            sleeps: Mutex::new(Vec::new()),
        }
    }

    fn sleeps(&self) -> Vec<f64> {
        self.sleeps.lock().unwrap().clone()
    }
}

impl Clock for FakeClock {
    fn now(&self) -> f64 {
        self.seconds
    }

    fn sleep(&self, seconds: f64) {
        self.sleeps.lock().unwrap().push(seconds);
    }
}

/// The same 32 bytes on every call, so the PKCE verifier, state and nonce are predictable.
struct ConstRng(u8);

impl Rng for ConstRng {
    fn bytes(&self, count: usize) -> Vec<u8> {
        vec![self.0; count]
    }
}

type PostFn = Box<dyn Fn(&str, &[(&str, String)]) -> Result<Value, HttpError>>;
type GetFn = Box<dyn Fn(&str, Option<&str>) -> Result<Value, HttpError>>;

/// The injected HTTP client: it records every request (URL and ordered form fields) and answers from a closure.
struct FakeHttp {
    posts: Mutex<Vec<(String, Vec<(String, String)>)>>,
    gets: Mutex<Vec<String>>,
    post: PostFn,
    get: GetFn,
}

impl FakeHttp {
    fn new<P, G>(post: P, get: G) -> Self
    where
        P: Fn(&str, &[(&str, String)]) -> Result<Value, HttpError> + 'static,
        G: Fn(&str, Option<&str>) -> Result<Value, HttpError> + 'static,
    {
        FakeHttp {
            posts: Mutex::new(Vec::new()),
            gets: Mutex::new(Vec::new()),
            post: Box::new(post),
            get: Box::new(get),
        }
    }

    fn posts(&self) -> Vec<(String, Vec<(String, String)>)> {
        self.posts.lock().unwrap().clone()
    }

    fn gets(&self) -> Vec<String> {
        self.gets.lock().unwrap().clone()
    }
}

impl HttpClient for FakeHttp {
    fn post_form(&self, url: &str, fields: &[(&str, String)]) -> Result<Value, HttpError> {
        self.posts.lock().unwrap().push((
            url.to_string(),
            fields
                .iter()
                .map(|(name, value)| (name.to_string(), value.clone()))
                .collect(),
        ));
        (self.post)(url, fields)
    }

    fn get_json(&self, url: &str, token: Option<&str>) -> Result<Value, HttpError> {
        self.gets.lock().unwrap().push(url.to_string());
        (self.get)(url, token)
    }
}

// ---- the real loopback listener, reached by the fake browser ---------------------------------------------------- //

/// Open `redirect_uri` in a "browser": one GET over `127.0.0.1`, then the status and page body it answered with.
fn hit(redirect_uri: &str, params: &[(&str, String)]) -> (u16, String) {
    hit_path(redirect_uri, CALLBACK_PATH, params)
}

fn hit_path(redirect_uri: &str, path: &str, params: &[(&str, String)]) -> (u16, String) {
    let rest = redirect_uri.strip_prefix("http://").expect("http redirect URI");
    let (authority, _) = rest.split_once('/').expect("host:port/path");
    let request = format!(
        "GET {path}?{} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n",
        oauth::form_urlencode(params)
    );
    // Under full-suite load on Windows the listener can close its socket before the client reads the answer; Winsock
    // then reports a reset and drops the bytes already sent (the response is empty). The server keeps accepting
    // until the callback is collected, so asking again gets the same page.
    let mut last = String::new();
    for attempt in 0..5 {
        let connect = TcpStream::connect(authority);
        let mut stream = match connect {
            Ok(stream) => stream,
            Err(error) => {
                last = format!("connect: {error}");
                std::thread::sleep(Duration::from_millis(10 * (attempt + 1)));
                continue;
            }
        };
        if let Err(error) = stream.write_all(request.as_bytes()).and_then(|_| stream.flush()) {
            last = format!("write request: {error}");
            std::thread::sleep(Duration::from_millis(10 * (attempt + 1)));
            continue;
        }
        let mut response = Vec::new();
        let read_error = stream.read_to_end(&mut response).err();
        if let Some(error) = &read_error {
            assert!(
                matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ),
                "read response: {error}"
            );
        }
        let response = String::from_utf8_lossy(&response).into_owned();
        let status = response.split_whitespace().nth(1);
        if let (Some(status), Some((head, body))) = (status, response.split_once("\r\n\r\n")) {
            let _ = head;
            return (status.parse().expect("status code"), body.to_string());
        }
        last = format!(
            "empty or incomplete response {:?} (read error: {:?})",
            response,
            read_error.map(|error| error.kind())
        );
        std::thread::sleep(Duration::from_millis(10 * (attempt + 1)));
    }
    panic!("no loopback response from {authority}{path}: {last}");
}
fn param(url: &str, name: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    oauth::parse_query(query)
        .into_iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

fn param_names(url: &str) -> Vec<String> {
    let query = url.split_once('?').map(|(_, query)| query).unwrap_or("");
    oauth::parse_query(query).into_iter().map(|(key, _)| key).collect()
}

// ---- token fixtures --------------------------------------------------------------------------------------------- //

fn id_token(claims: Value) -> String {
    format!(
        "header.{}.signature",
        oauth::b64url(serde_json::to_string(&claims).unwrap().as_bytes())
    )
}

fn claims(subject: &str, client_id: &str, nonce: &str, email: &str) -> Value {
    json!({
        "iss": "https://auth.openai.com",
        "aud": client_id,
        "exp": NOW + 3_600.0,
        "nonce": nonce,
        "sub": subject,
        "email": email,
    })
}

/// A successful token response; `scope` is upstream's plan scope unless the caller overrides it.
fn token(subject: &str, client_id: &str, nonce: &str, email: &str) -> Value {
    json!({
        "access_token": "AT-1",
        "refresh_token": "RT-1",
        "expires_in": 3_600,
        "token_type": "Bearer",
        "scope": SCOPE,
        "id_token": id_token(claims(subject, client_id, nonce, email)),
    })
}

fn token_exchange_fields(fields: &[(&str, String)]) -> Vec<String> {
    fields.iter().map(|(name, _)| name.to_string()).collect()
}

fn field<'a>(fields: &'a [(&str, String)], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.as_str())
}

// ================================================================================================================= //
// login
// ================================================================================================================= //

/// T-A1/T-A2: first sign-in writes upstream's fields in upstream's order and exact bytes; the authorize URL carries
/// the documented parameters in order, the PKCE challenge is S256(verifier), and the callback page is literal.
#[test]
fn a_first_sign_in_writes_upstream_fields_and_bytes() {
    let _plaintext = PlaintextEnv::new();
    let dir = scratch("first-sign-in");
    let store = store_at(&dir);
    let nonce = fixed_value();
    let seen_url = std::sync::Arc::new(Mutex::new(None::<String>));
    let seen_notify = std::sync::Arc::new(Mutex::new(None::<String>));
    let authorize = seen_url.clone();
    let notify_text = seen_notify.clone();
    let http = FakeHttp::new(
        move |url: &str, fields: &[(&str, String)]| {
            assert!(url.ends_with("/api/accounts/oauth/token"), "{url}");
            assert_eq!(
                token_exchange_fields(fields),
                [
                    "grant_type",
                    "client_id",
                    "code",
                    "code_verifier",
                    "redirect_uri",
                    "resource"
                ]
            );
            assert_eq!(field(fields, "grant_type"), Some("authorization_code"));
            assert_eq!(field(fields, "client_id"), Some("issued-client-42"));
            assert_eq!(field(fields, "code"), Some("CODE-1"));
            assert_eq!(field(fields, "code_verifier"), Some(fixed_value().as_str()));
            Ok(token("sub-1", "issued-client-42", &nonce, "a@example.com"))
        },
        |url, _| panic!("first sign-in must not GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let opener = |url: &str| {
        *authorize.lock().unwrap() = Some(url.to_string());
        assert_eq!(
            param_names(url),
            [
                "client_id",
                "response_type",
                "redirect_uri",
                "scope",
                "resource",
                "state",
                "nonce",
                "code_challenge",
                "code_challenge_method",
                "ext_agent_host_id",
                "agent_name_hint",
            ]
        );
        assert_eq!(param(url, "client_id").as_deref(), Some(DYNAMIC_CLIENT_ID));
        assert_eq!(param(url, "response_type").as_deref(), Some("code"));
        assert_eq!(param(url, "scope").as_deref(), Some(SCOPE));
        assert_eq!(param(url, "resource").as_deref(), Some("https://api.openai.com/v1"));
        assert_eq!(param(url, "state").as_deref(), Some(fixed_value().as_str()));
        assert_eq!(param(url, "nonce").as_deref(), Some(fixed_value().as_str()));
        assert_eq!(
            param(url, "code_challenge").as_deref(),
            Some(oauth::code_challenge(&fixed_value()).as_str())
        );
        assert_eq!(param(url, "code_challenge_method").as_deref(), Some("S256"));
        assert_eq!(param(url, "ext_agent_host_id").as_deref(), Some(HOST_ID));
        assert_eq!(param(url, "agent_name_hint").as_deref(), Some("Freehand"));
        let redirect = param(url, "redirect_uri").unwrap();
        assert!(
            redirect.starts_with("http://127.0.0.1:") && redirect.ends_with(CALLBACK_PATH),
            "{redirect}"
        );
        let (status, body) = hit(
            &redirect,
            &[
                ("code", "CODE-1".to_string()),
                ("state", fixed_value()),
                ("client_id", "issued-client-42".to_string()),
            ],
        );
        assert_eq!(status, 200);
        assert_eq!(
            body,
            "<!doctype html><meta charset=utf-8><title>Freehand</title>\
             <body style='font-family:system-ui;padding:3em'><p>You can close this window. Return to Freehand to \
             check your sign-in status.</p></body>"
        );
    };
    let notify = |text: &str| *notify_text.lock().unwrap() = Some(text.to_string());
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: Some(&opener),
        notify: &notify,
        timeout: Duration::from_secs(5),
        port: 0,
        new_account: false,
    };
    let (account, first) = oauth::login(&store, &deps).unwrap();
    assert!(first);

    let url = seen_url.lock().unwrap().clone().unwrap();
    let message = seen_notify.lock().unwrap().clone().unwrap();
    assert_eq!(
        message,
        format!("Continue with ChatGPT in your browser. If it does not open, visit:\n{url}")
    );

    assert_eq!(account.get("subject").unwrap(), "sub-1");
    assert_eq!(account.get("email").unwrap(), "a@example.com");
    assert_eq!(account.get("issuer").unwrap(), "https://auth.openai.com");
    assert_eq!(account.get("client_id").unwrap(), "issued-client-42");
    assert_eq!(account.get("ext_agent_host_id").unwrap(), HOST_ID);
    assert_eq!(account.get("access_token").unwrap(), "AT-1");
    assert_eq!(account.get("refresh_token").unwrap(), "RT-1");
    assert_eq!(account.get("token_type").unwrap(), "Bearer");
    assert_eq!(account.get("expires_at").unwrap().as_f64(), Some(NOW + 3_600.0));
    assert_eq!(account.get("plan_usage").unwrap(), true);
    assert_eq!(account.get("saved_at").unwrap(), "1970-01-01T00:16:40Z");
    assert_eq!(
        account.get("scopes").unwrap(),
        &json!([
            "openid",
            "profile",
            "email",
            "offline_access",
            "resource.invoke",
            "chatgpt.tokens.use.direct"
        ])
    );

    // The bytes, not just the value: indent 1, ASCII, trailing newline, and upstream's field order.
    let expected = format!(
        "{{\n \"active\": \"sub-1\",\n \"accounts\": {{\n  \"sub-1\": {{\n   \"subject\": \"sub-1\",\n   \
         \"email\": \"a@example.com\",\n   \"issuer\": \"https://auth.openai.com\",\n   \"client_id\": \
         \"issued-client-42\",\n   \"ext_agent_host_id\": \"urn:uuid:test-host\",\n   \"access_token\": \
         \"AT-1\",\n   \"refresh_token\": \"RT-1\",\n   \"token_type\": \"Bearer\",\n   \"expires_at\": 4600.0,\n   \
         \"scopes\": [\n    \"openid\",\n    \"profile\",\n    \"email\",\n    \"offline_access\",\n    \
         \"resource.invoke\",\n    \"chatgpt.tokens.use.direct\"\n   ],\n   \"plan_usage\": true,\n   \
         \"saved_at\": \"1970-01-01T00:16:40Z\",\n   \"id_token\": \"{}\"\n  }}\n }}\n}}\n",
        id_token(claims("sub-1", "issued-client-42", &fixed_value(), "a@example.com"))
    );
    assert_eq!(fs::read_to_string(store.path()).unwrap(), expected);
    assert_eq!(http.posts().len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

/// T-A2 (reauth half): an account that already holds an issued client ID is reused, the email becomes `login_hint`,
/// and `agent_name_hint` is not sent again.
#[test]
fn a_second_sign_in_reuses_the_issued_client_id_and_hints_the_email() {
    let dir = scratch("reauth");
    let store = store_at(&dir);
    write_auth(
        &store,
        json!({
            "active": "sub-1",
            "accounts": {"sub-1": {
                "subject": "sub-1", "email": "a@example.com", "issuer": "https://auth.openai.com",
                "client_id": "issued-client-42", "ext_agent_host_id": HOST_ID, "refresh_token": null
            }}
        }),
    );
    let nonce = fixed_value();
    let seen_url = std::sync::Arc::new(Mutex::new(None::<String>));
    let authorize = seen_url.clone();
    let http = FakeHttp::new(
        move |_url: &str, fields: &[(&str, String)]| {
            assert_eq!(field(fields, "client_id"), Some("issued-client-42"));
            Ok(token("sub-1", "issued-client-42", &nonce, "a@example.com"))
        },
        |url, _| panic!("reauth must not GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let opener = |url: &str| {
        *authorize.lock().unwrap() = Some(url.to_string());
        assert_eq!(param(url, "client_id").as_deref(), Some("issued-client-42"));
        assert_eq!(param(url, "login_hint").as_deref(), Some("a@example.com"));
        assert!(
            !param_names(url).iter().any(|name| name == "agent_name_hint"),
            "the name hint is for the first registration only"
        );
        let redirect = param(url, "redirect_uri").unwrap();
        // On a re-auth the callback's issued client ID is optional; the registration's own ID is used.
        let (status, _) = hit(&redirect, &[("code", "CODE-2".to_string()), ("state", fixed_value())]);
        assert_eq!(status, 200);
    };
    let notify = |_text: &str| {};
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: Some(&opener),
        notify: &notify,
        timeout: Duration::from_secs(5),
        port: 0,
        new_account: false,
    };
    let (account, first) = oauth::login(&store, &deps).unwrap();
    assert!(!first, "the account already had an issued client ID");
    assert_eq!(account.get("client_id").unwrap(), "issued-client-42");
    assert_eq!(account.get("access_token").unwrap(), "AT-1");
    let _ = fs::remove_dir_all(&dir);
}

/// T-A7: a first sign-in whose callback carries no issued client ID is incomplete and nothing is written.
#[test]
fn a_first_sign_in_without_an_issued_client_id_is_incomplete() {
    let dir = scratch("no-client-id");
    let store = store_at(&dir);
    let seen_url = std::sync::Arc::new(Mutex::new(None::<String>));
    let authorize = seen_url.clone();
    let http = FakeHttp::new(
        |_, _| panic!("no token exchange without an issued client ID"),
        |_, _| panic!("GET"),
    );
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let opener = |url: &str| {
        *authorize.lock().unwrap() = Some(url.to_string());
        let redirect = param(url, "redirect_uri").unwrap();
        let (status, _) = hit(&redirect, &[("code", "CODE-1".to_string()), ("state", fixed_value())]);
        assert_eq!(status, 200);
    };
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: Some(&opener),
        notify: &|_| {},
        timeout: Duration::from_secs(5),
        port: 0,
        new_account: false,
    };
    let error = oauth::login(&store, &deps).unwrap_err();
    assert_eq!(
        error.to_string(),
        "registration incomplete: the callback did not contain an issued client ID"
    );
    assert!(!store.path().exists(), "a failed sign-in must not write auth.json");
    let _ = fs::remove_dir_all(&dir);
}

/// T-A2/T-A5: a re-auth whose callback names a different client ID is not saved.
#[test]
fn a_reauth_that_returns_a_different_client_id_is_not_saved() {
    let dir = scratch("different-client-id");
    let store = store_at(&dir);
    write_auth(
        &store,
        json!({"active": "sub-1", "accounts": {"sub-1": {"client_id": "issued-client-42", "subject": "sub-1"}}}),
    );
    let http = FakeHttp::new(|_, _| panic!("no exchange"), |_, _| panic!("GET"));
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let opener = |url: &str| {
        let redirect = param(url, "redirect_uri").unwrap();
        let (status, _) = hit(
            &redirect,
            &[
                ("code", "CODE-1".to_string()),
                ("state", fixed_value()),
                ("client_id", "issued-client-99".to_string()),
            ],
        );
        assert_eq!(status, 200);
    };
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: Some(&opener),
        notify: &|_| {},
        timeout: Duration::from_secs(5),
        port: 0,
        new_account: false,
    };
    let error = oauth::login(&store, &deps).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the callback returned a different client ID than this registration; not saved"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// T-A6: `error=access_denied` is reported both in the page and to the caller, and only the page text is 400.
#[test]
fn a_callback_error_is_shown_in_the_page_and_reported() {
    let dir = scratch("callback-error");
    let store = store_at(&dir);
    let http = FakeHttp::new(|_, _| panic!("no exchange"), |_, _| panic!("GET"));
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let page = std::sync::Arc::new(Mutex::new(None::<(u16, String)>));
    let page_slot = page.clone();
    let opener = |url: &str| {
        let redirect = param(url, "redirect_uri").unwrap();
        let result = hit(
            &redirect,
            &[("error", "access_denied".to_string()), ("state", fixed_value())],
        );
        *page_slot.lock().unwrap() = Some(result);
    };
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: Some(&opener),
        notify: &|_| {},
        timeout: Duration::from_secs(5),
        port: 0,
        new_account: false,
    };
    let error = oauth::login(&store, &deps).unwrap_err();
    assert_eq!(error.to_string(), "ChatGPT sign-in was not completed (access_denied)");
    let (status, body) = page.lock().unwrap().clone().unwrap();
    assert_eq!(status, 400);
    assert!(
        body.contains("<p>ChatGPT was not connected. You can close this window.</p>"),
        "{body}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// T-A6: a callback without a code answers the third page and is rewritten into `missing_code`.
#[test]
fn a_callback_without_a_code_reports_missing_code() {
    let dir = scratch("missing-code");
    let store = store_at(&dir);
    let http = FakeHttp::new(|_, _| panic!("no exchange"), |_, _| panic!("GET"));
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let page = std::sync::Arc::new(Mutex::new(None::<(u16, String)>));
    let page_slot = page.clone();
    let opener = |url: &str| {
        let redirect = param(url, "redirect_uri").unwrap();
        *page_slot.lock().unwrap() = Some(hit(&redirect, &[("state", fixed_value())]));
    };
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: Some(&opener),
        notify: &|_| {},
        timeout: Duration::from_secs(5),
        port: 0,
        new_account: false,
    };
    let error = oauth::login(&store, &deps).unwrap_err();
    assert_eq!(error.to_string(), "ChatGPT sign-in was not completed (missing_code)");
    let (status, body) = page.lock().unwrap().clone().unwrap();
    assert_eq!(status, 400);
    assert!(
        body.contains("<p>The callback did not contain an authorization code.</p>"),
        "{body}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// T-A5: a wrong `state` is a 400, the listener keeps serving, and the correct callback still finishes the sign-in.
#[test]
fn a_wrong_state_is_rejected_and_the_next_callback_works() {
    let dir = scratch("wrong-state");
    let store = store_at(&dir);
    let nonce = fixed_value();
    let pages = std::sync::Arc::new(Mutex::new(Vec::<(u16, String)>::new()));
    let page_slot = pages.clone();
    let http = FakeHttp::new(
        move |_url: &str, _fields: &[(&str, String)]| Ok(token("sub-1", "issued-client-42", &nonce, "a@example.com")),
        |url, _| panic!("GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let opener = |url: &str| {
        let redirect = param(url, "redirect_uri").unwrap();
        let wrong = hit(
            &redirect,
            &[("code", "CODE-1".to_string()), ("state", "not-the-state".to_string())],
        );
        page_slot.lock().unwrap().push(wrong);
        let right = hit(
            &redirect,
            &[
                ("code", "CODE-1".to_string()),
                ("state", fixed_value()),
                ("client_id", "issued-client-42".to_string()),
            ],
        );
        page_slot.lock().unwrap().push(right);
    };
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: Some(&opener),
        notify: &|_| {},
        timeout: Duration::from_secs(5),
        port: 0,
        new_account: false,
    };
    let (_, first) = oauth::login(&store, &deps).unwrap();
    assert!(first);
    let pages = pages.lock().unwrap().clone();
    assert_eq!(pages[0].0, 400);
    assert!(
        pages[0]
            .1
            .contains("<p>This sign-in link does not match the pending Freehand sign-in.</p>"),
        "{}",
        pages[0].1
    );
    assert_eq!(pages[1].0, 200);
    let _ = fs::remove_dir_all(&dir);
}

/// T-A6: a browser probe for another path is a 404 and does not end the wait (the favicon race).
#[test]
fn an_unknown_path_is_a_404_and_the_sign_in_still_finishes() {
    let dir = scratch("favicon");
    let store = store_at(&dir);
    let nonce = fixed_value();
    let http = FakeHttp::new(
        move |_url: &str, _fields: &[(&str, String)]| Ok(token("sub-1", "issued-client-42", &nonce, "a@example.com")),
        |url, _| panic!("GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let page = std::sync::Arc::new(Mutex::new(None::<(u16, String)>));
    let page_slot = page.clone();
    let opener = |url: &str| {
        let redirect = param(url, "redirect_uri").unwrap();
        let favicon = hit_path(&redirect, "/favicon.ico", &[]);
        *page_slot.lock().unwrap() = Some(favicon);
        let (status, _) = hit(
            &redirect,
            &[
                ("code", "CODE-1".to_string()),
                ("state", fixed_value()),
                ("client_id", "issued-client-42".to_string()),
            ],
        );
        assert_eq!(status, 200);
    };
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: Some(&opener),
        notify: &|_| {},
        timeout: Duration::from_secs(5),
        port: 0,
        new_account: false,
    };
    oauth::login(&store, &deps).unwrap();
    let (status, body) = page.lock().unwrap().clone().unwrap();
    assert_eq!(status, 404);
    assert!(body.contains("<p>Not found.</p>"), "{body}");
    let _ = fs::remove_dir_all(&dir);
}

/// T-A4: a taken port falls back to a system-assigned one, and `redirect_uri` uses the actual port.
#[test]
fn the_callback_port_falls_back_when_the_requested_one_is_taken() {
    let dir = scratch("port-fallback");
    let store = store_at(&dir);
    let occupied = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let taken = occupied.local_addr().unwrap().port();
    let nonce = fixed_value();
    let http = FakeHttp::new(
        move |_url: &str, _fields: &[(&str, String)]| Ok(token("sub-1", "issued-client-42", &nonce, "a@example.com")),
        |url, _| panic!("GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let redirect_seen = std::sync::Arc::new(Mutex::new(None::<String>));
    let redirect_slot = redirect_seen.clone();
    let opener = |url: &str| {
        let redirect = param(url, "redirect_uri").unwrap();
        *redirect_slot.lock().unwrap() = Some(redirect.clone());
        let (status, _) = hit(
            &redirect,
            &[
                ("code", "CODE-1".to_string()),
                ("state", fixed_value()),
                ("client_id", "issued-client-42".to_string()),
            ],
        );
        assert_eq!(status, 200);
    };
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: Some(&opener),
        notify: &|_| {},
        timeout: Duration::from_secs(5),
        port: taken,
        new_account: false,
    };
    oauth::login(&store, &deps).unwrap();
    let redirect = redirect_seen.lock().unwrap().clone().unwrap();
    assert!(
        !redirect.contains(&format!(":{taken}/")),
        "the redirect URI must use the port the listener actually bound: {redirect}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// The browser never comes back: the wait ends with upstream's sentence and nothing is written.
#[test]
fn a_sign_in_that_never_reaches_the_browser_times_out() {
    let dir = scratch("timeout");
    let store = store_at(&dir);
    let http = FakeHttp::new(|_, _| panic!("no exchange"), |_, _| panic!("GET"));
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: None,
        notify: &|_| {},
        timeout: Duration::from_millis(150),
        port: 0,
        new_account: false,
    };
    let error = oauth::login(&store, &deps).unwrap_err();
    assert_eq!(error.to_string(), "timed out waiting for the browser sign-in");
    assert!(!store.path().exists());
    let _ = fs::remove_dir_all(&dir);
}

/// T-A17: a token response without the fields the record needs is refused field by field.
#[test]
fn a_token_response_missing_a_field_is_refused() {
    for missing in ["access_token", "refresh_token", "expires_in"] {
        let dir = scratch(&format!("missing-{missing}"));
        let store = store_at(&dir);
        let nonce = fixed_value();
        let mut response = token("sub-1", "issued-client-42", &nonce, "a@example.com");
        response.as_object_mut().unwrap().remove(missing);
        let http = FakeHttp::new(
            move |_url: &str, _fields: &[(&str, String)]| Ok(response.clone()),
            |url, _| panic!("GET {url}"),
        );
        let clock = FakeClock::new(NOW);
        let rng = ConstRng(RNG_BYTE);
        let opener = |url: &str| {
            let redirect = param(url, "redirect_uri").unwrap();
            let (status, _) = hit(
                &redirect,
                &[
                    ("code", "CODE-1".to_string()),
                    ("state", fixed_value()),
                    ("client_id", "issued-client-42".to_string()),
                ],
            );
            assert_eq!(status, 200);
        };
        let deps = Deps {
            http: &http,
            clock: &clock,
            rng: &rng,
            open_browser: Some(&opener),
            notify: &|_| {},
            timeout: Duration::from_secs(5),
            port: 0,
            new_account: false,
        };
        let error = oauth::login(&store, &deps).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("token response is missing {missing}"),
            "expires_in: 0 counts as missing too"
        );
        assert!(!store.path().exists(), "nothing is saved when the token is incomplete");
        let _ = fs::remove_dir_all(&dir);
    }
}

/// A 4xx on the exchange carries the status and the service's code, in upstream's one sentence.
#[test]
fn a_code_exchange_http_error_carries_its_status_and_code() {
    let dir = scratch("exchange-http-error");
    let store = store_at(&dir);
    let http = FakeHttp::new(
        |_url: &str, _fields: &[(&str, String)]| Err(HttpError::status(400, r#"{"error":{"code":"invalid_grant"}}"#)),
        |url, _| panic!("GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let opener = |url: &str| {
        let redirect = param(url, "redirect_uri").unwrap();
        let (status, _) = hit(
            &redirect,
            &[
                ("code", "CODE-1".to_string()),
                ("state", fixed_value()),
                ("client_id", "issued-client-42".to_string()),
            ],
        );
        assert_eq!(status, 200);
    };
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: Some(&opener),
        notify: &|_| {},
        timeout: Duration::from_secs(5),
        port: 0,
        new_account: false,
    };
    let error = oauth::login(&store, &deps).unwrap_err();
    assert_eq!(
        error.to_string(),
        "code exchange failed (HTTP 400, invalid_grant); run `freehand login` again"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A non-ASCII email is escaped like `json.dumps`'s `ensure_ascii=True` (A-level byte contract).
#[test]
fn a_non_ascii_email_is_escaped_like_python() {
    let dir = scratch("ascii-escape");
    let store = store_at(&dir);
    let nonce = fixed_value();
    let http = FakeHttp::new(
        move |_url: &str, _fields: &[(&str, String)]| Ok(token("sub-1", "issued-client-42", &nonce, "中文@例.com")),
        |url, _| panic!("GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let opener = |url: &str| {
        let redirect = param(url, "redirect_uri").unwrap();
        hit(
            &redirect,
            &[
                ("code", "CODE-1".to_string()),
                ("state", fixed_value()),
                ("client_id", "issued-client-42".to_string()),
            ],
        );
    };
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: Some(&opener),
        notify: &|_| {},
        timeout: Duration::from_secs(5),
        port: 0,
        new_account: false,
    };
    oauth::login(&store, &deps).unwrap();
    let bytes = fs::read_to_string(store.path()).unwrap();
    assert!(bytes.contains(r#""email": "\u4e2d\u6587@\u4f8b.com""#), "{bytes}");
    let _ = fs::remove_dir_all(&dir);
}

// ================================================================================================================= //
// access_token: the refresh, its margin and the double check
// ================================================================================================================= //

fn signed_in(store: &Store, expires_at: f64) {
    write_auth(
        store,
        json!({
            "active": "sub-1",
            "accounts": {"sub-1": {
                "subject": "sub-1", "email": "a@example.com", "issuer": "https://auth.openai.com",
                "client_id": "issued-client-42", "ext_agent_host_id": HOST_ID,
                "access_token": "AT-1", "refresh_token": "RT-1", "token_type": "Bearer",
                "expires_at": expires_at,
                "scopes": ["openid", "chatgpt.tokens.use.direct"], "plan_usage": true,
                "saved_at": "1970-01-01T00:16:40Z"
            }}
        }),
    );
}

fn refreshed_token() -> Value {
    // A refresh response has no id_token and no scope: the grant is kept.
    json!({"access_token": "AT-2", "refresh_token": "RT-2", "expires_in": 3_600})
}

/// T-A10: a token comfortably inside the margin is returned without any request.
#[test]
fn a_fresh_token_is_returned_without_a_request() {
    let dir = scratch("fresh-token");
    let store = store_at(&dir);
    signed_in(&store, NOW + 3_600.0);
    let http = FakeHttp::new(|_, _| panic!("no POST"), |_, _| panic!("no GET"));
    let clock = FakeClock::new(NOW);
    let token = oauth::access_token(&store, &http, &clock, false).unwrap();
    assert_eq!(token, "AT-1");
    assert_eq!(http.posts().len(), 0);
    let _ = fs::remove_dir_all(&dir);
}

/// T-A11: `expires_at - 300 == now` is exactly the boundary and refreshes; the rotation is saved.
#[test]
fn a_token_at_exactly_the_margin_is_refreshed_and_written_back() {
    let dir = scratch("refresh-boundary");
    let store = store_at(&dir);
    signed_in(&store, NOW + 300.0);
    let http = FakeHttp::new(
        |_url: &str, fields: &[(&str, String)]| {
            assert_eq!(
                token_exchange_fields(fields),
                ["grant_type", "client_id", "refresh_token", "resource"],
                "a refresh carries no scope"
            );
            assert_eq!(field(fields, "grant_type"), Some("refresh_token"));
            assert_eq!(field(fields, "client_id"), Some("issued-client-42"));
            assert_eq!(field(fields, "refresh_token"), Some("RT-1"));
            assert_eq!(field(fields, "resource"), Some("https://api.openai.com/v1"));
            Ok(refreshed_token())
        },
        |url, _| panic!("refresh must not GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let token = oauth::access_token(&store, &http, &clock, false).unwrap();
    assert_eq!(token, "AT-2");
    assert_eq!(http.posts().len(), 1);
    let account = store.active().unwrap().unwrap();
    assert_eq!(account.get("access_token").unwrap(), "AT-2");
    assert_eq!(account.get("refresh_token").unwrap(), "RT-2");
    assert_eq!(account.get("expires_at").unwrap().as_f64(), Some(NOW + 3_600.0));
    // No scope in the response keeps the sign-in's scopes (T-A18), and therefore plan_usage.
    assert_eq!(
        account.get("scopes").unwrap(),
        &json!(["openid", "chatgpt.tokens.use.direct"])
    );
    assert_eq!(account.get("plan_usage").unwrap(), true);
    let _ = fs::remove_dir_all(&dir);
}

/// T-A12: a forced refresh that another process already did returns their token without asking.
#[test]
fn a_forced_refresh_uses_another_process_token_instead_of_asking() {
    let dir = scratch("double-check-other");
    let store = store_at(&dir);
    // A token that is still fresh by the wall clock: the double-check must return the other process's value, not
    // decide for itself that this expired `expires_at` (NOW is 1970) needs a refresh.
    signed_in(&store, wall_now() + 3_600.0);
    // This process read the account before the lock; another process then refreshed it. Handing the stale copy in
    // is the only way to observe the double-check (`auth.Store.set_api_key`).
    let stale = store.active().unwrap().unwrap();
    let mut data = store.load().unwrap();
    data["accounts"]["sub-1"]["access_token"] = json!("AT-OTHER");
    store.save(&data).unwrap();
    let http = FakeHttp::new(|_, _| panic!("no POST"), |_, _| panic!("no GET"));
    let clock = FakeClock::new(NOW + 3_600.0);
    let token = oauth::access_token_from(&store, &http, &clock, true, Some(stale)).unwrap();
    assert_eq!(token, "AT-OTHER");
    assert_eq!(http.posts().len(), 0);
    let _ = fs::remove_dir_all(&dir);
}

/// T-A13: a forced refresh nobody else did asks once.
#[test]
fn a_forced_refresh_that_nobody_else_did_asks() {
    let dir = scratch("double-check-same");
    let store = store_at(&dir);
    signed_in(&store, NOW + 3_600.0);
    let http = FakeHttp::new(
        |_url: &str, _fields: &[(&str, String)]| Ok(refreshed_token()),
        |url, _| panic!("GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let token = oauth::access_token(&store, &http, &clock, true).unwrap();
    assert_eq!(token, "AT-2");
    assert_eq!(http.posts().len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

/// T-A14: a terminal refresh error clears exactly the four token keys, saves, and needs a new sign-in.
#[test]
fn a_terminal_refresh_error_clears_the_tokens_and_needs_login() {
    let dir = scratch("terminal-refresh");
    let store = store_at(&dir);
    signed_in(&store, NOW);
    let http = FakeHttp::new(
        |_url: &str, _fields: &[(&str, String)]| Err(HttpError::status(400, r#"{"error":{"code":"invalid_grant"}}"#)),
        |url, _| panic!("GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let error = oauth::access_token(&store, &http, &clock, false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the ChatGPT sign-in is no longer valid (invalid_grant); run `freehand login`"
    );
    assert!(matches!(error, oauth::TokenError::NeedLogin(_)));
    let account = store.active().unwrap().unwrap();
    for cleared in ["access_token", "refresh_token", "id_token", "expires_at"] {
        assert!(account.get(cleared).is_none(), "{cleared} must be cleared");
    }
    // The issued client ID survives, so the next sign-in reuses the registration.
    assert_eq!(account.get("client_id").unwrap(), "issued-client-42");
    assert_eq!(account.get("email").unwrap(), "a@example.com");
    assert_eq!(account.get("plan_usage").unwrap(), true);
    assert_eq!(account.get("saved_at").unwrap(), "1970-01-01T00:16:40Z");
    let saved = fs::read_to_string(store.path()).unwrap();
    assert!(!saved.contains("access_token"), "the cleared set was saved: {saved}");
    let _ = fs::remove_dir_all(&dir);
}

/// T-A15: a 5xx refresh keeps the credential and names the status and the service's type.
#[test]
fn a_non_terminal_refresh_error_names_the_status_and_code() {
    let dir = scratch("non-terminal-refresh");
    let store = store_at(&dir);
    signed_in(&store, NOW);
    let http = FakeHttp::new(
        |_url: &str, _fields: &[(&str, String)]| Err(HttpError::status(500, r#"{"error":{"type":"server_error"}}"#)),
        |url, _| panic!("GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let error = oauth::access_token(&store, &http, &clock, false).unwrap_err();
    assert_eq!(error.to_string(), "token refresh failed (HTTP 500, server_error)");
    assert!(matches!(error, oauth::TokenError::Auth(_)));
    // The credential is still there: a temporary failure must not sign the person out.
    assert_eq!(store.active().unwrap().unwrap().get("refresh_token").unwrap(), "RT-1");
    let _ = fs::remove_dir_all(&dir);
}

/// T-A16: a transport failure carries the Python exception class name upstream prints.
#[test]
fn a_transport_refresh_error_names_the_python_exception() {
    for (kind, expected) in [
        ("URLError", "token refresh failed (URLError)"),
        ("TimeoutError", "token refresh failed (TimeoutError)"),
        ("JSONDecodeError", "token refresh failed (JSONDecodeError)"),
    ] {
        let dir = scratch(&format!("transport-{kind}"));
        let store = store_at(&dir);
        signed_in(&store, NOW);
        let http = FakeHttp::new(
            move |_url: &str, _fields: &[(&str, String)]| Err(HttpError::transport(kind, "offline")),
            |url, _| panic!("GET {url}"),
        );
        let clock = FakeClock::new(NOW);
        let error = oauth::access_token(&store, &http, &clock, false).unwrap_err();
        assert_eq!(error.to_string(), expected);
        let _ = fs::remove_dir_all(&dir);
    }
}

/// Without a refresh token there is nothing to refresh, and the person is told to sign in.
#[test]
fn an_empty_store_needs_login() {
    let dir = scratch("empty-store");
    let store = store_at(&dir);
    let http = FakeHttp::new(|_, _| panic!("no POST"), |_, _| panic!("no GET"));
    let clock = FakeClock::new(NOW);
    let error = oauth::access_token(&store, &http, &clock, false).unwrap_err();
    assert_eq!(error.to_string(), "not signed in with ChatGPT; run `freehand login`");
    assert!(matches!(error, oauth::TokenError::NeedLogin(_)));
    let _ = fs::remove_dir_all(&dir);
}

// ================================================================================================================= //
// logout
// ================================================================================================================= //

fn revocable_store(dir: &PathBuf) -> Store {
    let store = store_at(dir);
    write_auth(
        &store,
        json!({
            "active": "sub-1",
            "accounts": {"sub-1": {
                "subject": "sub-1", "email": "a@example.com", "client_id": "issued-client-42",
                "ext_agent_host_id": HOST_ID, "access_token": "AT-1", "refresh_token": "RT-1",
                "id_token": "idt", "expires_at": NOW + 3_600.0, "plan_usage": true,
                "saved_at": "1970-01-01T00:16:40Z"
            }}
        }),
    );
    store
}

/// T-A23's happy half: the discovery endpoint names the revocation endpoint, the token is posted, then cleared.
#[test]
fn logout_revokes_then_clears_and_keeps_the_issued_client_id() {
    let dir = scratch("logout-revoked");
    let store = revocable_store(&dir);
    let http = FakeHttp::new(
        |url: &str, fields: &[(&str, String)]| {
            assert_eq!(url, "https://auth.openai.com/api/accounts/oauth/revoke");
            assert_eq!(token_exchange_fields(fields), ["token", "token_type_hint", "client_id"]);
            assert_eq!(field(fields, "token"), Some("RT-1"));
            assert_eq!(field(fields, "token_type_hint"), Some("refresh_token"));
            assert_eq!(field(fields, "client_id"), Some("issued-client-42"));
            Ok(json!({}))
        },
        |url: &str, _| {
            assert!(url.ends_with("/.well-known/openid-configuration"), "{url}");
            Ok(json!({"revocation_endpoint": "https://auth.openai.com/api/accounts/oauth/revoke"}))
        },
    );
    let clock = FakeClock::new(NOW);
    assert!(oauth::logout(&store, &http, &clock).unwrap());
    assert!(clock.sleeps().is_empty());
    let account = store.active().unwrap().unwrap();
    for cleared in ["access_token", "refresh_token", "id_token", "expires_at"] {
        assert!(account.get(cleared).is_none(), "{cleared} must be cleared");
    }
    assert_eq!(account.get("client_id").unwrap(), "issued-client-42");
    assert_eq!(account.get("subject").unwrap(), "sub-1");
    let _ = fs::remove_dir_all(&dir);
}

/// T-A23: three 5xx answers are retried with upstream's 1/2/3-second waits; the tokens are cleared anyway.
#[test]
fn logout_gives_up_after_three_server_errors_with_upstream_waits() {
    let dir = scratch("logout-500");
    let store = revocable_store(&dir);
    let http = FakeHttp::new(
        |_url: &str, _fields: &[(&str, String)]| Err(HttpError::status(500, "{}")),
        |_url: &str, _| Ok(json!({"revocation_endpoint": "https://auth.openai.com/revoke"})),
    );
    let clock = FakeClock::new(NOW);
    assert!(!oauth::logout(&store, &http, &clock).unwrap());
    assert_eq!(clock.sleeps(), vec![1.0, 2.0, 3.0]);
    assert_eq!(http.posts().len(), 3);
    assert_eq!(http.gets().len(), 3);
    let account = store.active().unwrap().unwrap();
    assert!(account.get("refresh_token").is_none());
    assert_eq!(account.get("client_id").unwrap(), "issued-client-42");
    let _ = fs::remove_dir_all(&dir);
}

/// T-A24: a 4xx means "not revocable", so it is not retried and nothing waits.
#[test]
fn logout_does_not_retry_a_4xx() {
    let dir = scratch("logout-4xx");
    let store = revocable_store(&dir);
    let http = FakeHttp::new(
        |_url: &str, _fields: &[(&str, String)]| Err(HttpError::status(400, "{}")),
        |_url: &str, _| Ok(json!({"revocation_endpoint": "https://auth.openai.com/revoke"})),
    );
    let clock = FakeClock::new(NOW);
    assert!(!oauth::logout(&store, &http, &clock).unwrap());
    assert_eq!(http.posts().len(), 1);
    assert!(clock.sleeps().is_empty());
    let _ = fs::remove_dir_all(&dir);
}

/// Nothing signed in: no requests, a successful no-op.
#[test]
fn logout_with_nothing_signed_in_does_nothing() {
    let dir = scratch("logout-empty");
    let store = store_at(&dir);
    let http = FakeHttp::new(|_, _| panic!("no POST"), |_, _| panic!("no GET"));
    let clock = FakeClock::new(NOW);
    assert!(oauth::logout(&store, &http, &clock).unwrap());
    assert!(!store.path().exists());
    let _ = fs::remove_dir_all(&dir);
}

// ================================================================================================================= //
// the command's printed contract
// ================================================================================================================= //

/// Build the deps for `login_chatgpt_with`; the caller owns `http`/`clock`/`rng`/`opener`/`notify`.
fn chatgpt_deps<'a>(
    http: &'a FakeHttp,
    clock: &'a FakeClock,
    rng: &'a ConstRng,
    opener: &'a dyn Fn(&str),
    notify: &'a dyn Fn(&str),
) -> Deps<'a> {
    Deps {
        http,
        clock,
        rng,
        open_browser: Some(opener),
        notify,
        timeout: Duration::from_secs(5),
        port: 0,
        new_account: false,
    }
}

/// The two stdout blocks of a first sign-in, exactly as `cmd_login` prints them (`cli.cmd_login`).
#[test]
fn the_login_command_prints_the_upstream_success_lines() {
    let dir = scratch("login-text");
    let store = store_at(&dir);
    let nonce = fixed_value();
    let http = FakeHttp::new(
        move |_url: &str, _fields: &[(&str, String)]| Ok(token("sub-1", "issued-client-42", &nonce, "a@example.com")),
        |url, _| panic!("GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let opener = |url: &str| {
        let redirect = param(url, "redirect_uri").unwrap();
        hit(
            &redirect,
            &[
                ("code", "CODE-1".to_string()),
                ("state", fixed_value()),
                ("client_id", "issued-client-42".to_string()),
            ],
        );
    };
    let notify = |_: &str| {};
    let deps = chatgpt_deps(&http, &clock, &rng, &opener, &notify);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = auth::login_chatgpt_with(&store, &deps, None, &mut out, &mut err).unwrap();
    assert_eq!(code, 0);
    assert!(err.is_empty());
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Signed in with ChatGPT as a@example.com.\n\
         \n\
         You're using your ChatGPT plan\n\
         Freehand's requests count toward your ChatGPT plan usage. You can cap Freehand's weekly share or check \
         your usage at https://chatgpt.com/settings/usage\n\
         \n\
         Using ChatGPT plan · Manage usage: https://chatgpt.com/settings/usage\n"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A sign-in without the plan scope prints the signed-in line, the explanation, and exits 1.
#[test]
fn a_sign_in_without_the_plan_scope_exits_1_after_the_signed_in_line() {
    let dir = scratch("login-no-plan");
    let store = store_at(&dir);
    let nonce = fixed_value();
    let http = FakeHttp::new(
        move |_url: &str, _fields: &[(&str, String)]| {
            let mut response = token("sub-1", "issued-client-42", &nonce, "a@example.com");
            response["scope"] = json!("openid profile email offline_access resource.invoke");
            Ok(response)
        },
        |url, _| panic!("GET {url}"),
    );
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let opener = |url: &str| {
        let redirect = param(url, "redirect_uri").unwrap();
        hit(
            &redirect,
            &[
                ("code", "CODE-1".to_string()),
                ("state", fixed_value()),
                ("client_id", "issued-client-42".to_string()),
            ],
        );
    };
    let notify = |_: &str| {};
    let deps = chatgpt_deps(&http, &clock, &rng, &opener, &notify);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = auth::login_chatgpt_with(&store, &deps, None, &mut out, &mut err).unwrap();
    assert_eq!(code, 1);
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("Signed in with ChatGPT as a@example.com.\n"), "{text}");
    assert!(
        text.contains("Plan usage was not granted, so Freehand cannot use your ChatGPT plan with this sign-in."),
        "{text}"
    );
    assert!(
        !text.contains("Using ChatGPT plan \u{b7}"),
        "the plan line is not printed on failure"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A failed sign-in is one stderr line and exit code 1; nothing lands in `auth.json`.
#[test]
fn a_failed_sign_in_is_one_stderr_line_and_exit_1() {
    let dir = scratch("login-failed");
    let store = store_at(&dir);
    let http = FakeHttp::new(|_, _| panic!("no exchange"), |_, _| panic!("GET"));
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: None,
        notify: &|_| {},
        timeout: Duration::from_millis(120),
        port: 0,
        new_account: false,
    };
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = auth::login_chatgpt_with(&store, &deps, None, &mut out, &mut err).unwrap();
    assert_eq!(code, 1);
    assert!(out.is_empty());
    assert_eq!(
        String::from_utf8(err).unwrap(),
        "Sign-in failed: timed out waiting for the browser sign-in\n"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A remote machine prints upstream's port-forwarding hint to stderr before the URL.
#[test]
fn the_remote_hint_goes_to_stderr_before_the_sign_in() {
    let dir = scratch("login-hint");
    let store = store_at(&dir);
    let http = FakeHttp::new(|_, _| panic!("no exchange"), |_, _| panic!("GET"));
    let clock = FakeClock::new(NOW);
    let rng = ConstRng(RNG_BYTE);
    let deps = Deps {
        http: &http,
        clock: &clock,
        rng: &rng,
        open_browser: None,
        notify: &|_| {},
        timeout: Duration::from_millis(120),
        port: 0,
        new_account: false,
    };
    let hint = "This is a remote machine: the sign-in ends at 127.0.0.1:1455 here.";
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = auth::login_chatgpt_with(&store, &deps, Some(hint), &mut out, &mut err).unwrap();
    assert_eq!(code, 1);
    let text = String::from_utf8(err).unwrap();
    assert!(text.starts_with(hint), "{text}");
    assert!(text.contains("Sign-in failed: "), "{text}");
    let _ = fs::remove_dir_all(&dir);
}

/// `logout_chatgpt_with` prints upstream's two different sentences depending on whether revocation worked.
#[test]
fn the_logout_command_prints_the_revocation_outcome() {
    let dir = scratch("logout-text");
    let store = revocable_store(&dir);
    let revoked_http = FakeHttp::new(
        |_url: &str, _fields: &[(&str, String)]| Ok(json!({})),
        |_url: &str, _| Ok(json!({"revocation_endpoint": "https://auth.openai.com/revoke"})),
    );
    let clock = FakeClock::new(NOW);
    let mut out = Vec::new();
    let code = auth::logout_chatgpt_with(&store, &revoked_http, &clock, &mut out).unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Signed out; the refresh token was revoked.\n"
    );

    let dir = scratch("logout-text-failed");
    let store = revocable_store(&dir);
    let failed_http = FakeHttp::new(
        |_url: &str, _fields: &[(&str, String)]| Err(HttpError::status(400, "{}")),
        |_url: &str, _| Ok(json!({"revocation_endpoint": "https://auth.openai.com/revoke"})),
    );
    let mut out = Vec::new();
    auth::logout_chatgpt_with(&store, &failed_http, &clock, &mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Signed out locally, but revocation could not be confirmed. To be sure, disconnect Freehand in ChatGPT \
         Settings > Security and login > Sign in with ChatGPT.\n"
    );

    let dir = scratch("logout-text-empty");
    let store = store_at(&dir);
    let mut out = Vec::new();
    auth::logout_chatgpt_with(&store, &failed_http, &clock, &mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "Not signed in.\n");
    let _ = fs::remove_dir_all(&dir);
}

/// `status` on an OAuth account needs no change: it already prints upstream's four facts. This pins it.
#[test]
fn status_reports_a_fresh_oauth_account_the_way_upstream_does() {
    let dir = scratch("status");
    let store = store_at(&dir);
    // A half-second of slack: `status` floors the remaining minutes, and reading the clock twice costs microseconds.
    signed_in(&store, wall_now() + 1_800.5);
    let (lines, code) = auth::status_lines(&store).unwrap();
    assert_eq!(lines[0], "Signed in with ChatGPT as a@example.com");
    assert_eq!(lines[1], auth::plan_line());
    assert!(lines[2].starts_with("Access token: valid for 30 min"), "{:?}", lines);
    assert_eq!(code, 0);
    let _ = fs::remove_dir_all(&dir);
}

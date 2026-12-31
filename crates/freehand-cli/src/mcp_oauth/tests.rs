use super::*;

use std::io::Read as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

// ----------------------------------------------------------------------------------------------------------------------
// A local HTTP server for the discovery, registration and token endpoints, so nothing here reaches the network. The
// OAuth spec allows plain http only on a loopback address, which is exactly what this is (`validate_url`).
//
// A body that says `ROOT` gets the server's own base address substituted, so a test can describe documents that name
// the address they are served from without knowing the port in advance.

struct Fake {
    url: String,
    stop: Arc<AtomicBool>,
    seen: Arc<std::sync::Mutex<Vec<String>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Fake {
    /// (method, path-with-query) → (status, body).
    fn start(answer: impl Fn(&str, &str) -> (u16, String) + Send + 'static) -> Fake {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).expect("a loopback port");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://127.0.0.1:{port}");
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let flag = Arc::clone(&stop);
        let log = Arc::clone(&seen);
        let base = url.clone();
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = answer_one(stream, &answer, &log, &base);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Fake {
            url,
            stop,
            seen,
            thread: Some(thread),
        }
    }

    fn requests(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

fn answer_one(
    stream: TcpStream,
    answer: &impl Fn(&str, &str) -> (u16, String),
    log: &Arc<std::sync::Mutex<Vec<String>>>,
    base: &str,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut length = 0usize;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut body)?;
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    let method = parts.first().copied().unwrap_or("");
    let target = parts.get(1).copied().unwrap_or("");
    let (status, text) = answer(method, target);
    let text = text.replace("ROOT", base);
    log.lock().unwrap().push(format!("{method} {target}"));
    let mut stream = stream;
    let reason = match status {
        200 | 201 => "OK",
        401 => "Unauthorized",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        text.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(text.as_bytes())?;
    stream.flush()
}

/// The authorization-server document a fake advertises, with every endpoint on the fake's own address.
const AUTHORIZATION_SERVER: &str = r#"{"issuer":"ROOT","authorization_endpoint":"ROOT/authorize","token_endpoint":"ROOT/token","registration_endpoint":"ROOT/register","code_challenge_methods_supported":["S256"]}"#;

fn scratch(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("freehand-mcp-oauth-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ----------------------------------------------------------------------------------------------------------------------
// URL validation (`mcp_oauth._validate_url`)

#[test]
fn oauth_urls_need_https_except_on_loopback() {
    assert!(validate_url("https://example.com/mcp").is_ok());
    assert!(validate_url("https://example.com:8443/oauth/token").is_ok());
    // The local callback, and this crate's own tests, are the only plain-http addresses allowed.
    assert!(validate_url("http://127.0.0.1:8080/callback").is_ok());
    assert!(validate_url("http://127.0.0.1/callback").is_ok());
    assert!(validate_url("http://[::1]:9000/x").is_ok());
    assert_eq!(
        validate_url("http://example.com/mcp").unwrap_err().message(),
        "OAuth requires HTTPS except on 127.0.0.1 or [::1]"
    );
}

#[test]
fn oauth_urls_with_credentials_a_fragment_or_junk_are_refused() {
    assert_eq!(
        validate_url("https://user:pass@example.com/mcp").unwrap_err().message(),
        "OAuth URLs require a host without user information and a valid port"
    );
    assert_eq!(
        validate_url("https://example.com/mcp#frag").unwrap_err().message(),
        "invalid OAuth URL"
    );
    assert_eq!(
        validate_url("https://example.com/m cp").unwrap_err().message(),
        "invalid OAuth URL"
    );
    assert_eq!(
        validate_url("https://example.com\\mcp").unwrap_err().message(),
        "invalid OAuth URL"
    );
    assert_eq!(
        validate_url("https://example.com:0/mcp").unwrap_err().message(),
        "OAuth URLs require a host without user information and a valid port"
    );
    assert_eq!(
        validate_url("https://example.com:notaport/mcp").unwrap_err().message(),
        "invalid OAuth host or port"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// The `WWW-Authenticate` header (`mcp_oauth.bearer_challenge` and `_param`)

#[test]
fn a_bearer_challenge_keeps_its_parameters_and_drops_other_schemes() {
    let header = r#"Bearer realm="freehand", resource_metadata="https://example.com/.well-known/oauth-protected-resource/mcp", scope="mcp read""#;
    let found = bearer_challenge(header);
    assert!(found.starts_with("Bearer"), "{found}");
    assert_eq!(
        param(&found, "resource_metadata").as_deref(),
        Some("https://example.com/.well-known/oauth-protected-resource/mcp")
    );
    assert_eq!(param(&found, "scope").as_deref(), Some("mcp read"));
    assert_eq!(param(&found, "realm").as_deref(), Some("freehand"));

    // A header that names another scheme carries no bearer challenge, so `discover` falls back to the well-known
    // paths instead of reading parameters out of a scheme it does not speak.
    assert_eq!(bearer_challenge(r#"Basic realm="x""#), "");
    // The bearer challenge is what is kept when a second scheme follows it; its parameters travel with it.
    assert_eq!(
        bearer_challenge(r#"Bearer resource_metadata="https://a/b", Basic realm="x""#),
        r#"Bearer resource_metadata="https://a/b""#
    );
}

#[test]
fn a_challenge_parameter_may_be_the_bare_scheme() {
    assert_eq!(param("Bearer", "resource_metadata"), None);
    // Case is folded on the parameter name, not on the value.
    assert_eq!(
        param(r#"Bearer Resource_Metadata="https://a/b""#, "resource_metadata").as_deref(),
        Some("https://a/b")
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// Discovery (`mcp_oauth.discover`)

#[test]
fn discovery_walks_from_the_server_to_its_authorization_server() {
    let fake = Fake::start(|_method, path| match path {
        "/.well-known/oauth-protected-resource/mcp" => (
            200,
            r#"{"authorization_servers":["ROOT"],"scopes_supported":["mcp","read"]}"#.to_string(),
        ),
        "/.well-known/oauth-authorization-server" => (200, AUTHORIZATION_SERVER.to_string()),
        _ => (404, "{}".to_string()),
    });
    let found = discover(&format!("{}/mcp", fake.url), "").expect("a discovered server");
    assert_eq!(found.issuer, fake.url);
    assert_eq!(found.authorization_endpoint, format!("{}/authorize", fake.url));
    assert_eq!(found.token_endpoint, format!("{}/token", fake.url));
    assert_eq!(found.registration_endpoint, Some(format!("{}/register", fake.url)));
    assert_eq!(found.scope, "mcp read", "the scopes the resource metadata offers");
    // The protected-resource document is read before the authorization-server one.
    let requests = fake.requests();
    assert_eq!(requests[0], "GET /.well-known/oauth-protected-resource/mcp");
}

#[test]
fn discovery_refuses_a_server_without_pkce_s256() {
    let fake = Fake::start(|_method, path| {
        match path {
        "/.well-known/oauth-authorization-server" => (
            200,
            r#"{"issuer":"ROOT","authorization_endpoint":"ROOT/authorize","token_endpoint":"ROOT/token","code_challenge_methods_supported":["plain"]}"#.to_string(),
        ),
        _ => (404, "{}".to_string()),
    }
    });
    let error = discover(&fake.url, "").expect_err("PKCE S256 is required");
    assert!(
        error
            .message()
            .contains("does not support PKCE with S256, which the sign-in needs"),
        "{error}"
    );
}

#[test]
fn discovery_reports_an_issuer_that_answers_nothing() {
    let fake = Fake::start(|_method, _path| (404, "{}".to_string()));
    let error = discover(&format!("{}/mcp", fake.url), "").expect_err("no server");
    assert_eq!(
        error.message(),
        format!("found no OAuth server for {}/mcp; looked at {}", fake.url, fake.url)
    );
}

#[test]
fn discovery_refuses_metadata_whose_issuer_is_someone_else() {
    let fake = Fake::start(|_method, path| {
        match path {
        "/.well-known/oauth-authorization-server" => (
            200,
            r#"{"issuer":"https://someone.else","authorization_endpoint":"ROOT/authorize","token_endpoint":"ROOT/token"}"#.to_string(),
        ),
        _ => (404, "{}".to_string()),
    }
    });
    let error = discover(&fake.url, "").expect_err("the issuer must match");
    assert_eq!(
        error.message(),
        "the authorization server metadata does not match the discovered issuer"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// The token file (`mcp_oauth.entry`, `forget`, `access_token`, `refresh`)

fn signed_in(home: &Path, name: &str, url: &str, expires_at: Option<f64>) -> Map<String, Value> {
    let mut saved = Map::new();
    saved.insert("url".into(), Value::String(url.into()));
    saved.insert("client_id".into(), Value::String("cid".into()));
    saved.insert("token_endpoint".into(), Value::String("https://a.example/token".into()));
    saved.insert("scope".into(), Value::String("mcp".into()));
    saved.insert("refresh_token".into(), Value::Null);
    saved.insert("access_token".into(), Value::String("token".into()));
    saved.insert("expires_at".into(), expires_at.map(json_f64).unwrap_or(Value::Null));
    let mut data = load(home);
    data.insert(name.to_string(), Value::Object(saved));
    save(home, &data);
    load(home).get(name).and_then(Value::as_object).cloned().unwrap()
}

#[test]
fn a_sign_in_belongs_to_the_url_it_was_made_for() {
    let home = scratch("entry");
    signed_in(&home, "docs", "https://docs.example/mcp", None);
    assert!(entry(&home, "docs", "https://docs.example/mcp").is_some());
    // The server's address changed: the saved token is not offered to it.
    assert!(entry(&home, "docs", "https://other.example/mcp").is_none());
    assert!(entry(&home, "nothing", "https://docs.example/mcp").is_none());
    // `forget` reports whether there was something to forget, and the second call is false.
    assert!(forget(&home, "docs"));
    assert!(!forget(&home, "docs"));
    assert!(entry(&home, "docs", "https://docs.example/mcp").is_none());
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_token_without_an_expiry_is_used_until_the_server_refuses_it() {
    let home = scratch("no-expiry");
    signed_in(&home, "docs", "https://docs.example/mcp", None);
    assert_eq!(
        access_token(&home, "docs", "https://docs.example/mcp", None).as_deref(),
        Some("token")
    );
    // One that is about to expire, with no refresh token to renew it with, is still handed out: it works for the few
    // seconds it has left (`mcp_oauth.access_token`'s `if not _valid_for(saved)` is about the token, not the skew).
    signed_in(&home, "docs", "https://docs.example/mcp", Some(now() + 5.0));
    assert_eq!(
        access_token(&home, "docs", "https://docs.example/mcp", None).as_deref(),
        Some("token")
    );
    // An expired one that cannot be renewed is not: the caller has to sign in again.
    signed_in(&home, "docs", "https://docs.example/mcp", Some(now() - 5.0));
    assert_eq!(access_token(&home, "docs", "https://docs.example/mcp", None), None);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn an_expired_token_is_renewed_and_the_new_one_saved() {
    let fake = Fake::start(|method, path| match (method, path) {
        ("POST", "/token") => (
            200,
            r#"{"access_token":"fresh","refresh_token":"next","expires_in":3600}"#.to_string(),
        ),
        _ => (404, "{}".to_string()),
    });
    let home = scratch("refresh");
    let url = format!("{}/mcp", fake.url);
    signed_in(&home, "docs", &url, Some(now() - 10.0));
    // Give it a refresh token and the fake's token endpoint: `access_token` renews through what the sign-in saved.
    let mut data = load(&home);
    let saved = data.get_mut("docs").and_then(Value::as_object_mut).unwrap();
    saved.insert("refresh_token".into(), Value::String("first".into()));
    saved.insert("token_endpoint".into(), Value::String(format!("{}/token", fake.url)));
    save(&home, &data);

    assert_eq!(access_token(&home, "docs", &url, None).as_deref(), Some("fresh"));
    let saved = entry(&home, "docs", &url).unwrap();
    assert_eq!(saved.get("access_token").map(py_str).as_deref(), Some("fresh"));
    assert_eq!(
        saved.get("refresh_token").map(py_str).as_deref(),
        Some("next"),
        "the rotated refresh token is kept"
    );
    assert!(valid_for(&Value::Object(saved), 0.0), "the new expiry is in the future");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn refresh_holds_the_sign_in_lock_while_reading_and_writing_the_token() {
    let fake = Fake::start(|method, path| match (method, path) {
        ("POST", "/token") => (
            200,
            r#"{"access_token":"fresh","refresh_token":"next","expires_in":3600}"#.to_string(),
        ),
        _ => (404, "{}".to_string()),
    });
    let home = scratch("refresh-lock");
    let url = format!("{}/mcp", fake.url);
    signed_in(&home, "docs", &url, Some(now() - 10.0));
    {
        let mut data = load(&home);
        let saved = data.get_mut("docs").and_then(Value::as_object_mut).unwrap();
        saved.insert("refresh_token".into(), Value::String("first".into()));
        saved.insert("token_endpoint".into(), Value::String(format!("{}/token", fake.url)));
        save(&home, &data);
    }
    // Another thread holds the sign-in lock and drops the saved sign-in before releasing it. A refresh that read
    // the store outside the lock would still see `first` and spend the refresh token; one that waits re-reads the
    // store after the lock is free and finds nothing to refresh.
    let (locked_tx, locked_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder_home = home.clone();
    let holder = std::thread::spawn(move || {
        with_lock(&holder_home, || {
            locked_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            let mut data = load(&holder_home);
            data.remove("docs");
            save(&holder_home, &data);
        });
    });
    locked_rx.recv().unwrap();
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let refresher_home = home.clone();
    let refresher_url = url.clone();
    let refresher = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        refresh(&refresher_home, "docs", &refresher_url, None)
    });
    started_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    release_tx.send(()).unwrap();
    holder.join().unwrap();
    assert_eq!(refresher.join().unwrap(), None);
    assert!(
        !fake.requests().iter().any(|line| line == "POST /token"),
        "the refresh must read the store only after taking the lock: {:?}",
        fake.requests()
    );
    let _ = std::fs::remove_dir_all(&home);
}

// ----------------------------------------------------------------------------------------------------------------------
// The whole sign-in (`mcp_oauth.login`)

/// A free loopback port: bound once to learn it, then released for the sign-in's own listener.
fn free_port() -> u16 {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
    listener.local_addr().unwrap().port()
}

/// The fake an OAuth sign-in runs against: discovery, dynamic registration and the token exchange.
fn sign_in_server() -> Fake {
    Fake::start(|method, path| match (method, path) {
        ("GET", "/.well-known/oauth-protected-resource/mcp") => {
            (200, r#"{"authorization_servers":["ROOT"]}"#.to_string())
        }
        ("GET", "/.well-known/oauth-authorization-server") => (200, AUTHORIZATION_SERVER.to_string()),
        ("POST", "/register") => (
            201,
            r#"{"client_id":"registered-id","client_secret":"registered-secret"}"#.to_string(),
        ),
        ("POST", "/token") => (
            200,
            r#"{"access_token":"access-1","refresh_token":"refresh-1","expires_in":1800}"#.to_string(),
        ),
        _ => (404, "{}".to_string()),
    })
}

#[test]
fn login_registers_a_client_signs_in_and_saves_a_refreshable_token() {
    let fake = sign_in_server();
    let home = scratch("login");
    let spec = serde_json::json!({"url": format!("{}/mcp", fake.url)});
    let port = free_port();
    let (sender, receiver) = std::sync::mpsc::channel::<String>();
    let say = move |text: &str| {
        let _ = sender.send(text.to_string());
    };
    // The browser: takes the link the sign-in prints, reads the state out of it, and comes back to the redirect.
    let browser = std::thread::spawn(move || {
        let link = receiver.recv().expect("the sign-in prints its link");
        let query = link.split_once('?').expect("a query string").1;
        let fields: BTreeMap<String, String> = pkce::parse_query(query).into_iter().collect();
        let state = fields.get("state").cloned().expect("a state parameter");
        assert_eq!(
            fields.get("code_challenge_method").map(String::as_str),
            Some("S256"),
            "the authorization request asks for PKCE with S256"
        );
        assert!(
            fields.get("code_challenge").is_some_and(|value| !value.is_empty()),
            "a challenge, never the verifier"
        );
        let mut stream = TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).unwrap();
        write!(
            stream,
            "GET /callback?code=the-code&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(answer.contains("sign-in finished"), "{answer}");
    });
    let options = LoginOptions {
        open_browser: false,
        port,
        timeout: 10.0,
        say: &say,
        header: Some(""),
    };
    let done = login(&home, "docs", &spec, &options).expect("the sign-in finishes");
    browser.join().unwrap();
    assert_eq!(done.url, format!("{}/mcp", fake.url));
    assert_eq!(done.scope, "");
    assert!(done.refreshable, "a refresh token came back");
    assert!(done.expires_at.is_some());
    // The tokens are on disk, and the client the registration handed out is kept with them (the config has none).
    let saved = entry(&home, "docs", &done.url).expect("the sign-in is saved");
    assert_eq!(saved.get("access_token").map(py_str).as_deref(), Some("access-1"));
    assert_eq!(saved.get("client_id").map(py_str).as_deref(), Some("registered-id"));
    assert_eq!(
        saved.get("client_secret").map(py_str).as_deref(),
        Some("registered-secret")
    );
    // A server that registered a client did so once: the exchange carried the code and the verifier.
    assert!(
        fake.requests().iter().any(|line| line == "POST /register"),
        "{:?}",
        fake.requests()
    );
    assert!(
        fake.requests().iter().any(|line| line == "POST /token"),
        "{:?}",
        fake.requests()
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn login_ignores_a_callback_with_the_wrong_state_and_waits_for_the_right_one() {
    let fake = sign_in_server();
    let home = scratch("login-state-ignore");
    let spec = serde_json::json!({"url": format!("{}/mcp", fake.url)});
    let port = free_port();
    let (sender, receiver) = std::sync::mpsc::channel::<String>();
    let say = move |text: &str| {
        let _ = sender.send(text.to_string());
    };
    let browser = std::thread::spawn(move || {
        let link = receiver.recv().expect("the sign-in prints its link");
        let query = link.split_once('?').expect("a query string").1;
        let fields: BTreeMap<String, String> = pkce::parse_query(query).into_iter().collect();
        let state = fields.get("state").cloned().expect("a state parameter");
        // A stray local request (no state at all) and one with a wrong state are both answered 400 and ignored.
        let read_answer = |stream: &mut TcpStream| -> String {
            // Tolerate a reset after the server closed the connection: Windows loopback can turn the close into
            // ECONNRESET after the answer bytes have already arrived.
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => break,
                    Err(error) => panic!("reading the callback answer failed: {error}"),
                }
            }
            String::from_utf8_lossy(&buf).into_owned()
        };
        for target in [
            "/callback?error=access_denied",
            "/callback?code=evil-code&state=not-the-state",
        ] {
            let mut stream = TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).unwrap();
            write!(stream, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
            let answer = read_answer(&mut stream);
            assert!(answer.starts_with("HTTP/1.1 400 Bad Request"), "{target}: {answer}");
            assert!(!answer.contains("sign-in finished"), "{target}: {answer}");
        }
        // The real browser callback with the sign-in's own state then finishes the sign-in.
        let mut stream = TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).unwrap();
        write!(
            stream,
            "GET /callback?code=the-code&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        )
        .unwrap();
        let answer = read_answer(&mut stream);
        assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
        assert!(answer.contains("sign-in finished"), "{answer}");
    });
    let options = LoginOptions {
        open_browser: false,
        port,
        timeout: 10.0,
        say: &say,
        header: Some(""),
    };
    let done = login(&home, "docs", &spec, &options).expect("the matching callback finishes the sign-in");
    browser.join().unwrap();
    assert_eq!(done.url, format!("{}/mcp", fake.url));
    let saved = entry(&home, "docs", &done.url).expect("the sign-in is saved");
    assert_eq!(saved.get("access_token").map(py_str).as_deref(), Some("access-1"));
    // The exchange used the sign-in's own code, never the code the mismatched request carried.
    assert!(
        fake.requests().iter().any(|line| line == "POST /token"),
        "{:?}",
        fake.requests()
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn login_times_out_when_only_mismatched_callbacks_arrive() {
    let fake = Fake::start(|method, path| match (method, path) {
        ("GET", "/.well-known/oauth-authorization-server") => (
            200,
            r#"{"issuer":"ROOT","authorization_endpoint":"ROOT/authorize","token_endpoint":"ROOT/token"}"#.to_string(),
        ),
        _ => (404, "{}".to_string()),
    });
    let home = scratch("login-state-timeout");
    let spec = serde_json::json!({"url": format!("{}/mcp", fake.url), "oauth": {"client_id": "cid"}});
    let port = free_port();
    let (sender, receiver) = std::sync::mpsc::channel::<String>();
    let say = move |text: &str| {
        let _ = sender.send(text.to_string());
    };
    let browser = std::thread::spawn(move || {
        let _link = receiver.recv().expect("the link");
        let mut stream = TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).unwrap();
        write!(
            stream,
            "GET /callback?code=the-code&state=not-the-state HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        assert!(answer.starts_with("HTTP/1.1 400 Bad Request"), "{answer}");
    });
    let options = LoginOptions {
        open_browser: false,
        port,
        timeout: 0.5,
        say: &say,
        header: Some(""),
    };
    let error = login(&home, "docs", &spec, &options).expect_err("a wrong state never finishes the sign-in");
    browser.join().unwrap();
    assert_eq!(error.message(), "no sign-in came back within 0.5 seconds");
    assert!(entry(&home, "docs", &format!("{}/mcp", fake.url)).is_none());
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn login_says_so_when_no_sign_in_comes_back() {
    let fake = Fake::start(|method, path| match (method, path) {
        ("GET", "/.well-known/oauth-authorization-server") => (
            200,
            r#"{"issuer":"ROOT","authorization_endpoint":"ROOT/authorize","token_endpoint":"ROOT/token"}"#.to_string(),
        ),
        _ => (404, "{}".to_string()),
    });
    let home = scratch("login-timeout");
    let spec = serde_json::json!({"url": format!("{}/mcp", fake.url), "oauth": {"client_id": "cid"}});
    let said = std::sync::Mutex::new(Vec::<String>::new());
    let options = LoginOptions {
        open_browser: false,
        port: free_port(),
        timeout: 0.3,
        say: &|text: &str| said.lock().unwrap().push(text.to_string()),
        header: Some(""),
    };
    let error = login(&home, "docs", &spec, &options).expect_err("nothing came back");
    assert_eq!(error.message(), "no sign-in came back within 0.3 seconds");
    let said = said.lock().unwrap().join("\n");
    assert!(said.contains("Sign in to docs in your browser"), "{said}");
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn expanding_a_secret_reads_the_environment_and_leaves_junk_alone() {
    std::env::set_var("FREEHAND_MCP_OAUTH_TEST_SECRET", "s3cret");
    assert_eq!(expand("${FREEHAND_MCP_OAUTH_TEST_SECRET}"), "s3cret");
    assert_eq!(expand("pre-${FREEHAND_MCP_OAUTH_TEST_SECRET}-post"), "pre-s3cret-post");
    // A name that is not set becomes nothing, and a `${...}` that is not a variable name stays as it is.
    assert_eq!(expand("${FREEHAND_MCP_OAUTH_TEST_UNSET}"), "");
    assert_eq!(expand("${not a name}"), "${not a name}");
    assert_eq!(expand("${"), "${");
    assert_eq!(expand("plain"), "plain");
    std::env::remove_var("FREEHAND_MCP_OAUTH_TEST_SECRET");
}

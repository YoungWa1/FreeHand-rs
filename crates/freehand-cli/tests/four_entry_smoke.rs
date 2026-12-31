//! `A-M9-01` four-entry smoke plus the `A-M7-02`/`A-M7-03` startup contract, over the real binaries.
//!
//! Every test runs the binary that cargo just built, against its own `$FREEHAND_HOME` and working directory, so
//! nothing here reads the developer's `~/.freehand`. A server a test starts is killed by the guard that owns its
//! pid even when an assertion fails half-way, and every window this file opens is its own child process, closed and
//! killed before the test returns.
//!
//! What each test is evidence for:
//!
//! * [`m7_startup_contract_background_line_loopback_and_token`] — `A-M7-02` first-line JSON, loopback address and
//!   token authentication; `A-M9-01` web entry (`GET /`, `/api/ping`, `/api/models`).
//! * [`m7_same_build_reuses_and_a_different_build_replaces`] — `A-M7-03`.
//! * [`entry_headless_answers_with_a_fake_provider`] — `A-M9-01` headless entry.
//! * [`entry_tui_runs_in_a_conpty_and_restores_the_screen`] — `A-M9-01` TUI entry, driven through the server's own
//!   ConPTY routes rather than a second copy of the ConPTY code.
//! * [`entry_desktop_window_opens_and_the_backend_outlives_it`] — `A-M9-01` desktop entry and `P0-SH-01..03`.
//!
//! Things a test cannot judge without a person are not faked: the desktop test skips with its reason on a machine
//! without an interactive desktop, and the file says which criterion stays manual.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

mod common;

use common::*;

// ----------------------------------------------------------------------------------------------------------------------
// Sandbox: one home, one working directory, one binary

struct Sandbox {
    base: PathBuf,
    home: PathBuf,
    work: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!("freehand-entry-{name}-{}-{nanos}", std::process::id()));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        // A fresh home would make `/api/models` sync the network catalogue on first paint (slow and
        // environment-dependent). One cached entry keeps these entry-point tests offline.
        std::fs::write(
            home.join("models.json"),
            "{\"fetched\": 9999999999, \"models\": {\"gpt-6.1-sol\": {}}}",
        )
        .unwrap();
        Sandbox { base, home, work }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_freehand"));
        command
            .env("FREEHAND_HOME", &self.home)
            .current_dir(&self.work)
            // The checkout this test runs in is itself a git repository: `git rev-parse` from the sandbox work
            // folder must stop at the sandbox's own parent (the ceiling), or the trust key resolves to that
            // repository's root and the TUI asks about a folder the test never set up.
            .env("GIT_CEILING_DIRECTORIES", &self.base)
            // A developer's environment must not change what these tests see.
            .env_remove("FREEHAND_WEB_BUILD")
            .env_remove("FREEHAND_WEB_IDLE_S")
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("FREEHAND_API_KEY");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("the freehand binary runs")
    }

    fn state_path(&self) -> PathBuf {
        self.home.join("web.json")
    }

    fn state(&self) -> Value {
        let raw = std::fs::read(self.state_path())
            .unwrap_or_else(|error| panic!("web.json at {}: {error}", self.state_path().display()));
        serde_json::from_slice(&raw).expect("web.json is JSON")
    }

    /// `config.json` is the person's settings; the TUI reads it for the trust decision.
    fn write_settings(&self, value: &Value) {
        std::fs::write(self.home.join("config.json"), serde_json::to_vec(value).unwrap()).expect("settings");
    }

    /// A session folder as an earlier run would leave it, so the workbench terminal route finds an owner.
    fn seed_session(&self, id: &str) -> PathBuf {
        let dir = self.home.join("sessions").join(id);
        std::fs::create_dir_all(dir.join("log")).unwrap();
        let cwd = self.work.to_string_lossy().replace('/', "\\");
        let body = json!({
            "id": id,
            "cwd": cwd,
            "project": cwd,
            "created": "2026-12-05T10:00:00+0800",
            "interactive": true,
            "title": "",
        });
        std::fs::write(dir.join("session.json"), serde_json::to_vec(&body).unwrap()).unwrap();
        std::fs::write(
            dir.join("config.json"),
            serde_json::to_vec(&json!({"model": "gpt-6.1-sol"})).unwrap(),
        )
        .unwrap();
        dir
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// Owns the pid of a server a test started; drop kills it (and its tree), so a failed assertion cannot leak one.
struct Server {
    pid: u32,
}

impl Server {
    fn of(state: &Value) -> Server {
        Server {
            pid: state["pid"].as_u64().expect("pid") as u32,
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if !process_alive(self.pid) {
            return;
        }
        kill_tree(self.pid);
    }
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        let output = Command::new("tasklist")
            .args(["/FI", &filter, "/FO", "CSV", "/NH"])
            .output();
        match output {
            Ok(output) => String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()),
            Err(_) => false,
        }
    }
    #[cfg(not(windows))]
    {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

fn kill_tree(pid: u32) {
    #[cfg(windows)]
    let status = Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    #[cfg(not(windows))]
    let status = Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = status;
}

// ----------------------------------------------------------------------------------------------------------------------
// A loopback HTTP client, enough for the routes these tests judge

#[derive(Debug)]
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn split_url(url: &str) -> (u16, String) {
    let rest = url.strip_prefix("http://127.0.0.1:").expect("loopback address");
    let (port, query) = rest.split_once('/').expect("a path and a query");
    let token = query
        .strip_prefix("?token=")
        .expect("the token is the first parameter")
        .to_string();
    (port.parse().expect("a numeric port"), token)
}

fn request(
    port: u16,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    cookie: Option<&str>,
    body: Option<&str>,
    timeout: Duration,
) -> Option<Reply> {
    let addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port);
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if let Some(token) = bearer {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if let Some(cookie) = cookie {
        request.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    if let Some(body) = body {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }
    stream.write_all(request.as_bytes()).ok()?;
    // Read headers, then exactly Content-Length bytes: the server may keep the connection alive even though the
    // request said `Connection: close`, and `read_to_end` would then wait for the test's timeout.
    let mut raw = Vec::new();
    let mut chunk = [0u8; 65536];
    loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&chunk[..read]);
        let delimiter = *b"\x0d\x0a\x0d\x0a";
        if let Some(start) = raw.windows(4).position(|window| window == delimiter) {
            let head = String::from_utf8_lossy(&raw[..start + 4]).to_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok());
            if let Some(length) = length {
                if raw.len() >= start + 4 + length {
                    break;
                }
            }
        }
    }
    parse_reply(&raw)
}

fn parse_reply(raw: &[u8]) -> Option<Reply> {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let mut lines = head.lines();
    let status = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let headers = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_string(), value.trim().to_string()))
        })
        .collect();
    Some(Reply {
        status,
        headers,
        body: body.to_string(),
    })
}

/// `GET /api/ping` with the token, as the shell does before it trusts the URL.
fn ping(url: &str) -> Value {
    let (port, token) = split_url(url);
    let reply = request(
        port,
        "GET",
        "/api/ping",
        Some(&token),
        None,
        None,
        Duration::from_secs(5),
    )
    .expect("ping answered");
    assert_eq!(reply.status, 200, "ping body: {}", reply.body);
    serde_json::from_str(&reply.body).expect("ping is JSON")
}

fn wait_for_ping(url: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let (port, token) = split_url(url);
        if let Some((200, body)) = request(
            port,
            "GET",
            "/api/ping",
            Some(&token),
            None,
            None,
            Duration::from_secs(3),
        )
        .map(|reply| (reply.status, reply.body))
        {
            return serde_json::from_str(&body).expect("ping is JSON");
        }
        assert!(Instant::now() < deadline, "no ping answer at {url}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// A-M7-02 and the web entry of A-M9-01

fn skip_without_dependency(test: &str, reason: &str) {
    // One policy for every optional dependency (F97): skip loudly by default, fail when FREEHAND_REQUIRE_DEPS=1
    // asks for a run where every test really executes.
    if std::env::var_os("FREEHAND_REQUIRE_DEPS").is_some() {
        panic!("{test}: {reason} (FREEHAND_REQUIRE_DEPS is set)");
    }
    eprintln!("SKIP {test}: {reason}");
}

#[test]
fn m7_startup_contract_background_line_loopback_and_token() {
    let sandbox = Sandbox::new("m7-contract");
    let started = Instant::now();
    let output = sandbox.run(&["web", "--background"]);
    let startup = started.elapsed();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // `A-M7-02` first line: exactly one line, and it is the JSON the shell parses.
    let text = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        text.lines().count(),
        1,
        "the first line must be the only line: {text:?}"
    );
    let line: Value = serde_json::from_str(text.trim()).expect("the first line is JSON");
    let url = line["url"].as_str().expect("url");
    assert!(url.starts_with("http://127.0.0.1:"), "loopback address: {url}");
    assert!(url.contains("token="), "the URL carries the token: {url}");
    assert_eq!(line["reused"], false);
    assert_eq!(line["stale"], false);
    assert_eq!(line["version"], freehand_core::APP_VERSION);

    // `web.json` is the rendezvous the shell and `--stop` read.
    let state = sandbox.state();
    let _server = Server::of(&state);
    assert_eq!(state["url"].as_str().unwrap(), url);
    let build = state["build"].as_str().expect("build");
    assert_eq!(build.len(), 16, "a truncated hash, as upstream: {build}");
    assert!(build.chars().all(|c| c.is_ascii_hexdigit()));
    let token = state["token"].as_str().expect("token");
    assert_eq!(token.len(), 32, "secrets.token_urlsafe(24): {token}");
    assert!(token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));

    // `A-M7-02` token check: the token from `web.json` is what the server accepts.
    let (port, _) = split_url(url);
    let answer = ping(url);
    assert_eq!(answer["pid"].as_u64().unwrap(), state["pid"].as_u64().unwrap());
    assert_eq!(answer["build"], *build);
    assert_eq!(answer["version"], freehand_core::APP_VERSION);

    // No credential, and a wrong credential, are both refused: the port alone is not a way in.
    for (label, bearer) in [("anonymous", None), ("wrong token", Some("not-the-token"))] {
        let reply =
            request(port, "GET", "/api/ping", bearer, None, None, Duration::from_secs(5)).expect("refusal answered");
        assert_eq!(
            reply.status, 403,
            "{label} must be refused, got {}: {}",
            reply.status, reply.body
        );
    }

    // `A-M9-01` web entry: the page and the two JSON routes the shell's first paint needs.
    // 0.1.4: the printed address serves the page itself; `web/auth.js` keeps the token and strips it from the URL.
    let boot = request(
        port,
        "GET",
        &format!("/?token={token}"),
        None,
        None,
        None,
        Duration::from_secs(5),
    )
    .expect("bootstrap answered");
    assert_eq!(boot.status, 200, "the bootstrap URL serves the page: {}", boot.body);
    assert!(boot.header("set-cookie").is_none(), "0.1.4 keeps no ambient cookie");
    assert!(
        boot.body.contains("<title>FreeHand-rs</title>"),
        "the page is the real one"
    );

    let models = request(
        port,
        "GET",
        "/api/models",
        Some(token),
        None,
        None,
        Duration::from_secs(60),
    )
    .expect("models answered");
    assert_eq!(models.status, 200, "models body: {}", models.body);
    let models: Value = serde_json::from_str(&models.body).expect("/api/models is JSON");
    assert!(
        models["models"].is_array(),
        "/api/models carries the catalogue: {models}"
    );
    assert!(
        models.get("current").is_some(),
        "/api/models names the starting model: {models}"
    );

    // `A-M7-02` loopback: the listening socket is on 127.0.0.1 only. A connection through this machine's own LAN
    // address must not be accepted (the OS refusing or silently dropping both count).
    if let Some(address) = non_loopback_address() {
        let target = SocketAddr::new(std::net::IpAddr::V4(address), port);
        let refused = TcpStream::connect_timeout(&target, Duration::from_millis(700)).is_err();
        assert!(
            refused,
            "the server must not answer on {address}:{port}, only on loopback"
        );
    }

    // `A-M7-02` "no ping polling" is about the *wait* for a new daemon: web.rs waits on `web.json` plus the child
    // staying alive, never on repeated pings. Externally that shows up as a startup that does not run into ping
    // timeouts, so the bound is the observable half; the code path itself is cited in the task report.
    assert!(
        startup < Duration::from_secs(20),
        "a fresh start took {startup:?}; that is a poll loop, not a file wait"
    );

    assert!(sandbox.run(&["web", "--stop"]).status.success());
    assert!(!sandbox.state_path().exists(), "--stop removes web.json");
}

/// This machine's own LAN address, or `None` when it only has loopback (a container, an offline laptop).
fn non_loopback_address() -> Option<Ipv4Addr> {
    // `connect` on UDP sends nothing; it only makes the routing table pick a source address.
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(address) if !address.is_loopback() => Some(address),
        _ => None,
    }
}

#[test]
fn m7_same_build_reuses_and_a_different_build_replaces() {
    let sandbox = Sandbox::new("m7-reuse");
    let first = sandbox.run(&["web", "--background"]);
    assert!(
        first.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let state = sandbox.state();
    let _first_server = Server::of(&state);
    let first_pid = state["pid"].as_u64().unwrap();
    let first_url = state["url"].as_str().unwrap().to_string();

    // A-M7-03, same-build half: the running server is adopted, not restarted.
    let second = sandbox.run(&["web", "--background"]);
    assert!(second.status.success());
    let line: Value = serde_json::from_str(String::from_utf8_lossy(&second.stdout).trim()).expect("JSON");
    assert_eq!(line["reused"], true);
    assert_eq!(line["stale"], false);
    assert_eq!(line["url"].as_str().unwrap(), first_url);
    assert_eq!(sandbox.state()["pid"].as_u64().unwrap(), first_pid);

    // A-M7-03, different-build half: the old idle server is replaced and the old process is gone.
    let third = sandbox
        .command()
        .env("FREEHAND_WEB_BUILD", "entry-smoke-other-build")
        .args(["web", "--background"])
        .output()
        .expect("third start runs");
    assert!(
        third.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&third.stderr)
    );
    let line: Value = serde_json::from_str(String::from_utf8_lossy(&third.stdout).trim()).expect("JSON");
    assert_eq!(line["reused"], false);
    assert_ne!(line["url"].as_str().unwrap(), first_url);
    let state = sandbox.state();
    let _second_server = Server::of(&state);
    assert_eq!(state["build"], "entry-smoke-other-build");
    assert_ne!(state["pid"].as_u64().unwrap(), first_pid);
    let deadline = Instant::now() + Duration::from_secs(10);
    while process_alive(first_pid as u32) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!process_alive(first_pid as u32), "the replaced server is gone");
    assert_eq!(
        wait_for_ping(line["url"].as_str().unwrap())["build"],
        "entry-smoke-other-build"
    );
}

// ----------------------------------------------------------------------------------------------------------------------
// The headless entry (A-M9-01) against a loopback provider, never a real API

/// A loopback model endpoint that answers every request with `body`.
fn fake_provider(body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut raw = Vec::new();
            let mut chunk = [0u8; 4096];
            // Read the head and body; the reply does not depend on either.
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        raw.extend_from_slice(&chunk[..read]);
                        if let Some(end) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&raw[..end]).to_string();
                            let length = head
                                .lines()
                                .find_map(|line| {
                                    let (key, value) = line.split_once(':')?;
                                    key.eq_ignore_ascii_case("content-length")
                                        .then(|| value.trim().parse::<usize>().ok())
                                        .flatten()
                                })
                                .unwrap_or(0);
                            if raw.len() >= end + 4 + length {
                                break;
                            }
                        }
                    }
                }
            }
            let payload = body.as_bytes();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n",
                payload.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(payload);
            let _ = stream.flush();
        }
    });
    format!("http://127.0.0.1:{port}/v1")
}

#[test]
fn entry_headless_answers_with_a_fake_provider() {
    let sandbox = Sandbox::new("headless");
    let api_base = fake_provider(completed_reply("smoke from the fake provider"));
    let output = sandbox.run(&["-p", "say hello", "--api-base", &api_base]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        "smoke from the fake provider\n"
    );
    // The run left an auditable session behind, which is the headless entry's contract.
    let sessions = sandbox.home.join("sessions");
    let dirs: Vec<PathBuf> = std::fs::read_dir(&sessions)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(dirs.len(), 1, "one session directory");
    assert!(dirs[0].join("log").join("result.md").is_file());
}

// ----------------------------------------------------------------------------------------------------------------------
// The TUI entry (A-M9-01): the real `freehand` inside the server's own ConPTY, over its terminal routes
//
// Reusing the server's ConPTY routes is deliberate: `freehand-server/src/pty.rs` is the one ConPTY implementation in
// this repository, and driving it from the CLI test would otherwise mean copying 150 lines of `unsafe` Win32. The
// sequence here is exactly what the page does — start a terminal, type into it, poll what the screen shows — so the
// evidence is "the TUI ran in a real pseudo-terminal", and a machine where ConPTY is unavailable skips with a reason.

const TUI_SESSION: &str = "20261205-100000-tuismk";

fn post_action(port: u16, token: &str, action: Value) -> (u16, Value) {
    let body = serde_json::to_string(&action).expect("action body");
    let reply = request(
        port,
        "POST",
        "/api/workbench/terminal",
        Some(token),
        None,
        Some(&body),
        Duration::from_secs(10),
    )
    .expect("terminal action answered");
    let value = serde_json::from_str(&reply.body).unwrap_or(Value::Null);
    (reply.status, value)
}

fn poll_terminals(port: u16, token: &str, after: i64) -> Value {
    let path = format!("/api/workbench/terminals?session={TUI_SESSION}&after={after}");
    let reply = request(port, "GET", &path, Some(token), None, None, Duration::from_secs(5)).expect("poll answered");
    assert_eq!(reply.status, 200, "poll: {}", reply.body);
    serde_json::from_str(&reply.body).expect("poll is JSON")
}

fn screen_text(poll: &Value) -> String {
    poll["items"][0]["output"].as_str().unwrap_or("").to_string()
}

#[test]
fn entry_tui_runs_in_a_conpty_and_restores_the_screen() {
    let sandbox = Sandbox::new("tui");
    sandbox.seed_session(TUI_SESSION);
    // Trust the working directory up front: otherwise the TUI asks on the cooked terminal and this test would have
    // to answer a question a person normally answers. The key is the CLI's own `path_text`: no `\\?\` prefix.
    let project = std::fs::canonicalize(&sandbox.work).unwrap_or_else(|_| sandbox.work.clone());
    let project = project.to_string_lossy().replace('/', "\\");
    let project = project.strip_prefix(r"\\?\").unwrap_or(&project).to_string();
    sandbox.write_settings(&json!({"projects": {project: "trusted"}}));

    let mut server_cmd = sandbox.command();
    #[cfg(windows)]
    server_cmd.env("SHELL", r"C:\Windows\System32\cmd.exe");
    #[cfg(not(windows))]
    server_cmd.env("SHELL", "/bin/sh");
    let started = server_cmd
        .args(["web", "--background"])
        .output()
        .expect("the freehand binary runs");
    assert!(
        started.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&started.stderr)
    );
    let state = sandbox.state();
    let _server = Server::of(&state);
    let url = state["url"].as_str().unwrap();
    let (port, token) = split_url(url);

    let exe = env!("CARGO_BIN_EXE_freehand");
    let (status, value) = post_action(
        port,
        &token,
        json!({"action": "start", "session": TUI_SESSION, "command": format!("\"{exe}\""), "name": "tui"}),
    );
    if status != 200 {
        // A machine without a usable ConPTY (old Windows, a container) cannot judge this entry; say why and stop.
        skip_without_dependency(
            "entry_tui_runs_in_a_conpty_and_restores_the_screen",
            &format!("terminal start answered {status}: {value}"),
        );
        return;
    }
    let id = value["id"].as_str().expect("a terminal id").to_string();

    // The full-screen interface announces itself with its footer. ConPTY keeps its own alternate buffer and does not
    // forward the application's `?1049h`, so the footer (drawn only by the full-screen frame) is what this terminal
    // can observe. The transcript is read from a cursor: the interface redraws constantly, and reading `after=0`
    // every time would only ever show the newest scrollback.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut cursor = 0i64;
    let mut session_screen = String::new();
    loop {
        let poll = poll_terminals(port, &token, cursor);
        session_screen.push_str(&screen_text(&poll));
        cursor = poll["items"][0]["cursor"].as_i64().unwrap_or(cursor);
        if session_screen.contains("for shortcuts") {
            break;
        }
        assert!(
            poll["items"][0]["exit"].is_null(),
            "the TUI exited before the full screen: {:?}",
            tail(&session_screen)
        );
        assert!(
            Instant::now() < deadline,
            "the TUI never drew its full screen (cursor={cursor}, full={:?})",
            session_screen
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    // `/quit` is the interface's own exit command; the driver leaves the full screen while restoring, and the last
    // thing it prints is the goodbye line back in the shell's scrollback. The terminal itself is that shell, which
    // stays at its prompt, so the observable is the goodbye line, not the shell's exit code.
    let (status, value) = post_action(
        port,
        &token,
        json!({"action": "input", "session": TUI_SESSION, "id": id, "text": "/quit\r"}),
    );
    assert_eq!(status, 200, "input: {value}");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut poll = poll_terminals(port, &token, cursor);
    session_screen.push_str(&screen_text(&poll));
    cursor = poll["items"][0]["cursor"].as_i64().unwrap_or(cursor);
    while !session_screen.contains("Session saved") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        poll = poll_terminals(port, &token, cursor);
        session_screen.push_str(&screen_text(&poll));
        cursor = poll["items"][0]["cursor"].as_i64().unwrap_or(cursor);
    }
    assert!(
        session_screen.contains("Session saved"),
        "the terminal is restored with the goodbye line; screen: {:?}",
        tail(&session_screen)
    );
    // The shell prompt is back after the goodbye line, which is what "restored" means at the terminal level.
    // 0.2.0 (`terminals.windows_shell`): on Windows the shell is `$SHELL` when it is bash/zsh/sh, so the prompt
    // is Git Bash's `$ ` there and cmd's `>` only when no other shell is configured. Give the shell the same
    // polling window as the goodbye line: after a `$SHELL` switch the prompt can take a few hundred milliseconds
    // to come back, and asserting on the first frame that holds the goodbye line raced it.
    let prompt_back = |screen: &str| {
        let after = screen.split("Session saved").nth(1).unwrap_or("");
        after.contains('>') || after.contains('$')
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !prompt_back(&session_screen) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        poll = poll_terminals(port, &token, cursor);
        session_screen.push_str(&screen_text(&poll));
        cursor = poll["items"][0]["cursor"].as_i64().unwrap_or(cursor);
    }
    assert!(
        prompt_back(&session_screen),
        "the shell prompt follows the restored screen; screen: {:?}",
        tail(&session_screen)
    );
    // The interactive run kept its session on disk, which is what the TUI entry is for.
    assert!(sandbox
        .home
        .join("sessions")
        .join(TUI_SESSION)
        .join("session.json")
        .is_file());

    let _ = post_action(
        port,
        &token,
        json!({"action": "close", "session": TUI_SESSION, "id": id}),
    );
    assert!(sandbox.run(&["web", "--stop"]).status.success());
}

/// The last few hundred characters of a screen, for a failure message that does not flood the log.
fn tail(text: &str) -> String {
    let start = text.len().saturating_sub(600);
    text[start..].replace('\u{1b}', "ESC")
}

// ----------------------------------------------------------------------------------------------------------------------
// The desktop entry (A-M9-01) and P0-SH-01..03, when this machine has the artifact and an interactive desktop
//
// The shell is this test's own child process: it is started with a private `$FREEHAND_HOME`, only its own window is
// asked to close, and it is killed on every failure path. A machine with no shell binary, or with no interactive
// desktop session (a service, session 0, a machine already running another copy for a person), skips with its
// reason instead of failing — that is the "graceful skip" this task asks for, not a fake pass.

/// The shell binary this checkout already built, or `None` with the command that would build it.
fn desktop_exe() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("FREEHAND_DESKTOP_EXE") {
        let path = PathBuf::from(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(format!("FREEHAND_DESKTOP_EXE={} is not a file", path.display()))
        };
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    // Prefer the Medium-tree copies (CARGO_TARGET_DIR); launching Electron from the Low-integrity checkout on
    // this machine crashes with 0x80000003 before the window appears.
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") {
        candidates.push(
            PathBuf::from(dir)
                .join("electron-app")
                .join("win-unpacked")
                .join("freehand-desktop.exe"),
        );
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("fh-target")
                .join("electron-app")
                .join("win-unpacked")
                .join("freehand-desktop.exe"),
        );
    }
    for relative in [
        "desktop/dist-app/win-unpacked/freehand-desktop.exe",
        "dist/FreeHand-portable/freehand-desktop.exe",
    ] {
        candidates.push(root.join(relative));
    }
    for path in candidates {
        if path.is_file() {
            return Ok(path);
        }
    }
    Err(format!(
        "no desktop artifact at {}; build one with `pwsh -File desktop/scripts/build-desktop.ps1` \
         (then `pwsh -File desktop/scripts/package-exe.ps1` for dist/)",
        root.display()
    ))
}

/// The Rust runtime for a development shell checked out from this repository (the shell also honours FREEHAND_BIN).
fn desktop_runtime_exe() -> Result<PathBuf, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let mut roots = vec![root.join("target").join("release"), root.join("target").join("debug")];
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") {
        let dir = PathBuf::from(dir);
        roots.push(dir.join("release"));
        roots.push(dir.join("debug"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(&local).join("fh-target").join("release"));
        roots.push(PathBuf::from(&local).join("fh-target").join("debug"));
    }
    for dir in roots {
        for name in ["freehand-rs.exe", "freehand.exe"] {
            let path = dir.join(name);
            if path.is_file() {
                return Ok(path);
            }
        }
    }
    Err("no freehand-rs runtime built".to_string())
}

/// Run PowerShell and return whether it succeeded plus trimmed stdout.
#[cfg(windows)]
fn powershell(script: &str) -> Option<(bool, String)> {
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()?;
    Some((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).trim().to_string(),
    ))
}

/// Windows only, and only when a person's desktop can host a window: session 0 cannot, and an already-running copy
/// belongs to a person.
#[cfg(windows)]
fn desktop_session_available() -> Result<(), String> {
    let interactive = powershell("[Environment]::UserInteractive")
        .map(|(_, text)| text.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    if !interactive {
        return Err("no interactive desktop session ([Environment]::UserInteractive is not True)".to_string());
    }
    let running =
        powershell("(Get-Process -Name freehand-desktop -ErrorAction SilentlyContinue | Measure-Object).Count")
            .map(|(_, text)| text.trim().parse::<usize>().unwrap_or(0))
            .unwrap_or(0);
    if running > 0 {
        return Err(format!(
            "{running} freehand-desktop process(es) already running; not disturbing them"
        ));
    }
    Ok(())
}

/// Whether a desktop-shell exit means "this machine has no window station Electron can use to open a window"
/// rather than a shell failure. On Windows that is the Chromium startup abort `0x80000003` (a breakpoint raised
/// before any window exists); it is what an automation/CI session with `UserInteractive=True` but no usable
/// desktop produces. Anything else is a real failure and must fail the test.
fn electron_cannot_open_a_window(status: &std::process::ExitStatus) -> bool {
    status.code() == Some(0x8000_0003u32 as i32)
}

#[test]
fn entry_desktop_window_opens_and_the_backend_outlives_it() {
    let exe = match desktop_exe() {
        Ok(path) => path,
        Err(reason) => {
            skip_without_dependency("entry_desktop_window_opens_and_the_backend_outlives_it", &reason);
            return;
        }
    };
    #[cfg(not(windows))]
    {
        let _ = exe;
        skip_without_dependency(
            "entry_desktop_window_opens_and_the_backend_outlives_it",
            "windows-only shell",
        );
        return;
    }
    #[cfg(windows)]
    {
        if let Err(reason) = desktop_session_available() {
            skip_without_dependency("entry_desktop_window_opens_and_the_backend_outlives_it", &reason);
            return;
        }
        let sandbox = Sandbox::new("desktop");
        let mut command = Command::new(&exe);
        command
            .env("FREEHAND_HOME", &sandbox.home)
            .current_dir(&sandbox.work)
            .env_remove("FREEHAND_WEB_BUILD")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Ok(runtime) = desktop_runtime_exe() {
            command.env("FREEHAND_BIN", runtime);
        }
        let child = command.spawn().expect("the desktop shell starts");
        let mut _guard = ChildGuard(child);
        let pid = _guard.0.id();

        // P0-SH-01: a window appears, and it is the shell's own window with a FreeHand title.
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut title = String::new();
        while Instant::now() < deadline {
            if let Ok(Some(status)) = _guard.0.try_wait() {
                // An automation/CI session can report UserInteractive=True yet have no window station Electron can
                // create a window on: Chromium then aborts at startup with the breakpoint exception 0x80000003
                // before any window exists. That is the machine, not the shell — skip with the reason instead of
                // failing (the same policy as the other optional-dependency skips; FREEHAND_REQUIRE_DEPS=1 turns it
                // back into a failure). Any other exit code stays a failure.
                if electron_cannot_open_a_window(&status) {
                    skip_without_dependency(
                        "entry_desktop_window_opens_and_the_backend_outlives_it",
                        &format!(
                            "the desktop shell exited with {status} before showing a window (no usable desktop \
                             session for Electron on this machine)"
                        ),
                    );
                    return;
                }
                panic!("the desktop shell exited with {status} before showing a window");
            }
            title = powershell(&format!(
                "(Get-Process -Id {pid} -ErrorAction SilentlyContinue).MainWindowTitle"
            ))
            .map(|(_, text)| text)
            .unwrap_or_default();
            if !title.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        assert!(
            !title.is_empty(),
            "P0-SH-01: no window title appeared within 60s (pid {pid}, shell {})",
            exe.display()
        );
        assert!(
            title.to_ascii_lowercase().contains("freehand"),
            "P0-SH-01: the window title is a FreeHand title, got {title:?}"
        );

        // P0-SH-02: the page's backend is a real process recorded in web.json, and it answers with that pid/build.
        let state_deadline = Instant::now() + Duration::from_secs(60);
        while !sandbox.state_path().is_file() && Instant::now() < state_deadline {
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(
            sandbox.state_path().is_file(),
            "the shell started a backend and it wrote web.json"
        );
        let state = sandbox.state();
        let _server = Server::of(&state);
        let url = state["url"].as_str().expect("url").to_string();
        let answer = wait_for_ping(&url);
        assert_eq!(
            answer["pid"].as_u64().unwrap(),
            state["pid"].as_u64().unwrap(),
            "P0-SH-02: the ping is real"
        );
        assert_eq!(
            answer["build"], state["build"],
            "P0-SH-02: the page loads this exact backend build"
        );

        // P0-SH-03: closing the window does not kill the backend. Since 0.2.2 Windows closes to the tray
        // (Ctrl+Q / tray menu quits completely), so the window disappears while the shell and backend stay alive.
        let closed = powershell(&format!(
            "(Get-Process -Id {pid} -ErrorAction SilentlyContinue).CloseMainWindow()"
        ))
        .map(|(_, text)| text.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
        assert!(closed, "P0-SH-03: the shell's own window accepted the close request");
        let hidden_deadline = Instant::now() + Duration::from_secs(15);
        let mut window_hidden = false;
        while Instant::now() < hidden_deadline {
            let title = powershell(&format!(
                "(Get-Process -Id {pid} -ErrorAction SilentlyContinue).MainWindowTitle"
            ))
            .map(|(_, text)| text)
            .unwrap_or_default();
            if title.trim().is_empty() {
                window_hidden = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(window_hidden, "P0-SH-03: the window left the desktop after close");
        assert!(
            _guard.0.try_wait().is_ok_and(|status| status.is_none()),
            "P0-SH-03: the shell stays in the tray instead of exiting (0.2.2 close-to-tray)"
        );
        let after = wait_for_ping(&url);
        assert_eq!(
            after["pid"].as_u64().unwrap(),
            state["pid"].as_u64().unwrap(),
            "P0-SH-03: same backend pid"
        );
        assert!(
            process_alive(state["pid"].as_u64().unwrap() as u32),
            "P0-SH-03: the backend is still alive"
        );

        // The shell leaves its daemon behind on purpose; this test owns it and stops it.
        let stopped = sandbox.run(&["web", "--stop"]);
        assert!(
            stopped.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&stopped.stderr)
        );
    }
}

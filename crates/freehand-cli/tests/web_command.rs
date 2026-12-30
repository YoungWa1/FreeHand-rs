//! M7 acceptance for `freehand web`: the contract the desktop shell is written against.
//!
//! Every test runs the real binary against its own `$FREEHAND_HOME`, so nothing reads the developer's `~/.freehand`
//! and no two tests share a `web.json`. A server started here is killed by the guard that owns its pid even when the
//! test fails half-way through, so the suite never leaves an orphan — a leaked daemon would hold a port and make the
//! next run flaky, which is exactly the kind of thing this file exists to prevent.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

// ----------------------------------------------------------------------------------------------------------------------
// Sandbox and process guards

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
        let base = std::env::temp_dir().join(format!("freehand-web-{name}-{}-{nanos}", std::process::id()));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        Sandbox { base, home, work }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_freehand"));
        command
            .env("FREEHAND_HOME", &self.home)
            .current_dir(&self.work)
            // The daemon must not inherit a build id a developer happened to export.
            .env_remove("FREEHAND_WEB_BUILD")
            .env_remove("FREEHAND_WEB_IDLE_S");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("the freehand binary runs")
    }

    fn state_path(&self) -> PathBuf {
        self.home.join("web.json")
    }

    fn state(&self) -> Value {
        let raw = match std::fs::read(self.state_path()) {
            Ok(raw) => raw,
            Err(error) => {
                let log = std::fs::read_to_string(self.home.join("web.log")).unwrap_or_default();
                panic!("web.json exists: {error}; home={} log={log}", self.home.display())
            }
        };
        serde_json::from_slice(&raw).expect("web.json is JSON")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// Owns the pid of a server a test started; drop kills it, so a failed assertion cannot leak a daemon.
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
        if !freehand_process(self.pid) {
            return;
        }
        #[cfg(windows)]
        let killed = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &self.pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        #[cfg(not(windows))]
        let killed = Command::new("kill")
            .args(["-KILL", &self.pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = killed;
    }
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// A tiny loopback client: the ping the desktop shell makes before it trusts the address.

fn split_url(url: &str) -> (u16, String) {
    let rest = url.strip_prefix("http://127.0.0.1:").expect("loopback address");
    let (port, query) = rest.split_once('/').expect("a path and a query");
    let token = query
        .strip_prefix("?token=")
        .expect("the token is the first query parameter")
        .to_string();
    (port.parse().expect("a numeric port"), token)
}

fn http(port: u16, method: &str, path: &str, token: &str) -> Option<(u16, String)> {
    let addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port);
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    stream.set_write_timeout(Some(Duration::from_secs(3))).ok()?;
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
         Authorization: Bearer {token}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.lines().next()?.split(' ').nth(1)?.parse().ok()?;
    Some((status, body.to_string()))
}

fn wait_for_ping(url: &str) -> Value {
    let (port, token) = split_url(url);
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some((200, body)) = http(port, "GET", "/api/ping", &token) {
            return serde_json::from_str(&body).expect("ping is JSON");
        }
        assert!(Instant::now() < deadline, "no ping answer at {url}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// Process liveness (the assertions about `--stop` and replacement need to see a process disappear)

fn freehand_process(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        let output = Command::new("tasklist")
            .args(["/FI", &filter, "/FO", "CSV", "/NH"])
            .output();
        match output {
            Ok(output) => {
                let text = String::from_utf8_lossy(&output.stdout).to_lowercase();
                text.contains("freehand")
            }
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

fn wait_until_gone(pid: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if !freehand_process(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    !freehand_process(pid)
}

// ----------------------------------------------------------------------------------------------------------------------
// Tests

/// `freehand web --no-open` serves in the foreground: it prints the address and answers a ping on it. `--no-open`
/// is what keeps a test from asking the desktop for a browser window (upstream's default opens one).
#[test]
fn foreground_serves_and_answers_ping() {
    let sandbox = Sandbox::new("foreground");
    let mut child = sandbox
        .command()
        .arg("web")
        .arg("--no-open")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the foreground server starts");
    let mut lines = BufReader::new(child.stdout.take().expect("stdout")).lines();
    let first = lines.next().expect("a first line").expect("a first line");
    let second = lines.next().expect("a second line").expect("a second line");
    let url = first
        .strip_prefix("Freehand ")
        .and_then(|rest| rest.split_once(" is at "))
        .map(|(_, url)| url.to_string())
        .unwrap_or_else(|| panic!("unexpected first line: {first}"));
    assert_eq!(
        second,
        "It answers this machine only, and only someone with this address. Ctrl-C stops it."
    );
    let _guard = ChildGuard(child);
    let child_pid = _guard.0.id() as u64;
    let (port, token) = split_url(&url);
    let answer = wait_for_ping(&url);
    assert_eq!(answer["pid"].as_u64().unwrap(), child_pid);
    // The cookie name embeds the port, so the serving port must be the one in the URL.
    assert_eq!(answer["build"].as_str().unwrap().len(), 16);
    assert!(port > 0);
    assert_eq!(token.len(), 32);
}

/// `--json` (`cli.cmd_mcp`): one line `{"url": ..., "version": ...}` and no two-line banner, for the desktop app.
#[test]
fn json_prints_one_line_with_url_and_version() {
    let sandbox = Sandbox::new("json");
    let mut child = sandbox
        .command()
        .args(["web", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the foreground server starts");
    let mut lines = BufReader::new(child.stdout.take().expect("stdout")).lines();
    let first = lines.next().expect("a first line").expect("a first line");
    let _guard = ChildGuard(child);
    let value: Value = serde_json::from_str(&first).expect("the only line is JSON");
    let url = value["url"].as_str().expect("url");
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    assert_eq!(value["version"], freehand_core::APP_VERSION);
    // The server is really serving: the URL answers a ping while the one-line process is alive.
    let answer = wait_for_ping(url);
    assert_eq!(answer["build"].as_str().unwrap().len(), 16);
}

/// A port that cannot be listened on is upstream's sentence and exit 1 (`cli.cmd_mcp`), with the port that was
/// asked for, not `0`.
#[test]
fn web_reports_a_port_it_cannot_listen_on() {
    let sandbox = Sandbox::new("busy-port");
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
    let port = listener.local_addr().expect("local addr").port();
    let output = sandbox.run(&["web", "--port", &port.to_string(), "--no-open"]);
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n");
    assert!(
        text.starts_with(&format!("Could not listen on 127.0.0.1:{port} (")),
        "stderr: {text}"
    );
    drop(listener);
}

#[test]
fn background_prints_one_json_line_and_serves() {
    let sandbox = Sandbox::new("background");
    let output = sandbox.run(&["web", "--background"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        text.lines().count(),
        1,
        "the first line must be the only line, got {text:?}"
    );
    let line = text.lines().next().unwrap();
    let value: Value = serde_json::from_str(line).expect("the first line is JSON");
    let url = value["url"].as_str().expect("url");
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    assert!(url.contains("token="), "{url}");
    assert_eq!(value["reused"], false);
    assert_eq!(value["stale"], false);
    assert_eq!(value["version"], freehand_core::APP_VERSION);
    let state = sandbox.state();
    let _server = Server::of(&state);
    assert_eq!(state["url"].as_str().unwrap(), url);
    let answer = wait_for_ping(url);
    assert_eq!(answer["pid"].as_u64().unwrap(), state["pid"].as_u64().unwrap());
}

/// A `web.log` that cannot be opened (for example one left behind with foreign ACLs, the 2026-12-15 "os error 5"
/// report) must not stop the service: the daemon falls back to `web-fallback.log` and still serves. Upstream
/// `daemon.ensure` lets the `OSError` escape; this is the registered divergence `docs/18` L-64.
#[test]
fn an_unopenable_web_log_does_not_stop_the_background_server() {
    let sandbox = Sandbox::new("poisoned-log");
    // A directory where the log file should be cannot be opened for append on any platform (EISDIR / access denied).
    std::fs::create_dir(sandbox.home.join("web.log")).unwrap();
    let output = sandbox.run(&["web", "--background"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(text.trim()).expect("the first line is JSON");
    let url = value["url"].as_str().expect("url");
    let state = sandbox.state();
    let _server = Server::of(&state);
    let answer = wait_for_ping(url);
    assert_eq!(answer["pid"].as_u64().unwrap(), state["pid"].as_u64().unwrap());
    assert!(
        sandbox.home.join("web-fallback.log").is_file(),
        "the fallback log is the daemon's output file"
    );
}

/// `docs/18` L-65: the home directory must grant the user `(OI)(CI)` full control on Windows. Without the
/// inheritance flags, children created later by an elevated app (the admin installer's Finish page) got the token's
/// default DACL — Administrators and SYSTEM only — so WebView2 could not create its data directory
/// ("无法创建数据目录", 2026-12-15).
#[cfg(windows)]
#[test]
fn the_home_directory_grants_inheritable_full_control_to_the_current_user() {
    let sandbox = Sandbox::new("home-acl");
    let output = sandbox.run(&["web", "--background"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let state = sandbox.state();
    let _server = Server::of(&state);
    let acl = |path: &std::path::Path| -> String {
        let out = Command::new("icacls").arg(path).output().expect("icacls runs");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let user = std::env::var("USERNAME").expect("USERNAME");
    let home_acl = acl(&sandbox.home);
    assert!(home_acl.to_lowercase().contains(&user.to_lowercase()), "{home_acl}");
    assert!(
        home_acl.contains("(OI)(CI)(F)"),
        "home grants inheritable full control: {home_acl}"
    );
    // A child created after the restriction inherits the user's full control.
    let child = sandbox.home.join("child-dir");
    std::fs::create_dir(&child).unwrap();
    let child_acl = acl(&child);
    assert!(child_acl.to_lowercase().contains(&user.to_lowercase()), "{child_acl}");
    assert!(
        child_acl.contains("(I)(OI)(CI)(F)"),
        "child inherits full control: {child_acl}"
    );
}

/// `web.json` is what the shell and `--stop` read: `{url, token, pid, build, version, started}`.
#[test]
fn web_json_carries_url_pid_and_build() {
    let sandbox = Sandbox::new("state");
    let output = sandbox.run(&["web", "--background"]);
    assert!(output.status.success());
    let printed: Value = serde_json::from_str(String::from_utf8_lossy(&output.stdout).trim()).expect("one JSON line");
    let state = sandbox.state();
    let _server = Server::of(&state);
    assert_eq!(state["url"], printed["url"]);
    assert_eq!(state["version"], freehand_core::APP_VERSION);
    let pid = state["pid"].as_u64().expect("pid") as u32;
    assert!(freehand_process(pid), "web.json names a live process");
    let build = state["build"].as_str().expect("build");
    assert_eq!(build.len(), 16, "{build}");
    assert!(build.chars().all(|c| c.is_ascii_hexdigit()), "{build}");
    assert!(state["started"].as_f64().unwrap() > 0.0);
    let token = state["token"].as_str().expect("token");
    assert_eq!(token.len(), 32, "secrets.token_urlsafe(24)");
    assert!(token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
}

/// A second `--background` for the same build reuses the running server (A-M7-03, same-build half).
#[test]
fn same_build_reuses_the_running_server() {
    let sandbox = Sandbox::new("reuse");
    let first = sandbox.run(&["web", "--background"]);
    assert!(first.status.success());
    let state = sandbox.state();
    let _server = Server::of(&state);
    let url = state["url"].as_str().unwrap().to_string();
    let pid = state["pid"].as_u64().unwrap();

    let second = sandbox.run(&["web", "--background"]);
    assert!(
        second.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&second.stderr)
    );
    let line: Value = serde_json::from_str(String::from_utf8_lossy(&second.stdout).trim()).expect("JSON");
    assert_eq!(line["reused"], true);
    assert_eq!(line["stale"], false);
    assert_eq!(line["url"].as_str().unwrap(), url);
    assert_eq!(sandbox.state()["pid"].as_u64().unwrap(), pid);
}

/// A `--background` from a different build replaces the idle server instead of reusing it (A-M7-03).
#[test]
fn different_build_replaces_the_running_server() {
    let sandbox = Sandbox::new("replace");
    let first = sandbox
        .command()
        .env("FREEHAND_WEB_BUILD", "build-one")
        .args(["web", "--background"])
        .output()
        .expect("first build starts");
    assert!(
        first.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let old = sandbox.state();
    let _old_server = Server::of(&old);
    let old_url = old["url"].as_str().unwrap().to_string();
    let old_pid = old["pid"].as_u64().unwrap() as u32;

    let second = sandbox
        .command()
        .env("FREEHAND_WEB_BUILD", "build-two")
        .args(["web", "--background"])
        .output()
        .expect("second build starts");
    assert!(
        second.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&second.stderr)
    );
    let line: Value = serde_json::from_str(String::from_utf8_lossy(&second.stdout).trim()).expect("JSON");
    assert_eq!(line["reused"], false);
    assert_ne!(line["url"].as_str().unwrap(), old_url);
    let new = sandbox.state();
    let _new_server = Server::of(&new);
    assert_eq!(new["build"], "build-two");
    assert_ne!(new["pid"].as_u64().unwrap(), old_pid as u64);
    assert!(wait_until_gone(old_pid), "the old build is gone");
    let answer = wait_for_ping(line["url"].as_str().unwrap());
    assert_eq!(answer["build"], "build-two");
}

/// `--stop` kills the server and removes `web.json`.
#[test]
fn stop_kills_the_server_and_cleans_up() {
    let sandbox = Sandbox::new("stop");
    let started = sandbox.run(&["web", "--background"]);
    assert!(started.status.success());
    let pid = sandbox.state()["pid"].as_u64().unwrap() as u32;

    let stopped = sandbox.run(&["web", "--stop"]);
    assert!(
        stopped.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&stopped.stderr)
    );
    assert!(
        String::from_utf8_lossy(&stopped.stdout).contains("Stopped"),
        "{}",
        String::from_utf8_lossy(&stopped.stdout)
    );
    assert!(wait_until_gone(pid), "the process is gone");
    assert!(!sandbox.state_path().exists(), "web.json is removed");
}

/// `--stop` with nothing recorded says so and does not fail.
#[test]
fn stop_without_a_state_file_is_harmless() {
    let sandbox = Sandbox::new("stop-empty");
    let stopped = sandbox.run(&["web", "--stop"]);
    assert!(stopped.status.success());
    assert!(
        String::from_utf8_lossy(&stopped.stdout).contains("No background server is running."),
        "{}",
        String::from_utf8_lossy(&stopped.stdout)
    );
    assert!(!sandbox.state_path().exists());
}

/// A restart is a *new* server: the port (bound to `0`) and the token are both fresh.
#[test]
fn restart_changes_port_and_token() {
    let sandbox = Sandbox::new("restart");
    let first = sandbox.run(&["web", "--background"]);
    assert!(first.status.success());
    let state = sandbox.state();
    let first_server = Server::of(&state);
    let (first_port, first_token) = split_url(state["url"].as_str().unwrap());
    assert!(sandbox.run(&["web", "--stop"]).status.success());
    drop(first_server);
    // Hold the old port for the length of the second start, so "a new port" is deterministic rather than a bet on
    // how the OS cycles its ephemeral range.
    let old_port_held = std::net::TcpListener::bind(("127.0.0.1", first_port)).ok();

    let second = sandbox.run(&["web", "--background"]);
    assert!(
        second.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&second.stderr)
    );
    drop(old_port_held);
    let state = sandbox.state();
    let _second_server = Server::of(&state);
    let (second_port, second_token) = split_url(state["url"].as_str().unwrap());
    assert_ne!(first_port, second_port);
    assert_ne!(first_token, second_token);
    wait_for_ping(state["url"].as_str().unwrap());
}

/// A `web.json` whose server no longer answers (dead pid, closed port) is replaced, not reused (A-M7-03, the
/// "ping fails" half). This is also the crashed-server path the shell depends on.
#[test]
fn a_stale_state_file_is_replaced() {
    let sandbox = Sandbox::new("stale");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let stale = serde_json::json!({
        "url": format!("http://127.0.0.1:{port}/?token=stale-token"),
        "token": "stale-token",
        "pid": 0,
        "build": "an-old-build",
        "version": "0.0.0",
        "started": 0.0,
    });
    std::fs::write(sandbox.state_path(), serde_json::to_vec(&stale).unwrap()).unwrap();

    let output = sandbox.run(&["web", "--background"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let line: Value = serde_json::from_str(String::from_utf8_lossy(&output.stdout).trim()).expect("JSON");
    assert_eq!(line["reused"], false);
    assert_ne!(line["url"].as_str().unwrap(), stale["url"].as_str().unwrap());
    let state = sandbox.state();
    let _server = Server::of(&state);
    assert_ne!(state["token"], "stale-token");
    wait_for_ping(state["url"].as_str().unwrap());
}

#[test]
fn stop_never_kills_a_reused_pid_from_a_stale_web_json() {
    let sandbox = Sandbox::new("stop-reused-pid");
    // An unrelated live process. On a stale state file the old --stop path would eventually taskkill/kill this PID.
    let mut unrelated = if cfg!(windows) {
        Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start an unrelated ping process")
    } else {
        Command::new("sleep")
            .arg("30")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start an unrelated sleep process")
    };
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let stale = serde_json::json!({
        "url": format!("http://127.0.0.1:{port}/?token=stale-token"),
        "token": "stale-token",
        "pid": unrelated.id(),
        "build": "an-old-build",
        "version": "0.0.0",
        "started": 0.0,
    });
    std::fs::write(sandbox.state_path(), serde_json::to_vec(&stale).unwrap()).unwrap();
    let stopped = sandbox.run(&["web", "--stop"]);
    assert!(stopped.status.success(), "{}", String::from_utf8_lossy(&stopped.stderr));
    let stdout = String::from_utf8_lossy(&stopped.stdout);
    assert!(stdout.contains("No background server is running"), "{stdout}");
    assert!(!sandbox.state_path().exists(), "the stale state file is removed");
    assert!(
        unrelated.try_wait().unwrap().is_none(),
        "the unrelated process with the reused PID must still be alive"
    );
    let _ = unrelated.kill();
    let _ = unrelated.wait();
}

#[test]
fn stop_keeps_web_json_and_the_process_when_the_server_does_not_answer() {
    let sandbox = Sandbox::new("stop-busy-server");
    // A live process owns the recorded PID; an unanswered probe must never signal it or delete the state file.
    let mut busy = if cfg!(windows) {
        Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start an unrelated ping process")
    } else {
        Command::new("sleep")
            .arg("30")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start an unrelated sleep process")
    };
    // A server that is alive but busy: it accepts the connection and never writes a reply, so every probe times out.
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let _silent_server = std::thread::spawn(move || {
        let mut held = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline && held.len() < 8 {
            match listener.accept() {
                Ok((socket, _)) => {
                    let _ = socket.set_nonblocking(false);
                    held.push(socket);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
    });
    let state = serde_json::json!({
        "url": format!("http://127.0.0.1:{port}/?token=stale-token"),
        "token": "stale-token",
        "pid": busy.id(),
        "build": "an-old-build",
        "version": "0.0.0",
        "started": 0.0,
    });
    std::fs::write(sandbox.state_path(), serde_json::to_vec(&state).unwrap()).unwrap();
    let stopped = sandbox.run(&["web", "--stop"]);
    assert!(
        !stopped.status.success(),
        "an unanswered ping must not be reported as a stopped server"
    );
    let stderr = String::from_utf8_lossy(&stopped.stderr);
    assert!(stderr.contains("did not answer /api/ping"), "{stderr}");
    assert!(
        sandbox.state_path().exists(),
        "web.json must be kept when the server could not be reached"
    );
    assert!(
        busy.try_wait().unwrap().is_none(),
        "the recorded process must still be alive"
    );
    let _ = busy.kill();
    let _ = busy.wait();
}

/// `daemon.ensure` 0.2.2: replacing an older idle server asks `/api/shutdown` with `only_if_idle`; a terminal that
/// opened between the ping and the request keeps the old server alive and is reported stale instead.
#[test]
fn replacing_an_old_build_keeps_the_server_when_a_terminal_is_running() {
    let sandbox = Sandbox::new("idle-terminal");
    // The folder is trusted so the page can create a session to own its terminal.
    let key = freehand_session::skills::project_key(&sandbox.work);
    let settings = serde_json::json!({"projects": {key: "trusted"}});
    std::fs::write(sandbox.home.join("config.json"), settings.to_string()).unwrap();
    let first = sandbox
        .command()
        .env("FREEHAND_WEB_BUILD", "build-one")
        .args(["web", "--background"])
        .output()
        .expect("first build starts");
    assert!(
        first.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let old = sandbox.state();
    let _old_server = Server::of(&old);
    let old_url = old["url"].as_str().unwrap().to_string();
    let old_pid = old["pid"].as_u64().unwrap();
    let (port, token) = split_url(&old_url);
    let post = |path: &str, body: Value| -> (u16, String) {
        let payload = body.to_string();
        let addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port);
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).expect("connect");
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).unwrap();
        let text = String::from_utf8_lossy(&raw).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").expect("HTTP reply");
        let status = head.lines().next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
        (status, body.to_string())
    };
    let (status, body) = post(
        "/api/sessions",
        serde_json::json!({"cwd": sandbox.work.to_string_lossy()}),
    );
    assert_eq!(status, 200, "{body}");
    let id = serde_json::from_str::<Value>(&body).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, body) = post(
        "/api/workbench/terminal",
        serde_json::json!({"action": "start", "session": id, "name": "keep"}),
    );
    assert_eq!(status, 200, "terminal start: {body}");

    let second = sandbox
        .command()
        .env("FREEHAND_WEB_BUILD", "build-two")
        .args(["web", "--background"])
        .output()
        .expect("second build runs");
    assert!(
        second.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&second.stderr)
    );
    let line: Value = serde_json::from_str(String::from_utf8_lossy(&second.stdout).trim()).expect("one JSON line");
    assert_eq!(line["reused"], true, "{line}");
    assert_eq!(line["stale"], true, "{line}");
    assert_eq!(line["url"].as_str().unwrap(), old_url);
    assert_eq!(
        sandbox.state()["pid"].as_u64().unwrap(),
        old_pid,
        "the old server keeps running"
    );
    assert!(
        freehand_process(old_pid as u32),
        "the old build still serves its terminal"
    );
}

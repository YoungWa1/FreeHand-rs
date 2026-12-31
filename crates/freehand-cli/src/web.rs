//! `freehand web`: the backend the desktop shell starts, and the daemon it is meant to leave behind.
//!
//! Ported from `daemon.py` plus the `web` branch of `cli.cmd_trace`. Three modes, and only the first one is what
//! a person sees:
//!
//! * no flags — bind a loopback port, print the address, serve until killed (upstream opens a browser here; this
//!   build has no `--no-open`, so it never does: a test that starts the server must not open a window);
//! * `--background` — print **one line of JSON** and exit, after making sure a server of this build is running. The
//!   desktop shell reads that first line, checks it is `http://127.0.0.1:` with a `token=`, and loads it;
//! * `--serve` (hidden) — the child half: bind, write `web.json`, serve. It is a separate process so that quitting
//!   the app does not kill a turn that is running in it.
//!
//! `web.json` is the only rendezvous point (`daemon.serve`): `{url, token, pid, build, version, started}`, written
//! atomically before the first request can be routed. A later `--background` pings the URL in it; the same build is
//! reused, an older one is replaced once idle, and kept (and reported `stale`) while it is busy.
//!
//! **Difference from upstream**: `ensure()` also pings while it waits for a new daemon (`daemon.ensure`). Here the
//! wait is on `web.json` plus the child still being alive, which is what the shell's "no ping polling" rule asks for
//! — the file is written after the socket is bound, so its appearance already means the port answers.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use freehand_core::APP_VERSION;
use freehand_server::{build_id, BoundServer, Hub, ServerConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `START_TIMEOUT_S` (`daemon.START_TIMEOUT_S`) and the shell's own 45-second timer.
const START_TIMEOUT: Duration = Duration::from_secs(45);
/// `IDLE_S` (`daemon.START_TIMEOUT_S`), overridable for tests the same way.
const IDLE_DEFAULT_S: f64 = 600.0;
const LOG_MAX_BYTES: u64 = 5_000_000;
#[cfg(windows)]
pub(crate) use crate::entry::{clear_std_handle_inheritance, WINDOWS_DETACHED};

/// What `web.json` holds (`daemon.serve`), field for field and in this order.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct State {
    url: String,
    token: String,
    #[serde(default)]
    pid: u32,
    #[serde(default)]
    build: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    started: f64,
}

/// `cmd_web` (`cli.cmd_web`): `--daemon` and `--background` are the daemon halves, everything else is the
/// foreground server and its three output modes.
pub async fn run(
    port: u16,
    no_open: bool,
    background: bool,
    daemon: bool,
    json: bool,
    stop: bool,
) -> Result<i32, String> {
    // Local extension (hidden, not upstream): stop the server named in `web.json`. The tests and the desktop shell's
    // teardown use it; upstream's `--daemon` child exits through `/api/shutdown` instead.
    if stop {
        return stop_server();
    }
    if daemon {
        // `cli.cmd_mcp`: the background server itself, exactly what this build's hidden `--serve` is.
        return serve_child().await;
    }
    if background {
        return background_server();
    }
    foreground(port, no_open, json).await
}

// ----------------------------------------------------------------------------------------------------------------------
// `freehand web` — the foreground server

async fn foreground(port: u16, no_open: bool, json: bool) -> Result<i32, String> {
    let cwd = current_dir()?;
    let hub = hub_for(&cwd);
    let server = BoundServer::bind(hub, loopback(port))
        .await
        .map_err(|error| format!("Could not listen on 127.0.0.1:{port} ({error})."))?;
    let url = server.url();
    // `control.Controller.watch`: follow turns another Freehand process runs on the same session (F43).
    server.hub().start_watch();
    if json {
        // `cli.cmd_mcp`: one line for the program that started us; nothing is opened.
        println!(
            "{{\"url\": {}, \"version\": {}}}",
            json_string(&url),
            json_string(version())
        );
    } else {
        // `cli.cmd_mcp`, the two lines a person reads.
        println!(
            "Freehand {} is at {}\nIt answers this machine only, and only someone with this address. Ctrl-C stops it.",
            version(),
            url
        );
        if !no_open {
            open_browser(&url);
        }
    }
    let _ = std::io::stdout().flush();
    server
        .run()
        .await
        .map_err(|error| format!("the server stopped with an error: {error}"))?;
    Ok(0)
}

/// `json.dumps("...")` for the two strings in the one-line mode: the URL and the version never need an escape beyond
/// the quote and backslash, but they are encoded through `serde_json` so the shape is exactly Python's.
fn json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
}

/// `webbrowser.open(url)` (`cli.cmd_mcp`): the platform's default browser, in the background.
fn open_browser(url: &str) {
    #[cfg(windows)]
    {
        // `start` is a `cmd` builtin; the empty title keeps a quoted URL from becoming the window title.
        let mut command = freehand_core::win::command("cmd");
        command.args(["/C", "start", "", url]);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let _ = command.spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let mut command = std::process::Command::new("open");
        command
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _ = command.spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut command = std::process::Command::new("xdg-open");
        command
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _ = command.spawn();
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// `freehand web --serve` — the child half of `--background`

/// Bind, publish `web.json`, serve until `/api/shutdown`, the idle timer, or the process ends.
pub async fn serve_child() -> Result<i32, String> {
    let home = ensure_home()?;
    let cwd = current_dir()?;
    let hub = hub_for(&cwd);
    let build = hub.build.clone();
    let server = BoundServer::bind(hub, loopback(0))
        .await
        .map_err(|error| format!("Could not listen on 127.0.0.1:0 ({error})."))?;
    let state = State {
        url: server.url(),
        token: server.hub().token.clone(),
        pid: std::process::id(),
        build,
        version: version().to_string(),
        started: now_seconds(),
    };
    // The hook is in place before `web.json` appears, so a `--background` that reads the file cannot arrive at a
    // server that would answer `/api/shutdown` with 404.
    let stop = server.shutdown_handle();
    server.hub().set_on_shutdown(Some(Arc::clone(&stop)));
    write_state(&home, &state).map_err(|error| format!("could not write web.json: {error}"))?;
    server.hub().start_watch();
    spawn_idle_watchdog(Arc::clone(server.hub()), stop);
    let hub_for_close = Arc::clone(server.hub());
    let result = server.run().await;
    // `server.make_server`: the HTTP server's own close hook ends terminals, previews and controllers.
    hub_for_close.close_children();
    remove_state_if_ours(&home);
    result.map_err(|error| format!("the server stopped with an error: {error}"))?;
    Ok(0)
}

/// `daemon.IDLE_S`: a server with nothing running and no page open for `IDLE_S` ends by itself.
///
/// The page-open half of `Hub.idle_for` is the hub's own listener count and the PTY table's live terminals; together
/// with `busy` and the request clock that is upstream's `not (busy or pages or terminals)` test.
fn spawn_idle_watchdog(hub: Arc<Hub>, stop: Arc<dyn Fn() + Send + Sync>) {
    let idle = idle_seconds();
    let every = (idle / 4.0).clamp(0.05, 30.0);
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs_f64(every));
        let quiet_for = now_millis().saturating_sub(hub.active.load(Ordering::SeqCst)) as f64 / 1000.0;
        if !hub.busy() && hub.open_pages() == 0 && !hub.terminals_running() && quiet_for >= idle {
            stop();
            return;
        }
    });
}

// ----------------------------------------------------------------------------------------------------------------------
// `freehand web --background` — the one JSON line

fn background_server() -> Result<i32, String> {
    let home = ensure_home()?;
    let build = build_id();
    // Serialise concurrent `web --background` starts (F36): the second caller waits for the first to write
    // web.json, then re-reads and reuses that daemon instead of spawning an orphan of its own.
    let _start_lock = freehand_core::lock::acquire_ordered(
        freehand_core::lock::LockKind::Custom("web-start.lock"),
        &home.join("web-start.lock"),
        freehand_core::lock::LockTimeouts {
            wait: Duration::from_secs(60),
            ..freehand_core::lock::DEFAULT_TIMEOUTS
        },
    )
    .map_err(|error| format!("could not lock the web start: {error}"))?;

    // `daemon.ensure`: reuse, keep a busy older build, else replace it.
    if let Some(state) = read_state(&home) {
        if let PingOutcome::Answered(answer) = ping(&state) {
            if answer.get("build").and_then(Value::as_str) == Some(build.as_str()) {
                println!("{}", startup_line(&state.url, version(), true, false));
                return Ok(0);
            }
            if answer.get("busy").and_then(Value::as_bool).unwrap_or(false) {
                println!("{}", startup_line(&state.url, version(), true, true));
                return Ok(0);
            }
            // 0.2.2 (`daemon.ensure`): the shutdown is `only_if_idle`. A terminal opened between the ping and this
            // request answers 409, and the old server is kept (reported stale) instead of being replaced under it.
            match shutdown_reply(&state, Some("{\"only_if_idle\": true}")) {
                Some(reply) if reply.status == 409 => {
                    let old = if state.version.is_empty() {
                        version()
                    } else {
                        state.version.as_str()
                    };
                    println!("{}", startup_line(&state.url, old, true, true));
                    return Ok(0);
                }
                _ => {}
            }
            wait_until_down(state.pid, Duration::from_secs(10));
        }
    }

    rotate_log(&home);
    let mut child = spawn_daemon(&home, &build)?;
    let state = match wait_for_state(&home, &mut child, &build) {
        Ok(state) => state,
        Err(error) => {
            // The child cannot clean up after itself if it failed this early; do not leave a half-written file that
            // the next run would mistake for a server.
            remove_state_if_pid(&home, child.id());
            return Err(error);
        }
    };
    println!("{}", startup_line(&state.url, version(), false, false));
    Ok(0)
}

/// Where the daemon's output goes. Upstream `daemon.ensure` opens `web.log` directly and lets an `OSError`
/// escape; on Windows a `web.log` whose ACL belongs to another account or sandbox identity then makes every start
/// fail with `os error 5` and the desktop shell can never launch the service. Rust therefore falls back to
/// `web-fallback.log`, and finally to no log file at all (see `docs/18` L-64).
fn open_daemon_log(home: &Path) -> Option<std::fs::File> {
    for name in ["web.log", "web-fallback.log"] {
        let path = home.join(name);
        if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            return Some(file);
        }
    }
    None
}

/// `daemon.ensure`: its own process (its own console group on Windows), its output into `web.log`
/// (or, when that file cannot be opened, `web-fallback.log` / nowhere — `open_daemon_log`).
fn spawn_daemon(home: &Path, build: &str) -> Result<Child, String> {
    let exe = std::env::current_exe().map_err(|error| format!("could not find the freehand executable: {error}"))?;
    let mut command = freehand_core::win::command(exe);
    command
        .args(["web", "--serve"])
        .env("FREEHAND_HOME", home)
        // Parent already hashed the executable for this start; hand the same build id to the child so it does not
        // read and hash the entire binary a second time.
        .env("FREEHAND_WEB_BUILD", build)
        .stdin(Stdio::null());
    match open_daemon_log(home) {
        Some(log) => {
            let stderr = log
                .try_clone()
                .map_err(|error| format!("could not open the daemon log: {error}"))?;
            command.stdout(Stdio::from(log)).stderr(Stdio::from(stderr));
        }
        None => {
            // No log file can be opened at all. A missing log is better than a service that never starts.
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // The daemon must not hold the caller's stdout pipe open. Our own std handles arrived marked inheritable
        // (that is how this process got them), and `Command` passes every inheritable handle on, so without this a
        // shell doing `out = freehand web --background` waits for the daemon to exit instead of for us.
        clear_std_handle_inheritance();
        command.creation_flags(WINDOWS_DETACHED);
    }
    command
        .spawn()
        .map_err(|error| format!("could not start the background server: {error}"))
}

/// Wait for the child to say where it is. Deliberately not pinging: the file is written after `bind`, so its
/// appearance is the readiness signal, and a dead child is caught before the timeout instead of after it.
fn wait_for_state(home: &Path, child: &mut Child, build: &str) -> Result<State, String> {
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if let Some(state) = read_state(home) {
            if state.build == build && state.pid == child.id() {
                return Ok(state);
            }
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(start_failure(
                home,
                &format!("the background server exited with {status}"),
            ));
        }
        if Instant::now() >= deadline {
            return Err(start_failure(
                home,
                "the background server did not write web.json in time",
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// `daemon.ensure`: one line, with the log's last five lines when there are any.
fn start_failure(home: &Path, what: &str) -> String {
    let mut log_path = home.join("web.log");
    let mut detail = String::new();
    for candidate in [home.join("web.log"), home.join("web-fallback.log")] {
        if let Ok(text) = freehand_core::fsutil::read_text(&candidate) {
            log_path = candidate;
            let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
            let tail = &lines[lines.len().saturating_sub(5)..];
            if !tail.is_empty() {
                detail = format!(": {}", tail.join(" | "));
            }
            break;
        }
    }
    format!("{what}; see {}{detail}", log_path.display())
}

/// `json.dumps({"url": ..., "version": ..., "reused": ..., "stale": ...})` with its default `", "` / `": "`.
fn startup_line(url: &str, version: &str, reused: bool, stale: bool) -> String {
    format!(
        "{{\"url\": {}, \"version\": {}, \"reused\": {}, \"stale\": {}}}",
        quoted(url),
        quoted(version),
        reused,
        stale
    )
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
}

// ----------------------------------------------------------------------------------------------------------------------
// `freehand web --stop`

/// Upstream has no `--stop` (`cli.cmd_gc` only has `--background`/`--daemon`), so the wording is ours: ask the
/// server to stop through its own endpoint (`daemon.ensure` uses the same one), then make sure it is gone.
fn stop_server() -> Result<i32, String> {
    let home = home_dir();
    let Some(state) = read_state(&home) else {
        println!("No background server is running.");
        return Ok(0);
    };
    if state.pid == 0 || !pid_alive(state.pid) {
        remove_state(&home);
        println!("No background server is running.");
        return Ok(0);
    }
    // A PID in a stale `web.json` may have been reused by an unrelated process. Never signal it on the strength of
    // that file alone: the authenticated ping must prove it is this FreeHand server (same pid/build/version) before
    // shutdown or a forced tree kill is allowed.
    // A busy server can miss one short timeout, so only a refused connection (nothing listening, or a different
    // service answered) may remove the state; an unanswered probe keeps both the state file and the process alone.
    let mut outcome = ping(&state);
    for _ in 0..PING_ATTEMPTS - 1 {
        if !matches!(outcome, PingOutcome::NoAnswer) {
            break;
        }
        std::thread::sleep(PING_RETRY_DELAY);
        outcome = ping(&state);
    }
    let hello = match outcome {
        PingOutcome::Answered(hello) => hello,
        PingOutcome::NoAnswer => {
            return Err(format!(
                "the background server (pid {}) did not answer /api/ping; keeping web.json and stopping nothing. Try again, or end pid {} yourself if it is stuck",
                state.pid, state.pid
            ));
        }
        PingOutcome::Refused => {
            remove_state_if_pid(&home, state.pid);
            println!("No background server is running (removed a stale web.json).");
            return Ok(0);
        }
    };
    let same_server = hello.get("pid").and_then(Value::as_u64) == Some(u64::from(state.pid))
        && hello.get("build").and_then(Value::as_str) == Some(state.build.as_str())
        && hello.get("version").and_then(Value::as_str) == Some(state.version.as_str());
    if !same_server {
        remove_state_if_pid(&home, state.pid);
        println!(
            "No background server is running (removed a stale web.json; pid {} belongs to another process).",
            state.pid
        );
        return Ok(0);
    }
    let _ = shutdown(&state);
    let mut gone = wait_until_down(state.pid, Duration::from_secs(5));
    if !gone {
        // A busy server answers `/api/shutdown` with 409; stopping it is what was asked for, so end it anyway.
        kill_tree(state.pid);
        gone = wait_until_down(state.pid, Duration::from_secs(5));
    }
    remove_state_if_pid(&home, state.pid);
    if !gone {
        return Err(format!("the background server (pid {}) did not stop", state.pid));
    }
    println!("Stopped the background server.");
    Ok(0)
}

// ----------------------------------------------------------------------------------------------------------------------
// web.json

fn home_dir() -> PathBuf {
    freehand_session::paths::home()
}

/// `daemon.ensure`: the home is made before anything is written into it, and on Unix it is 0700.
static HOME_RESTRICTED: AtomicBool = AtomicBool::new(false);

fn ensure_home() -> Result<PathBuf, String> {
    let home = home_dir();
    std::fs::create_dir_all(&home).map_err(|error| format!("could not create {}: {error}", home.display()))?;
    if !HOME_RESTRICTED.load(Ordering::Relaxed) {
        // Cache only a success; a failed icacls is retried on the next call.
        if freehand_core::fsutil::try_restrict_owner(&home, true) {
            HOME_RESTRICTED.store(true, Ordering::Relaxed);
        } else {
            restrict_dir(&home);
        }
    }
    Ok(home)
}

fn read_state(home: &Path) -> Option<State> {
    let text = freehand_core::fsutil::read_text(home.join("web.json")).ok()?;
    let state: State = serde_json::from_str(&text).ok()?;
    // `daemon.read_state`: a state without an address and a token is no state at all.
    if state.url.is_empty() || state.token.is_empty() {
        return None;
    }
    Some(state)
}

fn write_state(home: &Path, state: &State) -> std::io::Result<()> {
    let path = home.join("web.json");
    let text = serde_json::to_string(state)?;
    // `web.json` carries the bearer token and is written by `web start`/`web stop`: unique temporary, then the
    // Windows ACL tightening (`write_atomic_unique` already fsyncs before the rename).
    freehand_core::fsutil::write_atomic_unique(&path, text.as_bytes())?;
    // The atomic writer creates the file 0600 on Unix and Windows inherits the home directory's restricted ACL;
    // only fall back to a per-file icacls when the directory restriction was not confirmed.
    if !HOME_RESTRICTED.load(Ordering::Relaxed) {
        restrict(&path);
    }
    Ok(())
}

fn remove_state(home: &Path) {
    let _ = std::fs::remove_file(home.join("web.json"));
}

fn remove_state_if_ours(home: &Path) {
    remove_state_if_pid(home, std::process::id());
}

fn remove_state_if_pid(home: &Path, pid: u32) {
    if let Some(state) = read_state(home) {
        if state.pid == pid {
            remove_state(home);
        }
    }
}

/// `daemon.ensure`: one old log is kept, and only once it is big enough to be worth reading.
fn rotate_log(home: &Path) {
    let log_path = home.join("web.log");
    let too_big = std::fs::metadata(&log_path)
        .map(|meta| meta.len() > LOG_MAX_BYTES)
        .unwrap_or(false);
    if too_big {
        let _ = std::fs::rename(&log_path, home.join("web.log.1"));
    }
}

// `web.json` is mode 0600 and the home 0700 upstream. Windows has no mode bits, and `web.json` holds the bearer token
// that drives the agent and its terminals — so both platforms go through the same helper `auth.json` uses, which
// replaces the ACL with one full-control entry for the current user on Windows (`icacls /inheritance:r`).
fn restrict(path: &Path) {
    crate::auth::restrict(path, false);
}

fn restrict_dir(path: &Path) {
    crate::auth::restrict(path, true);
}

// ----------------------------------------------------------------------------------------------------------------------
// Talking to a server that is already running

/// How many times `--stop` asks `/api/ping` before deciding a recorded server is unreachable.
const PING_ATTEMPTS: usize = 3;
/// Pause between those probes, so a short scheduling stall on a live server is not read as "stopped".
const PING_RETRY_DELAY: Duration = Duration::from_millis(500);

/// What a probe of a recorded server told us.
enum PingOutcome {
    /// The authenticated `/api/ping` answered with this body.
    Answered(Value),
    /// Nothing is listening on the port (or a different service answered): the state file is stale.
    Refused,
    /// No usable answer within the timeouts: the server may still be alive and busy.
    NoAnswer,
}

fn ping(state: &State) -> PingOutcome {
    let Some(port) = port_of(&state.url) else {
        return PingOutcome::Refused;
    };
    match request(port, "GET", "/api/ping", Some(&state.token), None) {
        Ok(reply) if reply.status == 200 => match serde_json::from_str::<Value>(&reply.body) {
            Ok(value) => PingOutcome::Answered(value),
            Err(_) => PingOutcome::NoAnswer,
        },
        // A non-200 reply means this port is not the server the state file names.
        Ok(_) | Err(RequestFailure::Refused) => PingOutcome::Refused,
        Err(RequestFailure::NoAnswer) => PingOutcome::NoAnswer,
    }
}

fn shutdown_reply(state: &State, body: Option<&str>) -> Option<Reply> {
    let port = port_of(&state.url)?;
    request(
        port,
        "POST",
        "/api/shutdown",
        Some(&state.token),
        Some(body.unwrap_or("{}")),
    )
    .ok()
}

fn shutdown(state: &State) -> Option<()> {
    let reply = shutdown_reply(state, None)?;
    (reply.status == 200).then_some(())
}

/// Why a loopback call produced no usable reply.
enum RequestFailure {
    /// The connection was refused: nothing listens on that port.
    Refused,
    /// Connected (or tried to) but no complete reply arrived within the timeouts.
    NoAnswer,
}

/// `daemon._call` without a client library: a loopback GET/POST with the bearer token.
fn request(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Result<Reply, RequestFailure> {
    let addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port);
    let mut stream = match TcpStream::connect_timeout(&addr, Duration::from_secs(3)) {
        Ok(stream) => stream,
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => return Err(RequestFailure::Refused),
        Err(_) => return Err(RequestFailure::NoAnswer),
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|_| RequestFailure::NoAnswer)?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .map_err(|_| RequestFailure::NoAnswer)?;
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if let Some(body) = body {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }
    stream
        .write_all(request.as_bytes())
        .map_err(|_| RequestFailure::NoAnswer)?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|_| RequestFailure::NoAnswer)?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").ok_or(RequestFailure::NoAnswer)?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or(RequestFailure::NoAnswer)?;
    Ok(Reply {
        status,
        body: body.to_string(),
    })
}

struct Reply {
    status: u16,
    body: String,
}

/// `http://127.0.0.1:<port>/?token=...` → the port (`daemon._call` splits at `/?`; the port is all we need).
fn port_of(url: &str) -> Option<u16> {
    url.strip_prefix("http://127.0.0.1:")?.split('/').next()?.parse().ok()
}

// ----------------------------------------------------------------------------------------------------------------------
// Processes

fn wait_until_down(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pid == 0 || !pid_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    pid == 0 || !pid_alive(pid)
}

#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    let filter = format!("PID eq {pid}");
    match freehand_core::win::command("tasklist")
        .args(["/FI", &filter, "/FO", "CSV", "/NH"])
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) => tasklist_has_pid(&output.stdout, pid),
        Err(_) => false,
    }
}

/// Whether a `tasklist /FO CSV /NH` reply has a row whose PID column is exactly `pid` (X C5). A substring search
/// over the whole output matched any other pid containing these digits.
#[cfg(windows)]
fn tasklist_has_pid(stdout: &[u8], pid: u32) -> bool {
    let text = String::from_utf8_lossy(stdout);
    let wanted = pid.to_string();
    text.lines().any(|line| {
        let trimmed = line.trim();
        if !trimmed.starts_with('"') {
            return false; // "INFO: No tasks are running..." has no quoted CSV row
        }
        let mut fields = trimmed.split('"').skip(1).step_by(2);
        let _image = fields.next();
        fields.next() == Some(wanted.as_str())
    })
}

#[cfg(not(windows))]
fn pid_alive(pid: u32) -> bool {
    freehand_core::win::command("kill")
        .args(["-0", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(windows)]
fn kill_tree(pid: u32) {
    let _ = freehand_core::win::command("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(windows))]
fn kill_tree(pid: u32) {
    let _ = freehand_core::win::command("kill")
        .args(["-KILL", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

// ----------------------------------------------------------------------------------------------------------------------
// Small pieces

fn hub_for(cwd: &Path) -> Hub {
    Hub::new(
        cwd.to_path_buf(),
        build_id(),
        version(),
        ServerConfig {
            web_dir: web_dir(),
            ..ServerConfig::default()
        },
    )
}

/// Where the page lives. Next to the executable is the packaged layout (`static.rs`'s default); a checkout keeps it
/// under `crates/freehand-server/web`, and without that fallback `cargo run -- web` would serve an empty page.
fn web_dir() -> Option<PathBuf> {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("web")));
    if let Some(dir) = sibling {
        if dir.is_dir() {
            return Some(dir);
        }
    }
    let vendored = Path::new(env!("CARGO_MANIFEST_DIR")).join("../freehand-server/web");
    vendored.is_dir().then_some(vendored)
}

fn current_dir() -> Result<PathBuf, String> {
    std::env::current_dir().map_err(|error| format!("could not read the working directory: {error}"))
}

fn loopback(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

fn version() -> &'static str {
    // `daemon.py` reports `freehand.__version__`; the workspace package number is older than the runtime.
    APP_VERSION
}

fn idle_seconds() -> f64 {
    std::env::var("FREEHAND_WEB_IDLE_S")
        .ok()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|seconds| *seconds > 0.0)
        .unwrap_or(IDLE_DEFAULT_S)
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

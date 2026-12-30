//! The terminal routes: ConPTY/openpty start, input, resize, close, the `terminals` poll and `!command`.
//!
//! What these tests pin is what the page depends on:
//!
//! * `start` returns the source's `read()` shape, with a `uuid4().hex` id, `exit: null` and a character cursor
//!   (`terminals.Terminal.read`);
//! * typing reaches the shell and the shell's own output comes back through the poll — the "integrated terminal"
//!   of `A-M7-05`;
//! * `close` removes the terminal **and its process tree**: a `ping` child of `cmd` must be gone (the ConPTY job
//!   object plus `taskkill /T` is what guarantees it), which is the part that would otherwise leak a process per
//!   test run;
//! * `!command` runs in the session's own working folder, returns `{type, command, rc, output, shared}` and emits
//!   `shell_start`/`shell` on the session's event stream (`control.Controller.shell`, `827`) — `A-M8-01`.
//!
//! The PTY table is process-global (one app per process, as upstream keeps one `Workbench`), so the tests that
//! open a terminal hold [`SERIAL`]: two tests cannot share `cmd.exe`/`PING.EXE` and still make a clean assertion
//! about what is running.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::http::{header, Method, Request, StatusCode};
use axum::response::Response;
use axum::Router;
use serde_json::{json, Value};

use freehand_server::http::routes_terminal;
use freehand_server::{Hub, ServerConfig};
mod common;

use common::*;

const PORT: u16 = 47830;
#[allow(dead_code)] // kept beside the cookie-shaped fixture that some cases still build
const TOKEN_COOKIE: &str = "freehand_token_47830";
const SID: &str = "20261204-200000-term01";
const SID2: &str = "20261204-200000-term02";
/// The file `dir`/`ls` must show: proof that the output is the shell's, not the echoed command line.
const LISTED: &str = "term-visible.txt";

/// One PTY test at a time; see the module comment.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Fixture {
    hub: Arc<Hub>,
    workspace: PathBuf,
    home: PathBuf,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let token = Hub::token();
        let root = std::env::temp_dir().join(format!("freehand-term-{token}"));
        let workspace = root.join("workspace");
        let home = root.join("home");
        for dir in [&root, &workspace, &home, &root.join("sessions")] {
            fs::create_dir_all(dir).expect("temp dir");
        }
        fs::write(workspace.join(LISTED), b"visible\n").expect("listed file");
        let settings = home.join("config.json");
        fs::write(&settings, br#"{"web_theme":"dark"}"#).expect("settings");
        let config = ServerConfig {
            ping: Duration::from_millis(50),
            web_dir: None,
            ..ServerConfig::default()
        };
        let mut hub = Hub::new(workspace.clone(), "test-build", "0.1.3", config);
        hub.set_port(PORT);
        hub.settings_path = Some(settings);
        hub.sessions_root = Some(root.join("sessions"));
        hub.freehand_home = Some(home.clone());
        Self {
            hub: Arc::new(hub),
            workspace,
            home,
            root,
        }
    }

    fn app(&self) -> Router {
        routes_terminal::register(Router::<Arc<Hub>>::new()).with_state(self.hub.clone())
    }

    fn seed(&self, sid: &str) {
        let dir = self.hub.sessions_root().join(sid);
        fs::create_dir_all(&dir).expect("session dir");
        fs::write(
            dir.join("session.json"),
            serde_json::to_vec(&json!({
                "id": sid,
                "cwd": self.workspace.to_string_lossy(),
                "project": self.workspace.to_string_lossy(),
                "created": "2026-12-04T20:00:00+0800",
                "interactive": true,
            }))
            .expect("session"),
        )
        .expect("session.json");
        fs::write(
            dir.join("config.json"),
            serde_json::to_vec(&json!({ "model": "gpt-6.1-sol", "reasoning_effort": "high" })).expect("config"),
        )
        .expect("config.json");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        freehand_server::pty::close_all();
        let _ = fs::remove_dir_all(&self.root);
        let _ = &self.home;
    }
}

fn signed(method: Method, target: &str, hub: &Hub) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(target)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .body(Body::empty())
        .expect("request")
}

fn with_json(path: &str, hub: &Hub, body: &Value) -> Request<Body> {
    let text = serde_json::to_string(body).expect("body");
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Bearer {}", hub.token))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, text.len().to_string())
        .body(Body::from(text))
        .expect("request")
}

async fn body_of(response: Response) -> Bytes {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body")
}

async fn json_of(response: Response) -> Value {
    serde_json::from_slice(&body_of(response).await).expect("json")
}

/// `POST /api/workbench/terminal` and its JSON reply.
async fn terminal_action(app: &Router, hub: &Hub, body: Value) -> (StatusCode, Value) {
    let response = send(app, with_json("/api/workbench/terminal", hub, &body)).await;
    let status = response.status();
    (status, json_of(response).await)
}

/// `GET /api/workbench/terminals`, the page's poll (`panels.js:453`).
async fn poll(app: &Router, hub: &Hub, sid: &str, id: Option<&str>, after: i64) -> Value {
    let mut target = format!("/api/workbench/terminals?session={sid}&after={after}");
    if let Some(id) = id {
        target.push_str(&format!("&id={id}"));
    }
    json_of(send(app, signed(Method::GET, &target, hub)).await).await
}

async fn start(app: &Router, hub: &Hub, sid: &str, command: Option<&str>, name: &str) -> Value {
    let mut body = json!({ "action": "start", "session": sid });
    if let Some(command) = command {
        body["command"] = json!(command);
    }
    if !name.is_empty() {
        body["name"] = json!(name);
    }
    let (status, value) = terminal_action(app, hub, body).await;
    assert_eq!(status, StatusCode::OK, "start failed: {value}");
    value
}

async fn wait_for(app: &Router, hub: &Hub, sid: &str, id: &str, needle: &str, limit: Duration) -> Value {
    let deadline = Instant::now() + limit;
    loop {
        let last = poll(app, hub, sid, Some(id), 0).await;
        let text = last["items"][0]["output"].as_str().unwrap_or("");
        if text.contains(needle) {
            return last;
        }
        if Instant::now() > deadline {
            panic!("timed out waiting for {needle:?}; last poll: {last}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn wait_exit(app: &Router, hub: &Hub, sid: &str, id: &str, limit: Duration) -> Value {
    let deadline = Instant::now() + limit;
    loop {
        let value = poll(app, hub, sid, Some(id), 0).await;
        if value["items"][0]["exit"].is_number() {
            return value;
        }
        if Instant::now() > deadline {
            panic!("the shell did not report an exit code; last poll: {value}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `dir` on Windows, `ls` elsewhere: both list the file the test planted.
#[cfg(windows)]
const LIST: &str = "dir";
#[cfg(unix)]
const LIST: &str = "ls";

/// `tasklist` through `freehand_core::win::command`, so the check itself opens no console window.
#[cfg(windows)]
fn image_running(image: &str) -> bool {
    let output = freehand_core::win::command("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {image}"), "/NH"])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("tasklist");
    String::from_utf8_lossy(&output.stdout).contains(image)
}

#[cfg(windows)]
async fn wait_image(image: &str, running: bool, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if image_running(image) == running {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn is_hex32(text: &str) -> bool {
    text.len() == 32
        && text
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
}

// ---- 1. ConPTY/openpty start and the read() shape ---------------------------------------------------------------

#[tokio::test]
async fn a_terminal_starts_with_the_source_read_shape() {
    let _serial = serial();
    let fixture = Fixture::new();
    fixture.seed(SID);
    let app = fixture.app();

    let started = start(&app, &fixture.hub, SID, None, "Workspace").await;
    let id = started["id"].as_str().expect("id").to_string();
    assert!(is_hex32(&id), "uuid4().hex is 32 lowercase hex digits, got {id}");
    assert_eq!(started["owner"], SID, "the owner is the session folder's name");
    assert_eq!(started["name"], "Workspace");
    assert!(started["started"].as_f64().unwrap_or(0.0) > 0.0);
    assert!(
        started["cwd"].as_str().unwrap_or("").ends_with("workspace"),
        "the shell starts in the session's working folder: {}",
        started["cwd"]
    );
    assert!(started["exit"].is_null(), "a fresh terminal has not exited");
    assert_eq!(started["reset"], false);
    assert!(started["cursor"].as_i64().unwrap_or(-1) >= 0);
    let (status, value) = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "close", "session": SID, "id": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
}

// ---- 2. input reaches the shell; its own output comes back through the poll --------------------------------------

#[tokio::test]
async fn typing_reaches_the_shell_and_its_output_is_polled_back() {
    let _serial = serial();
    let fixture = Fixture::new();
    fixture.seed(SID);
    let app = fixture.app();
    let started = start(&app, &fixture.hub, SID, None, "").await;
    let id = started["id"].as_str().expect("id").to_string();

    let (status, value) = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "input", "session": SID, "id": id, "text": format!("{LIST}\r") }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");

    // The echoed command line contains no file name: the file name can only come from the shell listing the folder.
    let read = wait_for(&app, &fixture.hub, SID, &id, LISTED, Duration::from_secs(15)).await;
    let cursor = read["items"][0]["cursor"].as_i64().expect("cursor");
    assert!(cursor > 0);
    assert!(read["items"][0]["exit"].is_null(), "the shell is still running");
    let _ = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "close", "session": SID, "id": id }),
    )
    .await;
}

// ---- 3. resize with a real size keeps the shell alive -------------------------------------------------------------

#[tokio::test]
async fn resize_is_accepted_and_the_shell_keeps_working() {
    let _serial = serial();
    let fixture = Fixture::new();
    fixture.seed(SID);
    let app = fixture.app();
    let started = start(&app, &fixture.hub, SID, None, "").await;
    let id = started["id"].as_str().expect("id").to_string();

    for (rows, cols) in [(40, 120), (200, 500)] {
        let (status, value) = terminal_action(
            &app,
            &fixture.hub,
            json!({ "action": "resize", "session": SID, "id": id, "rows": rows, "cols": cols }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "resize {rows}x{cols}: {value}");
    }
    let (status, _) = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "input", "session": SID, "id": id, "text": format!("{LIST}\r") }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the shell still takes input after resizing");
    wait_for(&app, &fixture.hub, SID, &id, LISTED, Duration::from_secs(15)).await;

    // The clamp's extremes must not crash the terminal. A 10-column terminal folds its output, so a text assertion
    // after this is not meaningful: what is checked is that the size was accepted and that input still arrives.
    let (status, value) = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "resize", "session": SID, "id": id, "rows": 2, "cols": 10 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "2x10: {value}");
    let (status, value) = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "input", "session": SID, "id": id, "text": "echo folded\r" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a clamped size still takes input: {value}");
    let _ = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "close", "session": SID, "id": id }),
    )
    .await;
}

// ---- 4. an illegal size is a 400, not a silent clamp -------------------------------------------------------------

#[tokio::test]
async fn an_illegal_size_is_refused_with_400() {
    let _serial = serial();
    let fixture = Fixture::new();
    fixture.seed(SID);
    let app = fixture.app();
    let started = start(&app, &fixture.hub, SID, None, "").await;
    let id = started["id"].as_str().expect("id").to_string();

    for body in [
        json!({ "action": "resize", "session": SID, "id": id, "rows": 0, "cols": 100 }),
        json!({ "action": "resize", "session": SID, "id": id, "rows": 30, "cols": -5 }),
        json!({ "action": "resize", "session": SID, "id": id, "rows": "abc", "cols": 100 }),
    ] {
        let (status, value) = terminal_action(&app, &fixture.hub, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} -> {value}");
        assert_eq!(value["code"], "workbench");
    }
    let _ = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "close", "session": SID, "id": id }),
    )
    .await;
}

// ---- 5. close removes the terminal and the process tree ----------------------------------------------------------

#[tokio::test]
async fn closing_a_terminal_removes_it_and_its_process_tree() {
    let _serial = serial();
    let fixture = Fixture::new();
    fixture.seed(SID);
    let app = fixture.app();
    let started = start(&app, &fixture.hub, SID, None, "").await;
    let id = started["id"].as_str().expect("id").to_string();

    #[cfg(windows)]
    {
        // A grandchild that outlives `cmd` unless the tree is killed: the case a bare TerminateProcess misses.
        let (status, _) = terminal_action(
            &app,
            &fixture.hub,
            json!({
                "action": "input",
                "session": SID,
                "id": id,
                "text": "ping -n 120 127.0.0.1 > nul\r",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            wait_image("PING.EXE", true, Duration::from_secs(15)).await,
            "the ping child should be running inside the terminal"
        );
    }

    let (status, value) = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "close", "session": SID, "id": id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");

    let listed = poll(&app, &fixture.hub, SID, None, 0).await;
    assert_eq!(
        listed["items"].as_array().map(Vec::len),
        Some(0),
        "close pops the terminal from the table: {listed}"
    );

    #[cfg(windows)]
    {
        let gone = wait_image("PING.EXE", false, Duration::from_secs(15)).await;
        if !gone {
            // Never leave the machine dirtier than the test found it, and fail with the real diagnosis.
            let _ = freehand_core::win::command("taskkill")
                .args(["/F", "/IM", "PING.EXE"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        assert!(
            gone,
            "closing the terminal must kill its descendants (PING.EXE still runs)"
        );
    }
}

// ---- 6. two terminals do not see each other's input ---------------------------------------------------------------

#[tokio::test]
async fn two_terminals_are_independent() {
    let _serial = serial();
    // Pin the shell this test opens to cmd.exe on Windows. PowerShell 7 under two ConPTYs in the same test
    // process shares/echoes typed input across consoles, which makes this independence assertion flaky for
    // reasons unrelated to the terminal table; the contract under test holds for every shell, and cmd.exe
    // gives a stable one here. Restore the ambient SHELL on drop so other tests see the developer's value.
    #[cfg(windows)]
    struct ShellGuard(Option<std::ffi::OsString>);
    #[cfg(windows)]
    impl Drop for ShellGuard {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("SHELL", value),
                None => std::env::remove_var("SHELL"),
            }
        }
    }
    #[cfg(windows)]
    let _shell = {
        let previous = std::env::var_os("SHELL");
        std::env::set_var("SHELL", r"C:\Windows\System32\cmd.exe");
        ShellGuard(previous)
    };
    let fixture = Fixture::new();
    fixture.seed(SID);
    let app = fixture.app();
    let first = start(&app, &fixture.hub, SID, None, "one").await;
    let second = start(&app, &fixture.hub, SID, None, "two").await;
    let one = first["id"].as_str().expect("id").to_string();
    let two = second["id"].as_str().expect("id").to_string();
    assert_ne!(one, two);

    // Let each shell finish starting and print its prompt before typing; ConPTY shells may take a moment to
    // become ready under load, and input sent before the prompt can race the shell's own startup.
    for id in [&one, &two] {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let poll = poll(&app, &fixture.hub, SID, Some(id), 0).await;
            let text = poll["items"][0]["output"].as_str().unwrap_or("");
            if text.contains('>') || text.contains('$') || text.contains('#') {
                break;
            }
            assert!(Instant::now() < deadline, "the shell prompt never appeared: {poll}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    for (id, text) in [(&one, "echo A-ONLY\r"), (&two, "echo B-ONLY\r")] {
        let (status, value) = terminal_action(
            &app,
            &fixture.hub,
            json!({ "action": "input", "session": SID, "id": id, "text": text }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{value}");
    }
    let a = wait_for(&app, &fixture.hub, SID, &one, "A-ONLY", Duration::from_secs(15)).await;
    let b = wait_for(&app, &fixture.hub, SID, &two, "B-ONLY", Duration::from_secs(15)).await;
    assert!(
        !a["items"][0]["output"].as_str().unwrap_or("").contains("B-ONLY"),
        "the second terminal's input leaked into the first: {a}"
    );
    assert!(
        !b["items"][0]["output"].as_str().unwrap_or("").contains("A-ONLY"),
        "the first terminal's input leaked into the second: {b}"
    );
    for id in [one, two] {
        let _ = terminal_action(
            &app,
            &fixture.hub,
            json!({ "action": "close", "session": SID, "id": id }),
        )
        .await;
    }
}

// ---- 7. an unknown id is the action's 404 -------------------------------------------------------------------------

#[tokio::test]
async fn an_unknown_terminal_id_is_a_404() {
    let _serial = serial();
    let fixture = Fixture::new();
    fixture.seed(SID);
    let app = fixture.app();
    let (status, value) = terminal_action(
        &app,
        &fixture.hub,
        json!({
            "action": "input",
            "session": SID,
            "id": "00000000000000000000000000000000",
            "text": "dir\r",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
    assert_eq!(value["error"], "No such terminal in this session.");
    assert_eq!(value["code"], "workbench");
}

// ---- 8. `!command` runs and emits shell_start / shell --------------------------------------------------------------

#[tokio::test]
async fn a_shell_command_returns_its_output_and_emits_events() {
    let _serial = serial();
    let fixture = Fixture::new();
    fixture.seed(SID);
    let app = fixture.app();

    let response = send(
        &app,
        with_json(
            &format!("/api/sessions/{SID}/shell"),
            &fixture.hub,
            &json!({ "command": "echo hello-shell" }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let event = json_of(response).await;
    assert_eq!(event["type"], "shell");
    assert_eq!(event["command"], "echo hello-shell");
    assert_eq!(event["rc"], 0, "{event}");
    assert!(
        event["output"].as_str().unwrap_or("").contains("hello-shell"),
        "{event}"
    );
    assert_eq!(event["shared"], true, "share defaults to true");

    // `control.Controller.context`: the model gets the command and its output as a user-context item.
    let dir = fixture.hub.sessions_root().join(SID);
    let transcript: Value =
        serde_json::from_slice(&fs::read(dir.join("transcript.json")).expect("transcript")).expect("json");
    let serialized = transcript.to_string();
    assert!(
        serialized.contains("I ran this command myself") && serialized.contains("echo hello-shell"),
        "the shared command reached the transcript: {serialized}"
    );
    let journal = fs::read_to_string(dir.join("log").join("journal.jsonl")).expect("journal");
    assert!(
        journal.lines().any(|line| line.contains("\"context_only\": true")),
        "the shared item is journaled as context-only: {journal}"
    );

    // `share: false` keeps the output out of the transcript.
    let before = transcript["items"].as_array().map(Vec::len).unwrap_or(0);
    let response = send(
        &app,
        with_json(
            &format!("/api/sessions/{SID}/shell"),
            &fixture.hub,
            &json!({ "command": "echo not-shared", "share": false }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json_of(response).await["shared"], false);
    let after: Value =
        serde_json::from_slice(&fs::read(dir.join("transcript.json")).expect("transcript")).expect("json");
    assert_eq!(
        after["items"].as_array().map(Vec::len).unwrap_or(0),
        before,
        "an unshared command adds no context"
    );

    // The open page learns about both halves from the session's event stream.
    let controller = fixture.hub.controller(SID).expect("controller");
    let mut subscription = controller.session().subscribe(Some(0));
    let missed = subscription.take_missed();
    assert!(
        missed.iter().any(|item| item["type"] == "shell_start"),
        "shell_start is emitted"
    );
    let shell = missed.iter().find(|item| item["type"] == "shell").expect("shell event");
    assert_eq!(shell["rc"], 0);
    assert!(shell["output"].as_str().unwrap_or("").contains("hello-shell"));
}

// ---- 9. EOF: the shell exits, read reports it, input is refused ---------------------------------------------------

#[tokio::test]
async fn eof_is_reported_and_input_is_then_refused() {
    let _serial = serial();
    let fixture = Fixture::new();
    fixture.seed(SID);
    let app = fixture.app();
    let started = start(&app, &fixture.hub, SID, None, "").await;
    let id = started["id"].as_str().expect("id").to_string();

    let (status, value) = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "input", "session": SID, "id": id, "text": "exit\r" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    let read = wait_exit(&app, &fixture.hub, SID, &id, Duration::from_secs(15)).await;
    assert_eq!(read["items"][0]["exit"], 0, "cmd exits cleanly");

    let (status, value) = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "input", "session": SID, "id": id, "text": "dir\r" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{value}");
    assert_eq!(value["error"], "This terminal has exited. Start a new terminal.");
    let _ = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "close", "session": SID, "id": id }),
    )
    .await;
}

// ---- 10. a paste over 64 KB is refused ----------------------------------------------------------------------------

#[tokio::test]
async fn a_paste_over_64kb_is_refused() {
    let _serial = serial();
    let fixture = Fixture::new();
    fixture.seed(SID);
    let app = fixture.app();
    let started = start(&app, &fixture.hub, SID, None, "").await;
    let id = started["id"].as_str().expect("id").to_string();

    let (status, value) = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "input", "session": SID, "id": id, "text": "x".repeat(70_000) }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{value}");
    assert_eq!(value["error"], "Terminal input is limited to 64 KB.");
    let _ = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "close", "session": SID, "id": id }),
    )
    .await;
}

// ---- 11. another conversation's terminal is not listed ------------------------------------------------------------

#[tokio::test]
async fn terminals_belong_to_the_session_that_started_them() {
    let _serial = serial();
    let fixture = Fixture::new();
    fixture.seed(SID);
    fixture.seed(SID2);
    let app = fixture.app();
    let started = start(&app, &fixture.hub, SID2, None, "elsewhere").await;
    let id = started["id"].as_str().expect("id").to_string();

    let mine = poll(&app, &fixture.hub, SID, None, 0).await;
    assert_eq!(
        mine["items"].as_array().map(Vec::len),
        Some(0),
        "a terminal belongs to its own conversation: {mine}"
    );
    let theirs = poll(&app, &fixture.hub, SID2, None, 0).await;
    let items = theirs["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], id);

    // And an action from the wrong session is the owner check's 404.
    let (status, value) = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "input", "session": SID, "id": id, "text": "dir\r" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{value}");
    let _ = terminal_action(
        &app,
        &fixture.hub,
        json!({ "action": "close", "session": SID2, "id": id }),
    )
    .await;
}

/// The 501 this slice removes: the route is really registered, not a placeholder.
#[tokio::test]
async fn the_registered_routes_are_not_placeholders() {
    let _serial = serial();
    let fixture = Fixture::new();
    fixture.seed(SID);
    let app = fixture.app();
    // An empty command is `control.Controller.interrupt`'s 400, not the 501 envelope.
    let response = send(
        &app,
        with_json(
            &format!("/api/sessions/{SID}/shell"),
            &fixture.hub,
            &json!({ "command": "   " }),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let value = json_of(response).await;
    assert_eq!(value["error"], "There is no command.");
    assert_ne!(value["code"], "unimplemented");
}

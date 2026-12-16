//! Provider-level tests for `providers.Copilot`.
//!
//! Copilot is exercised offline, like upstream's own `test_copilot.py`: the official SDK is never installed here and
//! no real service is contacted. The adapter on the other side of the line protocol is the fake in
//! `tests/fixtures/fake_copilot_bridge.py`, which is a copy of the fake the core transport tests use (see that file's
//! docstring for the provenance and the extensions made for this layer).
//!
//! Two entry points are covered:
//!
//! * [`Copilot`] — the session-scoped provider object, driven through the *injected* transport
//!   (`Bridge::with_command_for_test`, no interpreter probe needed): request body key order, event relay, reply
//!   mapping, adapter reuse, `close` restart, and every adapter failure mapped to `HTTPStatusError(status, message)`.
//! * [`freehand_providers::send::send`] — the generic dispatcher's Copilot route, which must answer the `INSTALL`
//!   `400` without making an HTTP request when no runtime is installed.
//!
//! The runtime-absent branch needs no Python at all; the injected-bridge tests skip (printing `SKIP`) on a machine
//! with no interpreter, the same policy the core tests use.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use freehand_core::copilot::Bridge;
use freehand_providers::copilot::{self, Copilot, INSTALL, REJECT, TRANSPORT};
use freehand_providers::provider::Provider;
use freehand_providers::send::{self, HttpOnce, SendConfig, SendReply, StreamObserver};
use serde_json::{json, Value};

/// Environment mutation, the process-wide `available()` cache and the adapter child count are shared by every test in
/// this binary, so the tests that touch them run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A self-removing temporary directory (no external `tempfile` dependency in this crate).
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fh-provider-copilot-{tag}-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("create temporary directory");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Set (or remove) one process environment variable and restore it when the guard drops.
struct EnvGuard {
    key: String,
    previous: Option<OsString>,
}

impl EnvGuard {
    fn set(key: &str, value: &Path) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self {
            key: key.to_string(),
            previous,
        }
    }

    fn remove(key: &str) -> Self {
        let previous = std::env::var_os(key);
        std::env::remove_var(key);
        Self {
            key: key.to_string(),
            previous,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(&self.key, value),
            None => std::env::remove_var(&self.key),
        }
    }
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake_copilot_bridge.py")
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        for candidate in [directory.join(name), directory.join(format!("{name}.exe"))] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// The interpreter that runs the fake adapter as a plain script. It needs only the standard library, so the bundled
/// embeddable distribution on this audit machine is enough; no `freehand` package copy is required.
fn find_python() -> Option<PathBuf> {
    for key in ["FREEHAND_TEST_PYTHON", "FREEHAND_TEST_PYTHON_BASE"] {
        if let Some(value) = std::env::var_os(key) {
            let candidate = PathBuf::from(value);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(found) = find_on_path("python").or_else(|| find_on_path("python3")) {
        return Some(found);
    }
    let bundled = PathBuf::from(r"E:\Agent\.py-embed\python.exe");
    bundled.is_file().then_some(bundled)
}

/// The provider with the fake adapter injected: `Bridge::with_command_for_test` runs the fixture as a script, which is
/// the same line protocol the production `-u -m freehand.copilot_bridge` speaks.
fn injected(home: &Path, python: &Path) -> Copilot {
    let bridge = Bridge::with_command_for_test(
        home.to_path_buf(),
        python.to_path_buf(),
        vec![fixture().to_string_lossy().into_owned()],
    );
    Copilot::with_bridge_for_test(home.to_path_buf(), bridge)
}

fn send_config(config: Value, home: &Path) -> SendConfig {
    let mut cfg = SendConfig::new(Provider::Copilot, config);
    cfg.copilot_home = Some(home.to_path_buf());
    cfg
}

fn items() -> Vec<Value> {
    vec![json!({"role": "user", "content": "hello"})]
}

fn tools() -> Vec<Value> {
    vec![json!({"name": "bash", "description": "Run a shell command", "parameters": {"type": "object"}})]
}

/// Collect what the provider relayed to `agent._on_stream` in order.
fn recording_observer() -> (StreamObserver, Arc<Mutex<Vec<(String, Value)>>>) {
    let seen: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let observer: StreamObserver =
        Arc::new(move |event: &str, data: Value| sink.lock().unwrap().push((event.to_string(), data)));
    (observer, seen)
}

fn read_log(path: &Path) -> Vec<Value> {
    let text = fs::read_to_string(path).expect("the fake adapter wrote its request log");
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("a logged request line is JSON"))
        .collect()
}

fn start_count(path: &Path) -> usize {
    fs::read_to_string(path)
        .map(|text| text.lines().filter(|line| line == &"start").count())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------------------------------
// The unavailable runtime branch (no Python required).

#[test]
fn a_missing_runtime_is_the_install_sentence_and_a_400() {
    let _guard = serial();
    let temp = TempDir::new("unavailable");
    // The probe is process-wide; pin it without spawning anything. `FREEHAND_COPILOT_PYTHON` is unset on this machine
    // anyway, but the pin keeps the test independent of the developer's environment.
    freehand_core::copilot::set_available_cache(Some(false));
    let _env = EnvGuard::remove(freehand_core::copilot::ENV_PYTHON);

    let mut provider = Copilot::new(temp.path());
    let error = provider
        .send(
            &items(),
            &send_config(json!({"model": "auto"}), temp.path()),
            &tools(),
            None,
        )
        .expect_err("no interpreter means no call");
    assert_eq!(error.status(), 400, "CopilotError's default status");
    assert_eq!(error.body(), INSTALL);
    assert!(error.body().contains("Python 3.11+"), "{}", error.body());
    assert!(error.body().contains("freehand-ai[copilot]"), "{}", error.body());
    // `HTTPStatusError(400, <text>)`: the message is the body, not a JSON envelope.
    assert_eq!(error.code(), None);
    assert!(!provider.is_running(), "no adapter may be left running");

    freehand_core::copilot::set_available_cache(None);
}

/// A real `FREEHAND_COPILOT_PYTHON` whose interpreter cannot import the adapter (`import copilot,
/// freehand.copilot_bridge` fails) is the "probe failed" half of the absent branch, not the "variable unset" half.
#[test]
fn a_configured_interpreter_that_fails_the_probe_is_unavailable() {
    let _guard = serial();
    let temp = TempDir::new("probe-failed");
    let Some(python) = find_python() else {
        eprintln!("SKIP a_configured_interpreter_that_fails_the_probe_is_unavailable: no Python interpreter");
        return;
    };
    let _env = EnvGuard::set(freehand_core::copilot::ENV_PYTHON, &python);
    // The bundled interpreter has no `copilot` or `freehand.copilot_bridge` module, so the honest probe says no.
    assert!(
        !freehand_core::copilot::probe_available(),
        "the probe must not trust an interpreter that cannot import the adapter"
    );

    let mut provider = Copilot::new(temp.path());
    let error = provider
        .send(
            &items(),
            &send_config(json!({"model": "auto"}), temp.path()),
            &tools(),
            None,
        )
        .expect_err("a failed probe is an absent runtime");
    assert_eq!(error.status(), 400);
    assert_eq!(error.body(), INSTALL);
    assert!(!provider.is_running());
    freehand_core::copilot::set_available_cache(None);
}

/// The generic dispatcher routes Copilot to the adapter path, not to HTTP: with no runtime the answer is still the
/// adapter's `INSTALL` `400`, which proves no `HttpOnce::post` ran.
#[tokio::test]
async fn the_http_send_entry_point_never_posts_for_copilot() {
    let _guard = serial();
    let temp = TempDir::new("dispatch");
    freehand_core::copilot::set_available_cache(Some(false));
    let _env = EnvGuard::remove(freehand_core::copilot::ENV_PYTHON);

    let cfg = send_config(json!({"model": "auto", "prompt": "p"}), temp.path());
    let error = send::send(&items(), &cfg, &tools(), &NoHttp)
        .await
        .expect_err("the adapter is missing");
    assert_eq!(error.status(), 400);
    assert_eq!(error.body(), INSTALL);
    // `request_url` must refuse to build a URL for Copilot at all (its endpoint is empty by design).
    assert_eq!(send::request_url(&cfg).unwrap_err().status(), 0);

    freehand_core::copilot::set_available_cache(None);
}

struct NoHttp;

impl HttpOnce for NoHttp {
    fn post<'a>(
        &'a self,
        _url: &'a str,
        _headers: Vec<(String, String)>,
        _body: Vec<u8>,
    ) -> Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<freehand_providers::transport::Response, freehand_providers::ModelError>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async {
            Err(freehand_providers::ModelError::new(
                0,
                "the Copilot path must not make an HTTP request",
            ))
        })
    }
}

#[test]
fn invalid_settings_are_rejected_before_the_adapter_is_started() {
    let _guard = serial();
    let temp = TempDir::new("reject");
    let counter = temp.path().join("starts.log");
    let _counter_env = EnvGuard::set("FAKE_BRIDGE_COUNTER", &counter);
    let Some(python) = find_python() else {
        eprintln!("SKIP invalid_settings_are_rejected_before_the_adapter_is_started: no Python interpreter");
        return;
    };

    // Upstream's `test_invalid_copilot_settings_never_start_the_adapter` (`test_copilot.test_invalid_copilot_settings_never_start_the_adapter`): a custom
    // endpoint is refused before `copilot.Bridge` is even constructed.
    let mut provider = injected(temp.path(), &python);
    let error = provider
        .send(
            &items(),
            &send_config(json!({"model": "m", "api_base": "https://example.com"}), temp.path()),
            &tools(),
            None,
        )
        .expect_err("a custom endpoint is rejected");
    assert_eq!(error.status(), 400);
    assert_eq!(error.body(), REJECT);
    assert!(error.body().contains("official SDK"), "{}", error.body());
    assert_eq!(
        start_count(&counter),
        0,
        "the adapter must not start for an invalid setting"
    );
    assert!(!provider.is_running());
}

// ---------------------------------------------------------------------------------------------------------------------
// Round trips through the injected fake adapter.

/// The whole provider round trip: body order, event relay, reply mapping, and adapter reuse on the second turn.
#[test]
fn a_call_sends_upstreams_body_relays_events_and_reuses_the_adapter() {
    let _guard = serial();
    let temp = TempDir::new("round-trip");
    let log = temp.path().join("requests.log");
    let counter = temp.path().join("starts.log");
    let _log_env = EnvGuard::set("FAKE_BRIDGE_LOG", &log);
    let _counter_env = EnvGuard::set("FAKE_BRIDGE_COUNTER", &counter);
    let Some(python) = find_python() else {
        eprintln!("SKIP a_call_sends_upstreams_body_relays_events_and_reuses_the_adapter: no Python interpreter");
        return;
    };

    let (observer, seen) = recording_observer();
    let mut provider = injected(temp.path(), &python);
    let cfg = send_config(
        json!({"model": "test-model", "prompt": "the system prompt", "reasoning_effort": "low"}),
        temp.path(),
    );

    let reply = provider
        .send(&items(), &cfg, &tools(), Some(&observer))
        .expect("a completed turn");
    // `notify` relays the adapter's `{"event","data"}` line verbatim; the default prompt gets one text delta.
    assert_eq!(
        *seen.lock().unwrap(),
        vec![("response.output_text.delta".to_string(), json!({"delta": "hello"}))]
    );
    // The result is mapped like a Chat reply: `output` is the assistant message, `usage` passes through.
    assert_eq!(reply.items, vec![json!({"text": "hello"})]);
    assert_eq!(reply.status, "completed");
    assert_eq!(reply.model, Some(json!("test-model")));
    assert_eq!(reply.usage, Value::Null);
    assert_eq!(reply.stop_reason, None);
    assert_eq!(reply.incomplete_details, None);
    assert_eq!(reply.refusal, None);
    assert_eq!(TRANSPORT, "copilot-sdk");

    // The request line is `json.dumps({"operation": "call", **body})`: operation first, then the five body keys in
    // upstream's order (`providers.Responses.body`).
    let first = &read_log(&log)[0];
    let keys: Vec<&str> = first.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["operation", "model", "prompt", "items", "tools", "effort"],
        "the adapter reads a dict, but its order is the contract"
    );
    assert_eq!(first["operation"], json!("call"));
    assert_eq!(first["model"], json!("test-model"));
    assert_eq!(first["prompt"], json!("the system prompt"));
    assert_eq!(first["items"], json!(items()));
    assert_eq!(first["tools"], json!(tools()));
    assert_eq!(first["effort"], json!("low"));

    // Second turn: the same child process answers, so only one start was recorded.
    let second = provider
        .send(&items(), &cfg, &tools(), Some(&observer))
        .expect("a reused turn");
    assert_eq!(second.items, vec![json!({"text": "hello"})]);
    assert_eq!(read_log(&log).len(), 2);
    assert_eq!(start_count(&counter), 1, "the adapter is reused across turns");

    // `close()` releases it; the next call starts a new child, exactly like the bridge's start() reuse rule.
    provider.close();
    assert!(!provider.is_running());
    provider
        .send(&items(), &cfg, &tools(), None)
        .expect("a turn after close");
    assert_eq!(start_count(&counter), 2);
}

/// The adapter streams several events before its result; the provider relays every one in arrival order, with the
/// adapter's own Responses names.
#[test]
fn every_adapter_event_reaches_the_observer_in_order() {
    let _guard = serial();
    let temp = TempDir::new("events");
    let Some(python) = find_python() else {
        eprintln!("SKIP every_adapter_event_reaches_the_observer_in_order: no Python interpreter");
        return;
    };
    let (observer, seen) = recording_observer();
    let mut provider = injected(temp.path(), &python);
    let reply = provider
        .send(
            &items(),
            &send_config(json!({"model": "m", "prompt": "__reasoning__"}), temp.path()),
            &tools(),
            Some(&observer),
        )
        .expect("a reasoning turn");

    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            ("response.reasoning_summary_part.added".to_string(), json!({})),
            (
                "response.reasoning_summary_text.delta".to_string(),
                json!({"delta": "why"})
            ),
            ("response.output_text.delta".to_string(), json!({"delta": "answer"})),
        ]
    );
    assert_eq!(
        reply.items,
        vec![json!({"role": "assistant", "content": "answer", "reasoning_content": "why"})]
    );
    // The adapter's usage object is already Responses-shaped; the provider passes it through untouched.
    assert_eq!(
        reply.usage,
        json!({
            "input_tokens": 12,
            "output_tokens": 3,
            "input_tokens_details": {"cached_tokens": 4, "cache_write_tokens": 1},
        })
    );
    assert_eq!(reply.status, "completed");
}

/// A non-`event` protocol line (the login notice) is not a stream event (`providers.Anthropic.send`).
#[test]
fn a_login_notice_is_not_relayed_as_a_stream_event() {
    let _guard = serial();
    let temp = TempDir::new("login-notice");
    let Some(python) = find_python() else {
        eprintln!("SKIP a_login_notice_is_not_relayed_as_a_stream_event: no Python interpreter");
        return;
    };
    let (observer, seen) = recording_observer();
    let mut provider = injected(temp.path(), &python);
    provider
        .send(
            &items(),
            &send_config(json!({"model": "m", "prompt": "__login_notice__"}), temp.path()),
            &tools(),
            Some(&observer),
        )
        .expect("a turn after a login notice");
    assert_eq!(
        *seen.lock().unwrap(),
        vec![("response.output_text.delta".to_string(), json!({"delta": "hello"}))]
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// Reply mapping (`Turn.result` shapes, `copilot_bridge.Turn.result`).

#[test]
fn incomplete_and_refused_results_keep_their_extras() {
    let _guard = serial();
    let temp = TempDir::new("extras");
    let Some(python) = find_python() else {
        eprintln!("SKIP incomplete_and_refused_results_keep_their_extras: no Python interpreter");
        return;
    };
    let mut provider = injected(temp.path(), &python);

    let incomplete: SendReply = provider
        .send(
            &items(),
            &send_config(json!({"model": "m", "prompt": "__incomplete__"}), temp.path()),
            &tools(),
            None,
        )
        .expect("an incomplete turn is a reply, not an error");
    assert_eq!(incomplete.status, "incomplete");
    assert_eq!(
        incomplete.incomplete_details,
        Some(json!({"reason": "max_output_tokens"}))
    );
    assert_eq!(incomplete.items, vec![json!({"role": "assistant", "content": "half"})]);

    let refusal = provider
        .send(
            &items(),
            &send_config(json!({"model": "m", "prompt": "__refusal__"}), temp.path()),
            &tools(),
            None,
        )
        .expect("a refusal is a reply, not an error");
    assert_eq!(refusal.status, "completed");
    assert_eq!(refusal.refusal, Some(json!({"type": "content_filter"})));
    assert_eq!(refusal.items, vec![json!({})]);
}

/// The adapter's usage object already carries the four Responses keys; a cache-write counter must survive.
#[test]
fn usage_is_the_adapters_responses_shaped_counters_unchanged() {
    let _guard = serial();
    let temp = TempDir::new("usage");
    let Some(python) = find_python() else {
        eprintln!("SKIP usage_is_the_adapters_responses_shaped_counters_unchanged: no Python interpreter");
        return;
    };
    let mut provider = injected(temp.path(), &python);
    let reply = provider
        .send(
            &items(),
            &send_config(json!({"model": "m", "prompt": "__usage_details__"}), temp.path()),
            &tools(),
            None,
        )
        .expect("a completed turn");
    assert_eq!(
        reply.usage,
        json!({
            "input_tokens": 30,
            "output_tokens": 4,
            "input_tokens_details": {"cached_tokens": 7, "cache_write_tokens": 2},
        })
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// Adapter failures become `HTTPStatusError(status, str(exc))` (`providers.HTTPStatusError`).

#[test]
fn adapter_errors_keep_their_status_and_message() {
    let _guard = serial();
    let temp = TempDir::new("errors");
    let Some(python) = find_python() else {
        eprintln!("SKIP adapter_errors_keep_their_status_and_message: no Python interpreter");
        return;
    };
    let mut provider = injected(temp.path(), &python);

    // `CopilotError(message, status)`: the status crosses the pipe and becomes the HTTP status.
    let error = provider
        .send(
            &items(),
            &send_config(json!({"model": "m", "prompt": "__error__"}), temp.path()),
            &tools(),
            None,
        )
        .expect_err("an adapter error is not a reply");
    assert_eq!(error.status(), 401);
    assert_eq!(error.body(), "adapter says no");

    // No status on the wire: `int(message.get("status") or 400)` -> 400.
    let error = provider
        .send(
            &items(),
            &send_config(json!({"model": "m", "prompt": "__error_nostatus__"}), temp.path()),
            &tools(),
            None,
        )
        .expect_err("an adapter error is not a reply");
    assert_eq!(error.status(), 400);
    assert_eq!(error.body(), "adapter says no");

    // The adapter's frozen "not signed in" wording crosses the pipe intact, with its status.
    let error = provider
        .send(
            &items(),
            &send_config(json!({"model": "m", "prompt": "__not_signed_in__"}), temp.path()),
            &tools(),
            None,
        )
        .expect_err("not signed in is not a reply");
    assert_eq!(error.status(), 401);
    assert_eq!(
        error.body(),
        "Not signed in with GitHub Copilot. Run `freehand login copilot`."
    );
}

/// The read thread's two fixed failures (`copilot.Bridge.start.read`) reach the provider unchanged.
#[test]
fn transport_failures_keep_the_adapters_fixed_wording() {
    let _guard = serial();
    let temp = TempDir::new("transport-errors");
    let Some(python) = find_python() else {
        eprintln!("SKIP transport_failures_keep_the_adapters_fixed_wording: no Python interpreter");
        return;
    };

    // Invalid JSON on stdout: the fixed "invalid response" error, status 400.
    let mut provider = injected(temp.path(), &python);
    let error = provider
        .send(
            &items(),
            &send_config(json!({"model": "m", "prompt": "__invalid_json__"}), temp.path()),
            &tools(),
            None,
        )
        .expect_err("invalid protocol output is an error");
    assert_eq!(error.status(), 400);
    assert_eq!(error.body(), "The Copilot adapter sent an invalid response.");

    // `call` resets its deadline after every non-terminal message; with none at all, the idle timeout fires. The
    // timeout parsed is the session's `stream_idle_timeout_ms` (`response_timeout`), here 100 ms.
    let mut provider = injected(temp.path(), &python);
    let error = provider
        .send(
            &items(),
            &send_config(
                json!({"model": "m", "prompt": "__hang__", "stream_idle_timeout_ms": 100}),
                temp.path(),
            ),
            &tools(),
            None,
        )
        .expect_err("a silent adapter times out");
    assert_eq!(error.status(), 408);
    assert_eq!(error.body(), "Copilot timed out; retry or check your connection.");
    assert_eq!(
        copilot::response_timeout(&send_config(json!({"stream_idle_timeout_ms": 2500}), temp.path())),
        Duration::from_millis(2500)
    );
}

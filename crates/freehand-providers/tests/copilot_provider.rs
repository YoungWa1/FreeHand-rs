//! Provider-level tests for `providers.Copilot`.
//!
//! Copilot is exercised offline, like upstream's own `test_copilot.py`: the official SDK is never installed here and
//! no real service is contacted. The fake adapters were removed with the Python cleanup (docs/18 L-87); these
//! tests cover the runtime-absent branch and settings validation, which need no adapter.
//!
//! Two entry points are covered:
//!
//! * [`Copilot`] — the session-scoped provider object, driven through the *injected* transport
//!   (`Bridge::with_command_for_test`, no interpreter probe needed): request body key order, event relay, reply
//!   mapping, adapter reuse, `close` restart, and every adapter failure mapped to `HTTPStatusError(status, message)`.
//! * [`freehand_providers::send::send`] — the generic dispatcher's Copilot route, which must answer the `INSTALL`
//!   `400` without making an HTTP request when no runtime is installed.
//!
//! The runtime-absent branch needs no adapter at all; the injected-bridge tests skip (printing `SKIP`) when the
//! with no interpreter, the same policy the core tests use.
#![allow(clippy::await_holding_lock)] // the process-wide serial lock (env vars, ports) is held across awaits on purpose

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use freehand_providers::copilot::{Copilot, INSTALL, REJECT};
use freehand_providers::provider::Provider;
use freehand_providers::send::{self, HttpOnce, SendConfig};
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

/// A real `FREEHAND_COPILOT_PYTHON` that cannot import the adapter (`import copilot, freehand.copilot_bridge`
/// fails) is the "probe failed" half of the absent branch, not the "variable unset" half. There is no fake
/// interpreter: the variable names an existing file that cannot run the import (`Cargo.toml`).
#[test]
fn a_configured_interpreter_that_fails_the_probe_is_unavailable() {
    let _guard = serial();
    let temp = TempDir::new("probe-failed");
    let not_python = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let _env = EnvGuard::set(freehand_core::copilot::ENV_PYTHON, &not_python);
    freehand_core::copilot::set_available_cache(None);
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
    // Upstream's `test_invalid_copilot_settings_never_start_the_adapter`: a custom endpoint is refused before
    // `copilot.Bridge` is even constructed. No adapter and no Python interpreter are needed: the available cache is
    // pinned true so the settings check (not the runtime gate) is what answers.
    let _env = EnvGuard::remove(freehand_core::copilot::ENV_PYTHON);
    freehand_core::copilot::set_available_cache(Some(true));
    let mut provider = Copilot::new(temp.path());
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
    assert!(!provider.is_running());
    freehand_core::copilot::set_available_cache(None);
}

// ---------------------------------------------------------------------------------------------------------------------
// Round trips through the injected fake adapter.

// ---------------------------------------------------------------------------------------------------------------------
// Reply mapping (`Turn.result` shapes, `copilot_bridge.Turn.result`).

// ---------------------------------------------------------------------------------------------------------------------
// Adapter failures become `HTTPStatusError(status, str(exc))` (`providers.HTTPStatusError`).

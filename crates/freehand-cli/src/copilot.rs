//! The Copilot bridge: the CLI half of `runtime/copilot.py` (`login`, `logout`, `models`, `remember`, `available`,
//! `ready`).
//!
//! Upstream talks to the **official Copilot SDK** in a child Python process (`FREEHAND_COPILOT_PYTHON`, or an
//! importable `copilot` package) through the frozen `freehand.copilot_bridge` line protocol. The parent-process
//! transport is `freehand_core::copilot` (a line-by-line port of `runtime/copilot.py`); this module is the thin CLI
//! naming layer over it, kept because every command and both integration tests call the bridge through `crate::copilot`.
//!
//! It also owns the one deliberate difference the Rust process forces: the interpreter is only what
//! `FREEHAND_COPILOT_PYTHON` names (there is no `sys.executable`, and no `python3` guess), so `available()` is the
//! honest `import copilot, freehand.copilot_bridge` probe in `freehand-core`. When it is false every command degrades
//! with upstream's [`INSTALL`] sentence rather than pretending to sign someone in.
//!
//! The home directory is `auth.home()` (`$FREEHAND_HOME`, else `~/.freehand`) in production. Every entry point takes
//! it as a parameter instead of re-reading the environment, so a test can point it at an injected root the way
//! `auth::Store::at` does.

use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value};

/// `copilot.INSTALL`, the one sentence every unavailable path prints.
pub use freehand_core::copilot::INSTALL;

/// `copilot.CopilotError`: a failure the CLI prints as `Copilot sign-in failed: {message}` and the like. Its `status`
/// is the HTTP status the adapter reported (`400` when it reported none), as upstream's exception carries.
pub use freehand_core::copilot::CopilotError;

/// `providers.COPILOT`.
pub const PROVIDER: &str = "copilot";

/// `login` waits this long for the browser sign-in (`cli.login_copilot`: `timeout=600`).
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(600);
/// `copilot.invoke`'s own default (`copilot.invoke`: `timeout=300`), used by `logout`, `models` and `status`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);

/// `copilot.available()`: whether the official runtime can be reached at all.
#[allow(dead_code)] // kept as the last piece of `runtime/copilot.py`'s public surface; the CLI uses `ready`
pub fn available() -> bool {
    freehand_core::copilot::available()
}

/// `copilot.cached_status()`: the display metadata the last `login`/`status`/`logout` left in
/// `$FREEHAND_HOME/copilot-status.json`; `{}` for a missing, unreadable or non-object file.
///
/// Kept as the last piece of `runtime/copilot.py`'s public surface beside `available`/`ready`/`invoke`; the CLI prints
/// the sign-in through `ready`, so only tests and a future `status` renderer call it directly.
#[allow(dead_code)]
pub fn cached_status(home: &Path) -> Map<String, Value> {
    freehand_core::copilot::cached_status(home)
}

/// `copilot.ready()`: available **and** signed in (a cached status file or a GitHub token in the environment).
pub fn ready(home: &Path) -> bool {
    freehand_core::copilot::ready(home)
}

/// `copilot.remember(result["status"])` (`cli.cmd_models`, `ui.Interactive.status`): write the two display fields the model list
/// answer carries. A result with no `status` object writes nothing, which is upstream's `KeyError` guarded into a
/// no-op here because this surface has no exception to carry.
#[allow(dead_code)]
pub fn remember(home: &Path, status: &Value) {
    if let Some(status) = status.as_object() {
        freehand_core::copilot::remember(home, status);
    }
}

/// `copilot.invoke(operation, notify=…, timeout=…)`: one operation on a fresh bridge, closed on every path. `login`,
/// `status` and `logout` write the display metadata their answer carries; `models` deliberately does not (the
/// operation's result is `{"status", "models"}`, and upstream's callers pass `result["status"]` to `remember`).
#[allow(dead_code)]
pub fn invoke(
    home: &Path,
    operation: &str,
    notify: Option<&mut dyn FnMut(&Value)>,
    timeout: Duration,
) -> Result<Value, CopilotError> {
    freehand_core::copilot::invoke(home, operation, notify, timeout)
}

/// The one-shot operation as a value, so `login`/`logout` can be driven by a fake bridge in a test without a Python
/// interpreter. Implemented for every closure with this shape.
pub trait CopilotInvoke {
    fn invoke(
        &mut self,
        home: &Path,
        operation: &str,
        notify: Option<&mut dyn FnMut(&Value)>,
        timeout: Duration,
    ) -> Result<Value, CopilotError>;

    /// 0.1.4's `invoke(..., data=…)`. The default drops the data: a fake bridge in a test has no consent flow.
    fn invoke_data(
        &mut self,
        home: &Path,
        operation: &str,
        _data: Option<&serde_json::Map<String, Value>>,
        notify: Option<&mut dyn FnMut(&Value)>,
        timeout: Duration,
    ) -> Result<Value, CopilotError> {
        self.invoke(home, operation, notify, timeout)
    }
}

impl<F> CopilotInvoke for F
where
    F: FnMut(&Path, &str, Option<&mut dyn FnMut(&Value)>, Duration) -> Result<Value, CopilotError>,
{
    fn invoke(
        &mut self,
        home: &Path,
        operation: &str,
        notify: Option<&mut dyn FnMut(&Value)>,
        timeout: Duration,
    ) -> Result<Value, CopilotError> {
        self(home, operation, notify, timeout)
    }
}

/// [`invoke`] in the [`CopilotInvoke`] shape: the production implementation.
#[allow(dead_code)]
pub fn real_invoke(
    home: &Path,
    operation: &str,
    notify: Option<&mut dyn FnMut(&Value)>,
    timeout: Duration,
) -> Result<Value, CopilotError> {
    invoke(home, operation, notify, timeout)
}

/// The production [`CopilotInvoke`]; `real_invoke` is called directly today, and this keeps the trait's
/// object-safe shape exercised by a concrete type rather than only by the test double.
#[allow(dead_code)]
pub struct RealInvoke;

impl CopilotInvoke for RealInvoke {
    fn invoke(
        &mut self,
        home: &Path,
        operation: &str,
        notify: Option<&mut dyn FnMut(&Value)>,
        timeout: Duration,
    ) -> Result<Value, CopilotError> {
        real_invoke(home, operation, notify, timeout)
    }

    fn invoke_data(
        &mut self,
        home: &Path,
        operation: &str,
        data: Option<&serde_json::Map<String, Value>>,
        notify: Option<&mut dyn FnMut(&Value)>,
        timeout: Duration,
    ) -> Result<Value, CopilotError> {
        freehand_core::copilot::invoke_with(home, operation, data, notify, timeout)
    }
}

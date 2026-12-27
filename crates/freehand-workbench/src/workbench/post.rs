//! The eighteen POST actions (`workbench.Workbench.get`).
//!
//! The table is a table, in source order, because the acceptance suite pins the validation order as much as the
//! text: a helper may only look at a field after every earlier `require` has passed. Three contracts are easy to
//! get wrong and are written down where they apply:
//!
//! - `confirm is True` (`workbench.require`, workbench.Workbench._post) means a
//!   real JSON boolean. `"true"`, `1` and `"1"` do not pass (`docs/06-impl-extras.md` §4.4); `cleanup` and `purge`
//!   instead compare the string with an id, which is the other meaning of the same field name.
//! - The `git` action is a dispatcher only: every sub-operation, including its own `confirm` checks, is the shared
//!   `gitops` engine (`docs/06-impl-extras.md` §1.4.1).
//! - Runtime state that cannot be a file — the PTY table and model discovery — is a trait method, so the server can
//!   own it without this crate depending on the server (`docs/06-impl-extras.md` §0.3).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use freehand_session::lock::{acquire_ordered, LockGuard, LockKind, DEFAULT_TIMEOUTS};

use crate::export::{py_str_value, py_truthy};

use super::safe_path::SafePath;
use super::{
    all_records, config_of, endpoint, gitops, identity, inside, label, provider_defaults, read_settings,
    ui_state_patch, write_settings, ActionError, GetHost, Params, SessionCtx, ADVANCED, CONNECTION_SETTINGS,
    DEFAULT_MODELS, PROVIDER_NAMES, RUN_TIMEOUT_SECS,
};

// ---------------------------------------------------------------------------------------------------------------
// The table (`docs/06-impl-extras.md` §1.4 table B).

/// The eighteen POST actions, in source order (`workbench.Workbench.get`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostAction {
    Connection,
    ConnectionModels,
    LimitsInstall,
    State,
    Restore,
    Cleanup,
    Purge,
    EndpointKey,
    Advanced,
    Skill,
    RepairConfig,
    Scripts,
    Terminal,
    OpenFolder,
    Editor,
    SaveAs,
    Promote,
    Git,
}

/// `("connection", PostAction::Connection), …` — 18 rows, the order `handle` checks them.
pub const POST_ACTIONS: &[(&str, PostAction)] = &[
    ("connection", PostAction::Connection),
    ("connection-models", PostAction::ConnectionModels),
    ("limits-install", PostAction::LimitsInstall),
    ("state", PostAction::State),
    ("restore", PostAction::Restore),
    ("cleanup", PostAction::Cleanup),
    ("purge", PostAction::Purge),
    ("endpoint-key", PostAction::EndpointKey),
    ("advanced", PostAction::Advanced),
    ("skill", PostAction::Skill),
    ("repair-config", PostAction::RepairConfig),
    ("scripts", PostAction::Scripts),
    ("terminal", PostAction::Terminal),
    ("open-folder", PostAction::OpenFolder),
    ("editor", PostAction::Editor),
    ("save-as", PostAction::SaveAs),
    ("promote", PostAction::Promote),
    ("git", PostAction::Git),
];

/// `len(POST_ACTIONS)`; the acceptance suite quotes it rather than counting in three places.
pub const POST_ACTION_COUNT: usize = 18;

/// The six actions Python runs without the workbench lock (`workbench.Workbench`). `restore` and the rest are
/// serialised upstream; the server keeps one `Workbench` value, so this table is the contract it consults.
pub fn is_unguarded(action: PostAction) -> bool {
    matches!(
        action,
        PostAction::State
            | PostAction::EndpointKey
            | PostAction::Advanced
            | PostAction::Connection
            | PostAction::ConnectionModels
            | PostAction::LimitsInstall
    )
}

/// The runtime half of the workbench that is not a file: the terminal table and model discovery. `freehand-server`
/// implements these over its `Hub`; the tests here implement them with a recorder.
pub trait PostHost: GetHost {
    fn run_command(&self, cwd: &Path, argv: &[String], timeout: Duration) -> Result<String, ActionError> {
        super::run(cwd, argv, timeout)
    }

    /// Open a folder in the desktop's file manager (`workbench.Workbench._post`).
    ///
    /// A host implements this instead of going through [`PostHost::run_command`] because the opener must not be
    /// waited on: `explorer.exe` reports exit code 1 even when it opened the folder, so a command runner that treats a
    /// non-zero status as failure would report a false error on Windows.
    fn shell_open(&self, path: &Path) -> Result<(), ActionError> {
        freehand_core::win::shell_open(path).map_err(|error| ActionError {
            status: 409,
            message: format!("Could not open {}. {error}", path.display()),
            code: "workbench",
        })
    }

    /// `workbench.Workbench._post` (`state`, 0.2.0): the page has saved its UI state and the follow-up events it
    /// carried, so the controller may forget them (`control.Controller.pending_returns`). A host that keeps no
    /// pending returns has nothing to do.
    fn forget_pending_return(&self, _sid: &str, _return_id: &str) {}

    fn terminal_count(&self) -> usize {
        0
    }

    fn terminal_start(&self, _cwd: &Path, _owner: &str, _command: Option<&str>, _name: &str) -> Value {
        Value::Null
    }

    fn terminal_owner(&self, _id: &str) -> Option<String> {
        None
    }

    fn terminal_input(&self, _id: &str, _text: &str) {}

    fn terminal_resize(&self, _id: &str, _rows: i64, _cols: i64) {}

    fn terminal_close(&self, _id: &str) {}

    /// `connections.models` through the runtime's provider client. Third-party errors may contain secrets, so only
    /// the fixed 502 sentence leaves (`connections.models`, `docs/06-impl-extras.md` §3.1 P2).
    fn models(&self, _cwd: &Path, _config: &Map<String, Value>) -> Result<(Vec<Value>, Value), ActionError> {
        Err(ActionError {
            status: 502,
            message: "Could not load models. Check the endpoint, credentials and network. This service may not \
                      support model discovery; a model ID can still be entered manually."
                .to_string(),
            code: "workbench",
        })
    }
}

/// Dispatch one POST action. An unknown action is a 404 from the table (`workbench.Workbench._post`), after the body has been
/// parsed, so the envelope is `code:"workbench"` and not the router's.
pub fn handle<H: PostHost + ?Sized>(host: &H, action: &str, params: &Params) -> Result<Value, ActionError> {
    let Some((_name, chosen)) = POST_ACTIONS.iter().find(|(name, _)| *name == action) else {
        return Err(ActionError::not_found("Not found."));
    };
    match chosen {
        PostAction::Connection => connection(host, params),
        PostAction::ConnectionModels => connection_models(host, params),
        PostAction::LimitsInstall => limits_install(host, params),
        PostAction::State => state(host, params),
        PostAction::Restore => restore(host, params),
        PostAction::Cleanup => cleanup(host, params),
        PostAction::Purge => purge(host, params),
        PostAction::EndpointKey => endpoint_key(host, params),
        PostAction::Advanced => advanced(host, params),
        PostAction::Skill => skill(host, params),
        PostAction::RepairConfig => repair_config(host, params),
        PostAction::Scripts => scripts(host, params),
        PostAction::Terminal => terminal(host, params),
        PostAction::OpenFolder => open_folder(host, params),
        PostAction::Editor => editor(host, params),
        PostAction::SaveAs | PostAction::Promote => save_as(host, params, *chosen == PostAction::Promote),
        PostAction::Git => git(host, params),
    }
}

mod settings;
pub(crate) use settings::*;
mod advanced;
pub(crate) use advanced::*;
mod terminal;
pub(crate) use terminal::*;
// `workbench.windows_editor_command` is a public helper upstream too, and the tests pin its two refusals directly.
pub use terminal::{windows_editor_argv, windows_editor_command};
mod connections;
pub(crate) use connections::*;

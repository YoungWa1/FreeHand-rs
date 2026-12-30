//! `agent.Agent._user_input_enabled` (0.2.1): whether the question tool is offered and runs.
//!
//! The `request_user_input` key is true when absent; any value other than JSON `true` disables it,
//! matching upstream's `self.cfg.get("request_user_input", True) is True`.

use crate::agent::Agent;
use serde_json::Value;

/// True while the run is interactive, a host installed a collector, and `request_user_input` is not off.
pub fn enabled(agent: &Agent) -> bool {
    agent.interactive
        && agent.user_input.is_some()
        && matches!(agent.cfg.get("request_user_input"), None | Some(Value::Bool(true)))
}

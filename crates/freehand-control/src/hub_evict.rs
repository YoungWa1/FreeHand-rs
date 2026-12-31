//! Idle-controller eviction for the Hub registry (R7-08).

use std::collections::HashMap;
use std::sync::Arc;

use crate::control::Controller;

/// Keep the registry bounded: evict one idle controller when many sessions have been opened. Never evict the
/// session just requested, a busy turn, a live SSE subscriber or one with terminals.
pub(crate) fn evict_idle_controllers(controllers: &mut HashMap<String, Option<Arc<Controller>>>, keep: &str) {
    const MAX_IDLE_CONTROLLERS: usize = 64;
    if controllers.len() <= MAX_IDLE_CONTROLLERS {
        return;
    }
    let victim = controllers.iter().find_map(|(id, slot)| {
        if id == keep {
            return None;
        }
        let controller = slot.as_ref()?;
        if controller.busy() || controller.listeners() > 0 || crate::terminals::running_owned(id) {
            return None;
        }
        Some(id.clone())
    });
    if let Some(id) = victim {
        controllers.remove(&id);
    }
}

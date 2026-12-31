//! Idle-controller eviction for the Hub registry (R7-08).

use std::collections::HashMap;
use std::sync::Arc;

use crate::control::Controller;

/// Keep the registry bounded: evict idle controllers until at most 64 entries remain. Never evict the session just
/// requested, a busy turn, a live SSE subscriber, one with terminals, or one another caller still holds.
///
/// The registry mutex is the only place controllers are handed out (`registered()` clones under the same lock), so
/// an `Arc` with `strong_count != 1` is either in the middle of a lookup or already handed to a request that may be
/// about to call `send`. Skipping it closes the race where a request got the controller, a second request evicted
/// it as idle, and the first then started a turn on an orphaned instance with its own event log.
pub(crate) fn evict_idle_controllers(controllers: &mut HashMap<String, Option<Arc<Controller>>>, keep: &str) {
    evict_idle_controllers_above(controllers, keep, 64);
}

/// [`evict_idle_controllers`] with an explicit ceiling (tests use a small one instead of building 65 controllers).
pub(crate) fn evict_idle_controllers_above(
    controllers: &mut HashMap<String, Option<Arc<Controller>>>,
    keep: &str,
    max: usize,
) {
    while controllers.len() > max {
        let victim = controllers.iter().find_map(|(id, slot)| {
            if id == keep {
                return None;
            }
            let controller = slot.as_ref()?;
            if Arc::strong_count(controller) != 1 {
                return None;
            }
            if controller.busy() || controller.listeners() > 0 || crate::terminals::running_owned(id) {
                return None;
            }
            Some(id.clone())
        });
        match victim {
            Some(id) => {
                controllers.remove(&id);
            }
            // Only tombstones or protected entries left: nothing more can be evicted.
            None => break,
        }
    }
}

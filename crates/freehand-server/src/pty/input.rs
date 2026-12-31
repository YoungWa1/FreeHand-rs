//! The terminal's input pipe, kept apart from the `Process` lock.
//!
//! A `write_all` to a full PTY can block for a long time. It now holds only the writer slot, never the process
//! lock that `poll`/`resize`/`close`/`terminate` need, so a blocked paste cannot stall closing or reading the terminal.

use std::sync::{Arc, Mutex, PoisonError};

use super::Terminal;

/// The input side of the master behind its own lock. Dropping the writer closes the shell's stdin.
pub(super) type WriterSlot = Mutex<Option<Box<dyn std::io::Write + Send>>>;

/// Write *data* into *writer* and flush. Only the writer slot is locked here; the process lock is never held
/// across the blocking write.
pub(super) fn write_input(writer: &WriterSlot, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut slot = writer.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(writer) = slot.as_mut() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "the terminal's input pipe is closed",
        ));
    };
    writer.write_all(data)?;
    writer.flush()
}

/// Close the input pipe without waiting for a blocked write: `try_lock` leaves the slot alone when a write is in
/// flight, and terminating the process is what unblocks it.
pub(super) fn close_input(writer: &WriterSlot) {
    if let Ok(mut slot) = writer.try_lock() {
        slot.take();
    }
}

/// A copy of the terminal table, so callers can call `exited()`/`poll()` (which take a terminal's process lock)
/// without holding the process-global table lock across them.
pub(super) fn terminals_snapshot() -> Vec<Arc<Terminal>> {
    super::lock_table().clone()
}

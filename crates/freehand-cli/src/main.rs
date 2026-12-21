//! The `freehand` binary: a thin wrapper around the `freehand_cli` library entry.
//!
//! Source builds and tests run this name; the installer ships the unified runtime `freehand-rs.exe`
//! (`crates/freehand-extras`), which calls the same entry in-process.

fn main() -> std::process::ExitCode {
    std::process::ExitCode::from(freehand_cli::main_entry())
}

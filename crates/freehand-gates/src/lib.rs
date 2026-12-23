//! Repository gates carried by Cargo itself: `cargo test -p freehand-gates` runs the static checks, the acceptance
//! matrix and the parity guard (`docs/28` §2/§4). The logic used to live in the `xtask` task runner; since it needs
//! no Python and no extra runtime, Cargo's own test harness is the entry point.
//!
//! The same checks are also reachable as a command for reports and for rewriting the parity manifest:
//! `cargo run -p freehand-gates -- check | acceptance [--strict] [--json] [--out FILE] | guard --strict | --record`.

pub mod acceptance;
pub mod check;
pub mod guard;
pub mod selfcheck;
pub mod util;

use std::path::{Path, PathBuf};

/// The repository root: the parent of this crate's directory.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

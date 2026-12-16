//! Helpers shared by more than one workbench test binary.
//!
//! Only byte-identical helpers live here. The fixture structs (`TempDir` in `snapshots.rs`, `FakeHost` in the two
//! action files) stay where they are: their fields differ per binary, so moving them would not be a mechanical
//! extraction. Everything below keeps the body it had in the file it came from — this is a move, not a rewrite.

#![allow(dead_code)] // each test binary compiles this module and uses a different subset

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use freehand_workbench::workbench::ActionError;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A scratch directory under the system temp dir, removed on drop.
pub struct Scratch {
    root: PathBuf,
}

impl Scratch {
    pub fn new(tag: &str) -> Self {
        let count = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("freehand-wb-{tag}-{}-{count}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("scratch dir");
        Self { root }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    pub fn dir(&self, name: &str) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(&path).expect("folder");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// The refusal a case expected.
pub fn failure(result: Result<serde_json::Value, ActionError>) -> ActionError {
    match result {
        Ok(value) => panic!("expected a refusal, got {value}"),
        Err(error) => error,
    }
}

/// `git <args>` in `cwd`, asserting that it succeeded: these cases pin the command, not a mock of it.
pub fn run_git(cwd: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

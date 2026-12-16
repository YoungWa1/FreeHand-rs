//! `SafePath`: the one place that turns a path from the page into a path the workbench may touch.
//!
//! `workbench.require` (`inside`) is the contract: resolve both sides the way Python's `Path.resolve()` does, then
//! require the result to be the root itself or a descendant of it, and finally answer 403/404 with the same two
//! sentences the Python runtime uses. Every file action in [`super::get`] and [`super::post`] goes through it, so the
//! check is written once instead of three times.
//!
//! Resolution is [`freehand_core::paths::resolve`], which is the port's `Path.resolve()`: symlinks resolved, `.`/`..`
//! folded, the Windows `\\?\` prefix stripped, and a path that does not exist yet kept with its tail appended (the
//! Python `resolve(strict=False)` shape).
//!
//! Containment is decided on [`freehand_core::paths::compare_key`], not on `Path::starts_with`. Python compares
//! `PureWindowsPath` objects, whose equality and `in parents` ignore case and separator spelling on Windows; Rust's
//! `Path::starts_with` is byte-wise. `C:\Work` and `c:\work` are the same folder upstream and were two different
//! folders here, which is the bug this type closes. The key also keeps the check component-wise, so a sibling whose
//! name merely begins with the root's (`C:\workshop` next to `C:\work`) is still refused.

use std::path::{Path, PathBuf};

use freehand_core::paths;

/// A resolved path, comparable the way Python's `Path` comparison compares.
#[derive(Debug, Clone)]
pub struct SafePath(PathBuf);

impl SafePath {
    /// `Path.resolve()` (`workbench.inside`): what `root.resolve()` / `(root / raw).resolve()` produce.
    pub fn resolve(path: &Path) -> Self {
        Self(paths::resolve(path))
    }

    /// `(root / raw).resolve()` (`workbench.inside`): an absolute `raw` replaces the root, exactly as `Path.__truediv__`
    /// does, and the join is resolved again.
    pub fn join(&self, raw: &str) -> Self {
        Self::resolve(&self.0.join(raw))
    }

    /// `path.parent()`, resolved: used where an action must land directly inside a folder.
    pub fn parent(&self) -> Option<Self> {
        self.0.parent().map(Self::resolve)
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    pub fn into_path_buf(self) -> PathBuf {
        self.0
    }

    /// `Path::to_string_lossy`, for the JSON replies that carry a path as text.
    pub fn to_string_lossy(&self) -> std::borrow::Cow<'_, str> {
        self.0.to_string_lossy()
    }

    /// The comparison key: separators unified, repeated separators collapsed, and (on Windows) case folded.
    pub fn key(&self) -> String {
        paths::compare_key(&self.0.to_string_lossy())
    }

    /// `path == root or root in path.parents` (`workbench.inside`): the root itself or anything below it.
    ///
    /// The test is on the comparison key plus one separator, so `C:\workshop` is not below `C:\work` even though its
    /// key begins with the root's.
    pub fn below(&self, root: &SafePath) -> bool {
        if self == root {
            return true;
        }
        let mut prefix = root.key();
        if prefix.is_empty() {
            return false;
        }
        if !prefix.ends_with(std::path::MAIN_SEPARATOR) {
            prefix.push(std::path::MAIN_SEPARATOR);
        }
        self.key().starts_with(&prefix)
    }
}

/// `Path` equality as Python spells it: separator spelling and (on Windows) case do not distinguish two paths.
impl PartialEq for SafePath {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for SafePath {}

impl AsRef<Path> for SafePath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl std::fmt::Display for SafePath {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0.display(), formatter)
    }
}

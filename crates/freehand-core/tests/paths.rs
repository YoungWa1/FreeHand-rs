//! `A-M9-*` — the path rules the port needs so a Windows path reads the same everywhere it is stored, compared or
//! handed to `git`.
//!
//! The expected spellings are what Python produces here (measured on this machine, Python 3.14.7):
//!
//! ```text
//! Path(r"C:/Users\\Admin").resolve()          -> C:\Users\Admin
//! Path(r"c:\windows").resolve()               -> C:\Windows
//! Path(r"C:relative").resolve()               -> C:\relative      (process cwd is on E:)
//! Path(r"C:").resolve()                       -> C:\
//! Path(r"\\localhost\C$\Windows").resolve()   -> \\localhost\C$\Windows   (UNC left alone)
//! Path(r"C:\Windows") == Path(r"c:\windows")  -> True
//! ```
//!
//! The one deliberate difference is the verbatim prefix: Python keeps it when the *input* already had it, while the
//! port strips it everywhere, because `git` and every string comparison in this repository reject `\\?\` (ledger
//! #152 and the `snapshots` incident).

use std::path::{Path, PathBuf};

use freehand_core::paths::{
    absolute_from_drive_relative, compare_key_for, is_drive_relative, normalize_path_for, resolve, same_path,
    strip_verbatim, strip_verbatim_path, unify_separators_for,
};

/// 1. `canonicalize` on Windows adds `\\?\C:\…`; the stored spelling must not carry it.
#[test]
fn the_verbatim_drive_prefix_is_stripped() {
    assert_eq!(strip_verbatim(r"\\?\C:\work\a.txt"), r"C:\work\a.txt");
    assert_eq!(normalize_path_for(r"\\?\C:\work\a.txt", true), r"C:\work\a.txt");
    // A path that never had the prefix is untouched, so calling this everywhere is safe.
    assert_eq!(strip_verbatim(r"C:\work\a.txt"), r"C:\work\a.txt");
    assert_eq!(
        strip_verbatim_path(Path::new(r"\\?\C:\work\a.txt")),
        PathBuf::from(r"C:\work\a.txt")
    );
}

/// 2. `\\?\UNC\server\share` is the verbatim spelling of `\\server\share`; the two leading separators must survive.
#[test]
fn the_verbatim_unc_prefix_becomes_a_plain_unc_path() {
    assert_eq!(strip_verbatim(r"\\?\UNC\server\share\a"), r"\\server\share\a");
    assert_eq!(normalize_path_for(r"\\?\UNC\server\share\a", true), r"\\server\share\a");
    // The plain UNC spelling is left alone, including its two leading separators.
    assert_eq!(normalize_path_for(r"\\server\share\a", true), r"\\server\share\a");
}

/// 3. Windows accepts both separators, and Python's `PureWindowsPath` compares them as one spelling.
#[test]
fn mixed_separators_are_unified_to_backslashes() {
    assert_eq!(unify_separators_for(r"C:/work\sub/dir", true), r"C:\work\sub\dir");
    assert_eq!(normalize_path_for(r"C:/work\sub/dir", true), r"C:\work\sub\dir");
    // Repeated separators collapse, but the UNC pair stays.
    assert_eq!(normalize_path_for(r"C:\\work\\\a", true), r"C:\work\a");
    assert_eq!(normalize_path_for(r"\\server\\share\a", true), r"\\server\share\a");
    // Off Windows a backslash is a legal file-name character, so nothing is rewritten.
    assert_eq!(unify_separators_for("a/b", false), "a/b");
}

/// 4. `Path.__eq__` on Windows is case-insensitive; so is the key used for every comparison in this port.
#[test]
fn comparison_ignores_case_and_separator_spelling() {
    assert!(same_path(r"C:\Users\Ada", r"c:\users\ada"));
    assert!(same_path(r"C:/Users/Ada", r"C:\USERS\ADA"));
    assert!(same_path(r"C:\Users\Ada\", r"c:\users\ada"));
    assert!(!same_path(r"C:\Users\Ada", r"C:\Users\Bob"));
    assert!(!same_path(r"C:\a", r"D:\a"));
    // The key is the normal form, so a verbatim spelling compares equal to the plain one too.
    assert_eq!(compare_key_for(r"\\?\C:\Work", true), compare_key_for(r"c:\work", true));
}

/// 5. A trailing separator is dropped the way `PureWindowsPath` drops it, but a drive root keeps the one it has.
#[test]
fn a_trailing_separator_is_dropped_but_a_root_is_kept() {
    assert_eq!(normalize_path_for(r"C:\work\", true), r"C:\work");
    assert_eq!(normalize_path_for(r"C:\", true), r"C:\");
    assert_eq!(normalize_path_for("/", false), "/");
}

/// 6. `C:foo` is drive-relative: it joins the current directory *on drive C*, not the process's current directory.
#[test]
fn drive_relative_paths_are_recognised_and_joined() {
    assert!(is_drive_relative("C:work"));
    assert!(is_drive_relative("C:"));
    assert!(is_drive_relative(r"C:work\sub"));
    assert!(!is_drive_relative(r"C:\work"));
    assert!(!is_drive_relative("C:/work"));
    assert!(!is_drive_relative(r"\\server\share"));
    assert!(!is_drive_relative("work"));

    // The process runs on E:, so C:'s own current directory is C:\ — exactly what Python measured.
    let on_other_drive = Path::new(r"E:\Agent");
    assert_eq!(
        absolute_from_drive_relative("C:relative", Some(on_other_drive)),
        PathBuf::from(r"C:\relative")
    );
    assert_eq!(
        absolute_from_drive_relative("C:", Some(on_other_drive)),
        PathBuf::from(r"C:\")
    );
    // When the caller's directory is on that drive, the path is relative to it.
    let on_same_drive = Path::new(r"C:\Users\Ada");
    assert_eq!(
        absolute_from_drive_relative(r"C:work\sub", Some(on_same_drive)),
        PathBuf::from(r"C:\Users\Ada\work\sub")
    );
}

/// 7. `Path.resolve()` folds `.`/`..` and keeps the nearest existing prefix; a missing tail is appended as spelled.
#[cfg(windows)]
#[test]
fn resolve_folds_dot_segments_strips_the_prefix_and_keeps_a_missing_tail() {
    let dir = std::env::temp_dir().join(format!("fh-paths-accept-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).expect("create");

    let existing = resolve(&dir.join("sub").join("..").join("sub").join("file.txt"));
    let text = existing.to_string_lossy().into_owned();
    assert!(!text.starts_with(r"\\?\"), "verbatim prefix leaked: {text}");
    assert!(text.ends_with(r"\sub\file.txt"), "got {text}");
    assert!(!text.contains(".."), "dot segments survived: {text}");

    // A path that does not exist yet: `resolve(strict=False)` keeps the tail and still normalises the spelling.
    let missing = format!("{}/not/yet/here.txt", dir.display());
    let text = resolve(Path::new(&missing)).to_string_lossy().into_owned();
    assert!(!text.starts_with(r"\\?\"), "verbatim prefix leaked: {text}");
    assert!(text.ends_with(r"\not\yet\here.txt"), "got {text}");
    assert!(
        text.starts_with(&dir.to_string_lossy().replace('/', "\\")),
        "got {text}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 8. The platform argument exists so the same rules can be checked on Unix (and for a Windows path parsed there):
///
///    a Windows-spelled path must not lose its separators just because the host is not Windows.
#[test]
fn the_windows_rules_can_be_applied_on_any_host() {
    assert_eq!(normalize_path_for(r"\\?\C:\a/b", true), r"C:\a\b");
    assert_eq!(normalize_path_for(r"\\?\C:\a/b", false), r"C:\a/b");
    assert_eq!(compare_key_for(r"C:\A", true), r"c:\a");
    assert_eq!(compare_key_for(r"C:\A", false), r"C:\A");
}

//! Windows path normalisation, matching what Python's `Path.resolve()` / `Path.__eq__` produce.
//!
//! The port needs one place that answers "what is this path, really", because four separate Windows quirks otherwise
//! leak into user-visible data (`cwd` in JSON, trust keys, `snapshots.json` keys, git arguments, session records):
//!
//! 1. **The `\\?\` verbatim prefix.** `std::fs::canonicalize` returns verbatim paths on Windows (`\\?\C:\…`), while
//!    Python's `Path.resolve()` returns the plain form for every path that was not itself spelled with the prefix.
//!    The prefix is not cosmetic: it changes the bytes a script reads out of `--json`, it defeats `git` (which
//!    rejects it), and it makes two names of one folder compare unequal. It is stripped, and `\\?\UNC\server\share`
//!    becomes the ordinary `\\server\share`.
//! 2. **Separators.** Windows accepts both `\` and `/`, and Python's `PureWindowsPath` normalises a mixed spelling to
//!    `\` before comparing or resolving. Repeated separators collapse, except for the two that open a UNC path.
//! 3. **Case.** On Windows two paths that differ only in case are the same path (NTFS is case-insensitive and
//!    Python 3.12+ compares `PureWindowsPath` after `casefold()`). Comparison therefore goes through [`compare_key`],
//!    never through `==` on the raw strings.
//! 4. **Drive-relative paths.** `C:foo` is not absolute: it means "`foo` below the current directory *on drive C*".
//!    Python's `Path("C:foo").resolve()` yields `C:\foo` here (the process was started on `E:`), and `Path("C:")`
//!    yields `C:\`. [`absolute_from_drive_relative`] reproduces that with an injected current directory, so the rule
//!    is testable without depending on where the test process happens to run.
//!
//! Known, deliberate difference: an *explicit* verbatim input is preserved by Python (`Path(r"\\?\C:\x").resolve()`
//! keeps the prefix) and stripped here. Downstream tools reject the prefix, and this port has already been bitten by
//! it once in `snapshots`; stripping everywhere is the behaviour every caller needs.

use std::path::{Component, Path, PathBuf};

/// The long-path prefix `canonicalize` adds.
pub const VERBATIM_PREFIX: &str = r"\\?\";

/// The verbatim spelling of a UNC path.
pub const VERBATIM_UNC_PREFIX: &str = r"\\?\UNC\";

/// The ordinary spelling of a UNC path.
pub const UNC_PREFIX: &str = r"\\";

/// Strip `\\?\` and turn the verbatim UNC form back into `\\server\share\…`.
///
/// Anything else — a relative path, a device path (`\\.\COM1`), an already-plain path — is returned unchanged, so
/// calling this on every path is safe.
pub fn strip_verbatim(text: &str) -> String {
    if let Some(rest) = text.strip_prefix(VERBATIM_UNC_PREFIX) {
        return format!("{UNC_PREFIX}{rest}");
    }
    match text.strip_prefix(VERBATIM_PREFIX) {
        Some(rest) => rest.to_string(),
        None => text.to_string(),
    }
}

/// [`strip_verbatim`] for a `Path`, without losing a non-UTF-8 path.
///
/// `to_string_lossy` is only used when the path actually starts with the ASCII prefix; every other path is moved
/// through unchanged so a legal-but-unrepresentable file name is not rewritten.
pub fn strip_verbatim_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.as_ref() {
        verbatim if verbatim.starts_with(VERBATIM_PREFIX) => PathBuf::from(strip_verbatim(verbatim)),
        _ => path.to_path_buf(),
    }
}

/// Unify the separator spelling the way Python's `PureWindowsPath` does.
///
/// On Windows every `/` becomes `\`. Elsewhere `/` is already the only separator and a backslash is a legal
/// file-name character, so nothing is rewritten.
pub fn unify_separators(text: &str) -> String {
    unify_separators_for(text, cfg!(windows))
}

/// [`unify_separators`] with the platform spelled out, for tests and for code that parses a Windows path on Unix
/// (a `web.json` written on another machine, a fixture recorded there).
pub fn unify_separators_for(text: &str, windows: bool) -> String {
    if windows {
        text.replace('/', "\\")
    } else {
        text.to_string()
    }
}

/// The canonical spelling of a path on this platform: prefix stripped, separators unified, repeats collapsed,
/// trailing separator removed (a drive root keeps its own).
pub fn normalize_path(text: &str) -> String {
    normalize_path_for(text, cfg!(windows))
}

/// [`normalize_path`] with the platform spelled out.
pub fn normalize_path_for(text: &str, windows: bool) -> String {
    let stripped = strip_verbatim(text);
    let separator = if windows { '\\' } else { '/' };
    let unified = unify_separators_for(&stripped, windows);

    let mut out = String::with_capacity(unified.len());
    let mut leading = 0usize;
    let mut after_leading = false;
    for ch in unified.chars() {
        if ch == separator {
            if !after_leading {
                // A UNC path starts with exactly two separators; a third is a repeat and is dropped.
                leading += 1;
                if leading <= 2 {
                    out.push(ch);
                }
            } else if !out.ends_with(separator) {
                out.push(ch);
            }
        } else {
            after_leading = true;
            out.push(ch);
        }
    }

    // Python's `PureWindowsPath` drops a trailing separator, except where it is the root itself.
    if out.ends_with(separator) && !is_root(&out, separator) {
        out.pop();
    }
    out
}

/// Is `text` a drive root (`C:\`) or a filesystem root (`\`, `/`)?
fn is_root(text: &str, separator: char) -> bool {
    let bytes = text.as_bytes();
    match bytes {
        [_single] => true,
        [drive, b':', _sep] => separator == '\\' && drive.is_ascii_alphabetic() && _sep == &b'\\',
        _ => false,
    }
}

/// The key two paths are compared by: [`normalize_path`], lowercased on Windows.
///
/// Python's `PureWindowsPath.__eq__` compares `casefold()`ed spellings, so `C:\Users\Ada` and `c:\users\ada` are
/// one path. `to_lowercase` is Unicode-aware and matches `casefold()` for every character that can appear in a
/// Windows path; the trailing separator is already gone from `normalize_path`.
pub fn compare_key(text: &str) -> String {
    compare_key_for(text, cfg!(windows))
}

/// [`compare_key`] with the platform spelled out.
pub fn compare_key_for(text: &str, windows: bool) -> String {
    let normalized = normalize_path_for(text, windows);
    if windows {
        python_casefold(&normalized)
    } else {
        normalized
    }
}

/// Approximation of Python `str.casefold()` for path spellings.
///
/// Rust's `to_lowercase` already maps `İ` to `i` + combining dot and handles most scripts, but it keeps `ß`/`ẞ`
/// and ligatures such as `ﬀ` as single characters; Python's `casefold()` expands them. The full Unicode CaseFolding
/// table is many pages, so the expansions that can realistically show up in Windows paths are covered explicitly.
pub fn python_casefold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            'ß' | 'ẞ' => out.push_str("ss"),
            'ﬀ' => out.push_str("ff"),
            'ﬁ' => out.push_str("fi"),
            'ﬂ' => out.push_str("fl"),
            'ﬃ' => out.push_str("ffi"),
            'ﬄ' => out.push_str("ffl"),
            'ﬅ' | 'ﬆ' => out.push_str("st"),
            'µ' => out.push('μ'),
            'ς' => out.push('σ'),
            'ſ' => out.push('s'),
            ':' => out.push(':'),
            other => out.extend(other.to_lowercase()),
        }
    }
    out
}

/// Are two spellings the same path? Separator spelling, repeated separators and (on Windows) case are ignored.
pub fn same_path(left: &str, right: &str) -> bool {
    compare_key(left) == compare_key(right)
}

/// `C:foo` — a path bound to a drive, but relative to that drive's current directory.
///
/// `C:` alone is drive-relative too (it means "that drive's current directory"); `C:\foo` and `C:/foo` are absolute.
pub fn is_drive_relative(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    // `C:` and `C:foo` are drive-relative; `C:\foo` and `C:/foo` are absolute.
    !matches!(bytes.get(2), Some(b'\\') | Some(b'/'))
}

/// The drive prefix of a drive-relative or absolute path, lowercased: `"C:"` for `C:foo`, `None` otherwise.
pub fn drive_of(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        Some(text[..2].to_lowercase())
    } else {
        None
    }
}

/// Turn `C:foo` into an absolute path, the way Python does: relative to the current directory *on drive C* when the
/// caller's current directory is on the same drive, and to `C:\` otherwise (which is what Windows keeps as the
/// per-drive current directory when the process never changed it).
///
/// `current_dir` is injected rather than read from the process, so the rule can be tested and so callers with a
/// known working directory (the session's `cwd`) do not depend on the process-global one.
pub fn absolute_from_drive_relative(text: &str, current_dir: Option<&Path>) -> PathBuf {
    if drive_of(text).is_none() {
        return PathBuf::from(text);
    }
    let drive = &text[..2];
    let rest = text[2..].trim_start_matches(['\\', '/']);
    let base = match current_dir {
        Some(dir) if drive_of(&dir.to_string_lossy()).as_deref() == Some(&drive.to_lowercase()) => dir.to_path_buf(),
        _ => PathBuf::from(format!("{drive}\\")),
    };
    if rest.is_empty() {
        return base;
    }
    let joined = base.join(unify_separators(rest));
    normalise_lexically(&joined)
}

/// Python `Path.resolve()`'s shape: resolve what exists, keep the rest, strip the verbatim prefix, fold `.`/`..`.
///
/// `canonicalize` needs every component to exist. The loop walks up to the nearest existing ancestor, resolves that,
/// appends the missing tail again and normalises the result lexically — which is what `resolve(strict=False)` does
/// for a path that has not been created yet.
pub fn resolve(path: &Path) -> PathBuf {
    let text = path.to_string_lossy().into_owned();
    let path = if is_drive_relative(&text) {
        absolute_from_drive_relative(&text, std::env::current_dir().ok().as_deref())
    } else if path.is_relative() {
        // Python Path.resolve() always returns an absolute path, even when the first component does not exist
        // (F3); walk up from the cwd instead of returning the bare relative spelling.
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    } else {
        path.to_path_buf()
    };

    let mut base = path.clone();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(found) = base.canonicalize() {
            let mut out = strip_verbatim_path(&found);
            for part in rest.iter().rev() {
                out.push(part);
            }
            return normalise_lexically(&out);
        }
        let Some(name) = base.file_name().map(|name| name.to_os_string()) else {
            return normalise_lexically(&path);
        };
        rest.push(name);
        let Some(parent) = base.parent() else {
            return normalise_lexically(&path);
        };
        base = parent.to_path_buf();
    }
}

/// Remove `.` and fold `..` where the parent is a plain name; a leading `..` stays, as Python keeps it.
fn normalise_lexically(path: &Path) -> PathBuf {
    let mut out: Vec<Component> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.last(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    let mut result = PathBuf::new();
    for component in out {
        result.push(component.as_os_str());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_drive_prefix_is_stripped() {
        assert_eq!(strip_verbatim(r"\\?\C:\work\a.txt"), r"C:\work\a.txt");
        assert_eq!(normalize_path_for(r"\\?\C:\work\a.txt", true), r"C:\work\a.txt");
    }

    #[test]
    fn verbatim_unc_becomes_a_plain_unc_path() {
        assert_eq!(strip_verbatim(r"\\?\UNC\server\share\a"), r"\\server\share\a");
        assert_eq!(normalize_path_for(r"\\?\UNC\server\share\a", true), r"\\server\share\a");
    }

    #[test]
    fn mixed_separators_become_backslashes_on_windows() {
        assert_eq!(normalize_path_for(r"C:/work\sub/dir", true), r"C:\work\sub\dir");
        // Off Windows the backslash is a legal file-name character, so nothing is rewritten.
        assert_eq!(normalize_path_for("a/b", false), "a/b");
    }

    #[test]
    fn repeated_separators_collapse_but_unc_keeps_two() {
        assert_eq!(normalize_path_for(r"C:\\work\\\a", true), r"C:\work\a");
        assert_eq!(normalize_path_for(r"\\\\server\\share\a", true), r"\\server\share\a");
    }

    #[test]
    fn comparison_ignores_case_and_separator_spelling() {
        assert!(same_path(r"C:\Users\Ada", r"c:\users\ada"));
        assert!(same_path(r"C:/Users/Ada", r"C:\USERS\ADA"));
        assert!(same_path(r"C:\Users\Ada\", r"c:\users\ada"));
        assert!(!same_path(r"C:\Users\Ada", r"C:\Users\Bob"));
        assert!(!same_path(r"C:\a", r"D:\a"));
    }

    #[test]
    fn a_trailing_separator_is_dropped_but_a_root_is_kept() {
        assert_eq!(normalize_path_for(r"C:\work\", true), r"C:\work");
        assert_eq!(normalize_path_for(r"C:\", true), r"C:\");
        assert_eq!(normalize_path_for("/", false), "/");
    }

    #[test]
    fn drive_relative_paths_are_recognised() {
        assert!(is_drive_relative("C:work"));
        assert!(is_drive_relative("C:"));
        assert!(is_drive_relative(r"C:work\sub"));
        assert!(!is_drive_relative(r"C:\work"));
        assert!(!is_drive_relative("C:/work"));
        assert!(!is_drive_relative(r"\\server\share"));
        assert!(!is_drive_relative("work"));
    }

    #[test]
    fn drive_relative_paths_join_the_current_directory_on_that_drive() {
        let on_c = Path::new(r"C:\Users\Ada");
        assert_eq!(
            absolute_from_drive_relative(r"C:work\sub", Some(on_c)),
            PathBuf::from(r"C:\Users\Ada\work\sub")
        );
        // The process is on another drive: Windows' per-drive directory is the root.
        let on_e = Path::new(r"E:\Agent");
        assert_eq!(
            absolute_from_drive_relative(r"C:work", Some(on_e)),
            PathBuf::from(r"C:\work")
        );
        // `C:` alone is that drive's directory.
        assert_eq!(absolute_from_drive_relative("C:", Some(on_e)), PathBuf::from(r"C:\"));
    }

    #[test]
    fn casefold_expands_sharp_s_and_ligatures_like_python() {
        assert_eq!(compare_key_for(r"C:\Straße", true), r"c:\strasse");
        assert_eq!(compare_key_for("C:\\\u{fb01}le", true), r"c:\file");
        assert_eq!(compare_key_for(r"C:\NIİ", true), python_casefold(r"C:\NIİ"));
    }

    #[test]
    fn unicode_and_ascii_case_both_fold() {
        // NTFS itself does not fold this, but Python's comparison does; the key must agree with the comparison.
        assert_eq!(compare_key_for(r"C:\Wörk", true), r"c:\wörk");
    }

    #[cfg(windows)]
    #[test]
    fn resolve_strips_the_prefix_and_folds_dot_segments() {
        let dir = std::env::temp_dir().join(format!("fh-paths-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).expect("create");
        let text = resolve(&dir.join("sub").join("..").join("sub").join("file.txt"))
            .to_string_lossy()
            .into_owned();
        assert!(!text.starts_with(VERBATIM_PREFIX), "verbatim prefix leaked: {text}");
        assert!(text.ends_with(r"\sub\file.txt"), "got {text}");
        assert_eq!(text.matches(r"..").count(), 0, "dot segments survived: {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn resolve_keeps_a_missing_tail_and_unifies_its_separators() {
        let dir = std::env::temp_dir().join(format!("fh-paths-missing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create");
        let missing = format!("{}\\not\\yet\\here.txt", dir.display()).replace('\\', "/");
        let text = resolve(Path::new(&missing)).to_string_lossy().into_owned();
        assert!(!text.starts_with(VERBATIM_PREFIX), "verbatim prefix leaked: {text}");
        assert!(text.ends_with(r"\not\yet\here.txt"), "got {text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

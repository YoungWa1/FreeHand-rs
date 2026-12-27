//! Which variables a command inherits under `inherit: "core"` (`runtime/shellenv.py`).
//!
//! Upstream 0.2.0 added `WINDOWS_CORE_ENV`: a program on Windows needs its profile, system directory, temporary
//! folder and `PATHEXT` to start at all, and Windows spells variable names in whatever case the parent gave them
//! (`Path`, not `PATH`). Without them a `core` policy started nothing, which is the difference this module carries.

/// `CORE_ENV` (`shellenv.CORE_ENV`): the variables `inherit="core"` keeps on every platform.
pub const CORE_ENV: &[&str] = &[
    "HOME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LOGNAME",
    "PATH",
    "SHELL",
    "TERM",
    "TMPDIR",
    "USER",
    "TZ",
    "FREEHAND_HOME",
    "FREEHAND_SESSION",
];

/// `WINDOWS_CORE_ENV` (`shellenv.WINDOWS_CORE_ENV`): what a program on Windows needs to start — its libraries, the
/// profile, a temporary folder. Uppercased here; [`is_core_env`] compares without case there.
pub const WINDOWS_CORE_ENV: &[&str] = &[
    "APPDATA",
    "COMSPEC",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "PATHEXT",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "USERNAME",
    "USERPROFILE",
    "WINDIR",
];

/// `(k.upper() if WINDOWS else k) in core` (`shellenv.filter_env`): whether `name` survives `inherit: "core"`.
///
/// Windows names are not case sensitive, so `Path` is `PATH`; everywhere else the comparison stays exact, which is
/// what `path`/`Path` being two different variables on POSIX means.
pub fn is_core_env(name: &str) -> bool {
    if cfg!(windows) {
        let upper = name.to_uppercase();
        CORE_ENV.contains(&upper.as_str()) || WINDOWS_CORE_ENV.contains(&upper.as_str())
    } else {
        CORE_ENV.contains(&name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_names_join_the_core_set_only_on_windows() {
        // `PATH` is in `CORE_ENV` everywhere; `SYSTEMROOT`/`APPDATA`/`PATHEXT` are Windows-only.
        assert!(is_core_env("PATH"));
        assert_eq!(is_core_env("SYSTEMROOT"), cfg!(windows));
        assert_eq!(is_core_env("APPDATA"), cfg!(windows));
        assert_eq!(is_core_env("PATHEXT"), cfg!(windows));
        assert_eq!(is_core_env("USERPROFILE"), cfg!(windows));
        // A variable nobody listed is never inherited by a `core` policy.
        assert!(!is_core_env("AWS_SESSION_TOKEN"));
        assert!(!is_core_env("MY_UNLISTED_VARIABLE"));
    }

    /// The case-insensitive half: Windows calls `PATH` "Path" and `SYSTEMROOT` "SystemRoot"; POSIX must not, or a
    /// lowercase `path` would be mistaken for `PATH`.
    #[test]
    fn windows_matches_names_without_case_and_posix_exactly() {
        if cfg!(windows) {
            assert!(is_core_env("Path"));
            assert!(is_core_env("SystemRoot"));
            assert!(is_core_env("temp"));
            assert!(is_core_env("userprofile"));
            assert!(is_core_env("FreeHand_Home"));
        } else {
            assert!(!is_core_env("Path"));
            assert!(!is_core_env("path"));
            assert!(!is_core_env("SystemRoot"));
        }
    }
}

//! Google Cloud 登录状态的轻量判定（`auth.google_problem` / `auth.google_credentials_file`），放在 core 供
//! `freehand-workbench` 等无需依赖 providers 的调用方使用（IT-13，2026-12-24）；`freehand-providers::google`
//! 复用本模块，保持单一来源。

use std::path::{Path, PathBuf};

use serde_json::Value;

/// `auth.GOOGLE_LOGIN`.
pub const LOGIN: &str = "Not signed in to Google Cloud. Run `gcloud auth application-default login`.";

/// `Path(os.environ.get("GOOGLE_APPLICATION_CREDENTIALS")).expanduser()`-compatible, cheaply: a leading `~` is the
/// person's home. Python's `expanduser` leaves an unknown `~user` alone, which is what this does too.
pub fn expand_user(text: &str) -> PathBuf {
    let rest = text.strip_prefix('~');
    match rest {
        Some("") => home_dir().unwrap_or_else(|| PathBuf::from(text)),
        Some(rest) if rest.starts_with('/') || rest.starts_with('\\') => match home_dir() {
            Some(home) => home.join(rest.trim_start_matches(['/', '\\'])),
            None => PathBuf::from(text),
        },
        _ => PathBuf::from(text),
    }
}

/// `Path.home()`: `HOME` on Unix and `USERPROFILE`/`HOMEDRIVE`+`HOMEPATH` on Windows, like Python's `ntpath`.
fn home_dir() -> Option<PathBuf> {
    let nonempty = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if cfg!(windows) {
        if let Some(profile) = nonempty("USERPROFILE") {
            return Some(PathBuf::from(profile));
        }
        match (nonempty("HOMEDRIVE"), nonempty("HOMEPATH")) {
            (Some(drive), Some(path)) => {
                let mut home = drive;
                home.push(path);
                Some(PathBuf::from(home))
            }
            _ => None,
        }
    } else {
        nonempty("HOME").map(PathBuf::from)
    }
}

/// `auth.google_credentials_file()` (`auth.google_credentials_file`).
///
/// `GOOGLE_APPLICATION_CREDENTIALS` wins wherever it is set (the path is returned even when it does not exist, so
/// [`problem`] can name it). Otherwise `$CLOUDSDK_CONFIG` names the directory — on Windows too, as google-auth reads
/// it (0.2.0) — and with neither set Windows reads `%APPDATA%\gcloud\...` while every other platform reads
/// `~/.config/gcloud/...`. The file is returned only when it is a file, which is `found if found.is_file() else None`
/// upstream.
pub fn credentials_file() -> Option<PathBuf> {
    if let Some(named) = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").filter(|value| !value.is_empty()) {
        return Some(expand_user(&named.to_string_lossy()));
    }
    let root = credentials_root(
        std::env::var_os("CLOUDSDK_CONFIG").filter(|value| !value.is_empty()),
        std::env::var_os("APPDATA").filter(|value| !value.is_empty()),
        home_dir(),
        cfg!(windows),
    )?;
    let found = root.join("application_default_credentials.json");
    found.is_file().then_some(found)
}

/// The directory [`credentials_file`] looks in, as a function of the environment so the precedence is testable.
///
/// Upstream's order is the same everywhere now: `$CLOUDSDK_CONFIG`, then the platform's default (`%APPDATA%\gcloud` on
/// Windows, `~/.config/gcloud` elsewhere). Before 0.2.0 Windows ignored `CLOUDSDK_CONFIG`, which sent a person who had
/// pointed gcloud elsewhere to the wrong credentials file.
fn credentials_root(
    cloudsdk_config: Option<std::ffi::OsString>,
    appdata: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
    windows: bool,
) -> Option<PathBuf> {
    if let Some(config) = cloudsdk_config {
        return Some(PathBuf::from(config));
    }
    if windows {
        return match appdata {
            Some(appdata) => Some(PathBuf::from(appdata).join("gcloud")),
            None => Some(home?.join("AppData").join("Roaming").join("gcloud")),
        };
    }
    Some(home?.join(".config").join("gcloud"))
}

/// `google.auth._get_application_default_credential_from_file` 的轻量校验：解析 JSON 对象并核对 `type` 与其必填
/// 字段是否存在（与 providers `from_value` 的接受/拒绝一致；不构造 `Credentials`）。
pub fn credentials_parse_ok(text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    let nonempty = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .is_some()
    };
    match object.get("type").and_then(Value::as_str).unwrap_or_default() {
        "authorized_user" => nonempty("client_id") && nonempty("client_secret") && nonempty("refresh_token"),
        "service_account" => nonempty("client_email") && nonempty("private_key"),
        "external_account" | "impersonated_service_account" | "gdch_service_account" => true,
        _ => false,
    }
}

/// `auth.google_problem()` (`auth.google_problem`): the sentence to show, or `None` when a credential file is there
/// and parses. Reads files only (`docs/18` L-93 platform differences).
pub fn problem() -> Option<String> {
    if let Some(named) = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").filter(|value| !value.is_empty()) {
        let path = expand_user(&named.to_string_lossy());
        if !path.is_file() {
            return Some(format!(
                "GOOGLE_APPLICATION_CREDENTIALS names {}, which does not exist.",
                path.display()
            ));
        }
    }
    match credentials_file() {
        Some(path) if read_credentials_ok(&path) => None,
        Some(_) | None => Some(LOGIN.to_string()),
    }
}

fn read_credentials_ok(path: &Path) -> bool {
    crate::fsutil::read_text(path)
        .map(|text| credentials_parse_ok(&text))
        .unwrap_or(false)
}

/// [`problem`] is `None`: the state the credentials rows and `login` print as signed in.
pub fn ready() -> bool {
    problem().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_files_accept_the_supported_types_and_reject_others() {
        assert!(credentials_parse_ok(
            r#"{"type":"authorized_user","client_id":"a","client_secret":"b","refresh_token":"c"}"#
        ));
        assert!(credentials_parse_ok(
            r#"{"type":"service_account","client_email":"a@b","private_key":"-----BEGIN-----"}"#
        ));
        assert!(credentials_parse_ok(r#"{"type":"external_account"}"#));
        assert!(!credentials_parse_ok(r#"{"type":"authorized_user","client_id":"a"}"#));
        assert!(!credentials_parse_ok(r#"{"type":"unknown"}"#));
        assert!(!credentials_parse_ok("not json"));
    }

    #[test]
    fn expand_user_turns_a_leading_tilde_into_the_home_directory() {
        let expanded = expand_user("~/gcloud/credentials.json");
        let home = home_dir().expect("HOME or USERPROFILE is set in tests");
        assert_eq!(expanded, home.join("gcloud").join("credentials.json"));
        assert_eq!(expand_user("~someone/creds"), PathBuf::from("~someone/creds"));
    }

    /// 0.2.0 (`#912`/`#913`'s sibling in auth.py): `$CLOUDSDK_CONFIG` names the gcloud directory on Windows too, as
    /// google-auth reads it. The platform default is used only when it is not set.
    #[test]
    fn cloudsdk_config_wins_over_the_platform_default_everywhere() {
        let home = PathBuf::from("/home/person");
        let appdata = std::ffi::OsString::from("C:\\Users\\person\\AppData\\Roaming");
        let config = std::ffi::OsString::from("D:\\gcloud-config");
        // Windows: CLOUDSDK_CONFIG first, %APPDATA%\gcloud otherwise, then the home fallback.
        assert_eq!(
            credentials_root(Some(config.clone()), Some(appdata.clone()), Some(home.clone()), true),
            Some(PathBuf::from("D:\\gcloud-config"))
        );
        assert_eq!(
            credentials_root(None, Some(appdata.clone()), Some(home.clone()), true),
            Some(PathBuf::from("C:\\Users\\person\\AppData\\Roaming").join("gcloud"))
        );
        assert_eq!(
            credentials_root(None, None, Some(home.clone()), true),
            Some(home.join("AppData").join("Roaming").join("gcloud"))
        );
        // POSIX: unchanged — CLOUDSDK_CONFIG, else ~/.config/gcloud.
        assert_eq!(
            credentials_root(Some(config), Some(appdata), Some(home.clone()), false),
            Some(PathBuf::from("D:\\gcloud-config"))
        );
        assert_eq!(
            credentials_root(None, None, Some(home.clone()), false),
            Some(home.join(".config").join("gcloud"))
        );
        // Nothing to build a path from: no directory, so no credentials file.
        assert_eq!(credentials_root(None, None, None, true), None);
    }
}

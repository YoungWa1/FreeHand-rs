//! `models`, `doctor`, `check`, `gc`, `stats`: the commands that answer questions rather than run an agent.
//!
//! Ported from `cli.cmd_models` (`cmd_models`), `cli.cmd_doctor` (`cmd_doctor`), `cli.cmd_doctor` (`cmd_check`),
//! `cli.cmd_doctor` (`cmd_gc`), `cli.cmd_doctor` (`cmd_stats`) and the modules behind them (`session.py`,
//! `connections.py`, `stats.py`, `auth.py`). The output strings are contracts — scripts and the desktop shell read
//! them — so column widths, separators and the `✓ / ! / ✗` marks are copied rather than "improved".
//!
//! Known differences, stated here instead of hidden in the code:
//!
//! * **`check`'s ChatGPT arm runs the encrypted-reasoning round trip** (`cli.reasoning_round_trip`, two direct
//!   `/responses` SSE calls); a failure is reported with the service's own words.
//! * **`models`/`check` do not cache what they discover** as `session.refresh_models` does (`models.json` gains no
//!   `efforts` or `context_window` from a live listing); the listing itself is upstream's `GET {api_base}/models` with
//!   the same credential resolution.
//! * **`check`'s service presets come from `crate::service`**, a CLI-local copy of `session.SERVICES`/`PLACES` while
//!   `freehand-session` does not carry them yet.
//! * **`doctor`'s first line** names the Rust build instead of a Python interpreter (`(<platform>, Rust <ver>)`); the
//!   parity normaliser is the place to fold the two runtime names together (spec §6.1). The private-file rows follow
//!   `cli._proxy_display` on every platform: Windows reports Python's synthetic `0o666`/`0o444` mode, and `auth.rs`
//!   tightens the DACL separately.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use freehand_core::{base_model, keys as k, lookup_pricing, PRODUCT_VERSION};
// `pricing_row` is a test-only table formatter; the non-test build has no use for the type.
use freehand_core::event_kind::EventKind;
#[cfg(test)]
use freehand_core::Pricing;
use freehand_providers::provider::Provider;
use freehand_session::{paths, store};

use crate::auth::Store;
use crate::CheckArgs;
use freehand_core::py::py_str;
use freehand_core::py::truthy as py_truthy;

mod models;
pub use models::*;
mod gc;
pub use gc::*;
mod stats;
pub use stats::*;
mod check;
pub use check::*;
// ----------------------------------------------------------------------------------------------------------------------
// `doctor`

/// One `doctor` row: `  {mark} {label:<16} {detail}` (`cli.cmd_mcp`). `false` is the only failure; `None` is a
/// warning (`!`) and leaves the exit code alone.
fn doctor_row(out: &mut dyn Write, passed: Option<bool>, label: &str, detail: &str) {
    let mark = match passed {
        Some(true) => "✓",
        Some(false) => "✗",
        None => "!",
    };
    let _ = writeln!(out, "  {mark} {label:<16} {detail}");
}

/// `sys.platform` as Python spells it, which is what the first line is compared against (`docs/06-impl-cli.md` §4.1).
fn platform_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        env::consts::OS
    }
}

/// `shutil.which`: the first executable named `name` on `PATH`.
///
/// Windows tries the exact name and then the `PATHEXT` spellings in their recorded order, keeping the case the
/// environment used (`bash.EXE` and `bash.exe` are the same file, but `doctor` prints the spelling it found).
/// POSIX needs the executable bit, which is why the Unix arm checks it.
fn which(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    #[cfg(windows)]
    let suffixes: Vec<String> = env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
        .split(';')
        .filter(|suffix| !suffix.is_empty())
        .map(str::to_string)
        .collect();
    for dir in env::split_paths(&path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            for suffix in &suffixes {
                let candidate = dir.join(format!("{name}{suffix}"));
                if is_executable(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// `Path.home()` (`auth.home`): `HOME`, then `USERPROFILE`, then `HOMEDRIVE`+`HOMEPATH`.
fn user_home() -> PathBuf {
    let nonempty = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
    if let Some(home) = nonempty("HOME") {
        return PathBuf::from(home);
    }
    if let Some(profile) = nonempty("USERPROFILE") {
        return PathBuf::from(profile);
    }
    match (nonempty("HOMEDRIVE"), nonempty("HOMEPATH")) {
        (Some(drive), Some(path)) => {
            let mut joined = drive;
            joined.push(path);
            PathBuf::from(joined)
        }
        _ => PathBuf::from("."),
    }
}

/// `_dir_bytes` (`cli._dir_bytes`): a file's size, or every file below a directory.
///
/// On Windows a linked directory (a junction, or a symlink) is not walked: the walk would count — and `gc` would
/// then account for — whatever the link points at, which may be another volume entirely (`osutil.is_link`).
fn dir_bytes(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let child = entry.path();
        // `children[:] = [d for d in children if not osutil.is_link(...)]`: os.walk's directory children, so a linked
        // *directory* is skipped and a linked file is still counted by its own size.
        if cfg!(windows) && is_link(&child) && fs::metadata(&child).map(|meta| meta.is_dir()).unwrap_or(false) {
            continue;
        }
        total += dir_bytes(&child);
    }
    total
}

/// `osutil.is_link`: a symlink, or on Windows any reparse point — which is what a directory junction is, and what
/// `Path::is_symlink` alone misses.
fn is_link(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// `_fmt_bytes` (`cli._fmt_bytes`): bytes are integers, the larger units carry one decimal, and GB is the ceiling.
fn fmt_bytes(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if value < 1024.0 || unit == "GB" {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.0;
    }
    format!("{bytes} B")
}

/// `config.json` as an object, or `{}` when it is missing or unusable — `session.load_settings`,
/// which is the reader `doctor` uses (it must still report an environment that has a broken config).
fn settings_map(home: &Path) -> Map<String, Value> {
    freehand_core::fsutil::read_text(paths::settings_path_under(home))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn setting_str(settings: &Map<String, Value>, key: &str) -> Option<String> {
    settings.get(key).filter(|value| py_truthy(value)).map(py_str)
}

/// `providers.api_key(env)` (`providers.api_key`): the environment first, then the saved key; surrounding whitespace
/// is trimmed (0.1.6).
fn api_key(env_name: &str, store: &Store) -> Option<String> {
    if let Some(value) = env::var_os(env_name).filter(|value| !value.is_empty()) {
        return Some(value.to_string_lossy().trim().to_string());
    }
    store.api_keys().get(env_name).map(|value| value.trim().to_string())
}

/// `session.credentials_problem`: the exact sentence for a present Copilot runtime with no signed-in identity.
const NOT_SIGNED_IN_COPILOT: &str = "Not signed in with GitHub Copilot. Run `freehand login copilot`.";

/// `session.credentials_problem`, in the words the person is shown.
fn credentials_problem(settings: &Map<String, Value>, store: &Store) -> Option<String> {
    let name = setting_str(settings, "provider").unwrap_or_else(|| "openai-responses".to_string());
    let prov = Provider::parse(&name).unwrap_or(Provider::Responses);
    // `session.credentials_problem`: Copilot's official-SDK sign-in is not an API key and not an endpoint, so its branch sits
    // before the auth-mode and base-address checks. The home is the one `auth.json` lives under.
    if name == crate::copilot::PROVIDER {
        if !crate::copilot::available() {
            return Some(crate::copilot::INSTALL.to_string());
        }
        return if crate::copilot::ready(store.root()) {
            None
        } else {
            Some(NOT_SIGNED_IN_COPILOT.to_string())
        };
    }
    let mode = setting_str(settings, "auth").unwrap_or_else(|| "auto".to_string());
    // `session.credentials_problem`: the Google Cloud sign-in is the credential for the two Vertex services, checked before
    // the "no key needed" branch (a Vertex `openai-chat` service has no `api_key_env`, so the order matters).
    if mode == "google" {
        return freehand_providers::google::problem();
    }
    let env_name = freehand_session::presets::key_env(settings, &name).unwrap_or_default();
    if mode == "none" || name == Provider::Chat.name() {
        return None;
    }
    let base = setting_str(settings, "api_base").unwrap_or_else(|| prov.api_base().to_string());
    if base.trim_end_matches('/') != prov.api_base().trim_end_matches('/') {
        // A gateway or a local server may need no key at all.
        return None;
    }
    if name == Provider::Responses.name() && (mode == "auto" || mode == "chatgpt") && store.has_login() {
        return None;
    }
    if (mode == "auto" || mode == "api_key") && api_key(&env_name, store).is_some_and(|key| !key.is_empty()) {
        return None;
    }
    if name == Provider::Anthropic.name() {
        return Some(format!(
            "No Anthropic API key. Save one with `freehand login anthropic`, or set {env_name}.\n\
             (Claude subscriptions cannot be used; Claude models need an API key.)"
        ));
    }
    if mode == "chatgpt" {
        return Some("Not signed in with ChatGPT. Run `freehand login`.".to_string());
    }
    Some(format!(
        "Not signed in. One of these sets Freehand up:\n  freehand login             sign in with ChatGPT \
         (uses your Plus or Pro plan)\n  freehand login openai      save an OpenAI API key (or set {env_name})\n  \
         freehand login anthropic   save an Anthropic API key and use Claude models"
    ))
}

/// `oct(stat.S_IMODE(...))` and whether only the owner can reach the file.
#[cfg(unix)]
fn file_mode(path: &Path) -> Option<(u32, bool)> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path).ok()?.permissions().mode() & 0o777;
    Some((mode, mode & 0o077 == 0))
}

/// Windows has no mode bits, but Python's `stat.S_IMODE` still reports `0o666` for an ordinary file and `0o444`
/// for a read-only one. `cli._proxy_display` judges that mode the same way on every platform, so a writable secret is a
/// `✗` here too ("run `chmod 600 ...`" is upstream's own wording, even on Windows).
#[cfg(not(unix))]
fn file_mode(path: &Path) -> Option<(u32, bool)> {
    let meta = fs::metadata(path).ok()?;
    let mode = if meta.permissions().readonly() { 0o444 } else { 0o666 };
    Some((mode, mode & 0o077 == 0))
}

/// `_proxy_display` (`cli._proxy_display`): hide the user information of a proxy address before a support diagnostic
/// prints it. Up to the last `@`, since a password may contain `@`, `/`, `#` or `?` without being encoded.
fn proxy_display(value: &str) -> String {
    let start = scheme_len(value).unwrap_or(0);
    match value.rfind('@') {
        Some(at) if at >= start => format!("{}***{}", &value[..start], &value[at..]),
        _ => value.to_string(),
    }
}

/// The length of a leading `scheme://`, when the scheme is `[A-Za-z][A-Za-z0-9+.-]*`.
fn scheme_len(value: &str) -> Option<usize> {
    let idx = value.find("://")?;
    let scheme = &value[..idx];
    let mut chars = scheme.chars();
    if !chars.next()?.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '.' || c == '-') {
        return None;
    }
    Some(idx + 3)
}

fn proxy_detail() -> String {
    let mut parts = Vec::new();
    for key in ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "NO_PROXY"] {
        if let Some(value) = env::var_os(key).filter(|value| !value.is_empty()) {
            parts.push(format!("{key}={}", proxy_display(&value.to_string_lossy())));
        }
    }
    if parts.is_empty() {
        "none".to_string()
    } else {
        parts.join(", ")
    }
}

/// `freehand doctor` (`cli.cmd_skills`): an offline environment check, zero API calls, exit 1 only on a `✗`.
pub fn doctor() -> Result<i32, String> {
    let home = paths::home();
    let store = Store::new();
    let mut out = std::io::stdout();
    let _ = writeln!(
        out,
        "Freehand {PRODUCT_VERSION} doctor ({}, Rust {PRODUCT_VERSION})",
        platform_name()
    );
    let mut ok = true;
    let mut row = |passed: Option<bool>, label: &str, detail: &str| {
        if passed == Some(false) {
            ok = false;
        }
        doctor_row(&mut out, passed, label, detail);
    };

    // 1. Git (the snapshots behind /undo).
    match which("git") {
        Some(git) => {
            let detail = freehand_core::win::command(&git)
                .arg("--version")
                .output()
                .ok()
                .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| "git found but `git --version` gave no version".to_string());
            row(Some(true), "git", &detail);
        }
        None => row(None, "git", "not found (/undo snapshots disabled)"),
    }

    // 2. Shell. `cli.cmd_doctor`: Windows looks for the Git Bash the model's commands actually run in
    // (`osutil.find_bash`), and says what to install when there is none.
    match crate::find_bash() {
        Some(shell) => row(Some(true), "shell", &shell.display().to_string()),
        None => row(
            Some(false),
            "shell",
            if cfg!(windows) {
                crate::NO_BASH
            } else {
                "neither bash nor sh found on PATH"
            },
        ),
    }

    // 3. Credentials.
    let settings = settings_map(&home);
    let problem = credentials_problem(&settings, &store);
    row(
        Some(problem.is_none()),
        "credentials",
        if problem.is_none() {
            "configured"
        } else {
            "not configured — run `freehand login` or set an API key"
        },
    );

    // 4. Private file permissions, for the files that hold secrets. `cli.cmd_doctor`: Unix mode bits do not describe
    // Windows access lists, so there is no such row there.
    for name in ["auth.json", "web.json"] {
        if cfg!(windows) {
            continue;
        }
        let path = home.join(name);
        if !path.exists() {
            continue;
        }
        if let Some((mode, safe)) = file_mode(&path) {
            let detail = if safe {
                format!("mode {mode:#o}")
            } else {
                format!("mode {mode:#o} (too open; run `chmod 600 {}`)", path.display())
            };
            row(Some(safe), name, &detail);
        }
    }

    // 5. Proxy and the tools a session reaches for.
    row(Some(true), "proxy", &proxy_detail());
    let editor = env::var("VISUAL")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| env::var("EDITOR").ok().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| "unset".to_string());
    let clipboard = if cfg!(target_os = "macos") {
        "osascript".to_string()
    } else if cfg!(windows) {
        // `cli.cmd_doctor`: the Windows clipboard is read through PowerShell.
        "powershell".to_string()
    } else {
        which("wl-paste")
            .or_else(|| which("xclip"))
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "none".to_string())
    };
    row(
        Some(true),
        "tools",
        &format!(
            "editor={editor}, clipboard={clipboard}, node={}",
            if which("node").is_some() { "yes" } else { "no" }
        ),
    );

    // 6. Disk use under `$FREEHAND_HOME`.
    let sizes: [(&str, u64); 5] = [
        ("sessions", dir_bytes(&paths::sessions_dir_under(&home))),
        ("trace", dir_bytes(&paths::trace_dir_under(&home))),
        ("snapshots", dir_bytes(&paths::snapshots_dir_under(&home))),
        ("trash", dir_bytes(&paths::trash_dir_under(&home))),
        ("web.log", dir_bytes(&home.join("web.log"))),
    ];
    let total: u64 = sizes.iter().map(|(_, size)| *size).sum();
    let parts: Vec<String> = sizes
        .iter()
        .filter(|(_, size)| *size > 0)
        .map(|(name, size)| format!("{name} {}", fmt_bytes(*size)))
        .collect();
    let detail = if parts.is_empty() {
        "0 B (empty)".to_string()
    } else {
        format!("{} ({})", fmt_bytes(total), parts.join(", "))
    };
    if total > 1_000_000_000 {
        row(None, "disk", &format!("{detail} — run `freehand gc`"));
    } else {
        row(Some(true), "disk", &detail);
    }

    Ok(if ok { 0 } else { 1 })
}

// `_dir_bytes`/`_fmt_bytes` stay for `doctor`; `gc` delegates to `freehand-session`.
#[cfg(test)]
mod tests;

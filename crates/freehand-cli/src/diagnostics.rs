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

/// `cli.CHECK_MODEL`: live checks use this model by default, not the benchmark model (gpt-6-astra).
const CHECK_MODEL: &str = "gpt-6.1-sol";

/// `cli.CHECK_MODEL`: the tiny task the check run sends; it makes the model call `bash` and read a token file.
const CHECK_TASK: &str = "This is a connectivity check of the Freehand harness. Call the bash tool with command \
                          'echo freehand-check && cat check_token.txt' right now, then reply with its output.";

/// `cli.CHECK_MODEL`: the mark and the running verdict of one check line.
fn check_report(out: &mut dyn Write, ok: &mut bool, passed: bool, text: &str) {
    *ok = *ok && passed;
    let _ = writeln!(out, "  {} {text}", if passed { "✓" } else { "✗" });
}

/// `_tool_outputs` (`cli._tool_outputs`): the text each tool result carried, per provider transcript shape.
fn tool_outputs(items: &[Value], prov_name: &str) -> Vec<String> {
    if prov_name == freehand_providers::RESPONSES {
        return items
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("function_call_output"))
            .map(|item| py_str(item.get("output").unwrap_or(&Value::Null)))
            .collect();
    }
    if prov_name == freehand_providers::ANTHROPIC {
        return items
            .iter()
            .filter(|item| item.get("role").and_then(Value::as_str) == Some("user"))
            .filter_map(|item| item.get("content").and_then(Value::as_array))
            .flat_map(|content| content.iter())
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_result"))
            .map(|block| py_str(block.get("content").unwrap_or(&Value::Null)))
            .collect();
    }
    items
        .iter()
        .filter(|item| item.get("role").and_then(Value::as_str) == Some("tool"))
        .map(|item| py_str(item.get("content").unwrap_or(&Value::Null)))
        .collect()
}

/// `reasoning_round_trip` (`cli.reasoning_round_trip`): ask for a reasoning item, send its encrypted content back with the
/// answer, and require the second streamed reply to complete. The heads-up is a plain `reqwest` call because this
/// is the diagnostic command, not the agent's request pipeline: it must not create a session or a call trace.
async fn reasoning_round_trip(token: &str, model: &str, api_base: &str) -> Result<(bool, String), String> {
    let url = format!("{}/responses", api_base.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|error| format!("could not build the check client: {error}"))?;

    let user = |text: &str| {
        serde_json::json!({
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": text}]
        })
    };
    let call = |items: Value| {
        let client = client.clone();
        let url = url.clone();
        let token = token.to_string();
        let model = model.to_string();
        async move {
            let body = serde_json::json!({
                "model": model,
                "instructions": "You are a careful assistant.",
                "store": false,
                "stream": true,
                "reasoning": {"effort": "high"},
                "include": ["reasoning.encrypted_content"],
                "input": items
            });
            let response = client
                .post(&url)
                .header("Content-Type", "application/json")
                .header("Authorization", format!("Bearer {token}"))
                .header("User-Agent", freehand_providers::transport::USER_AGENT)
                .json(&body)
                .send()
                .await
                .map_err(|error| format!("the reasoning check request failed: {error}"))?;
            let status = response.status();
            let bytes = response
                .bytes()
                .await
                .map_err(|error| format!("the reasoning check reply could not be read: {error}"))?;
            if !status.is_success() {
                return Err(format!(
                    "the reasoning check failed with HTTP {}: {}",
                    status.as_u16(),
                    String::from_utf8_lossy(&bytes)
                ));
            }
            let text = String::from_utf8_lossy(&bytes);
            let events = freehand_providers::sse::iter_sse(&text);
            freehand_providers::responses_stream::assemble(events.into_iter())
                .map_err(|error| format!("the reasoning check stream failed: {error}"))
        }
    };

    let task = "A train leaves at 09:47 and arrives at 14:12; a second leg takes 2h55m after a 38-minute wait. \
                At what time does the trip end? Answer with the time only.";
    let items = vec![user(task)];
    let first = call(serde_json::json!(items.clone())).await?;
    let kept: Vec<Value> = first
        .items
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("reasoning"))
        .filter_map(|item| {
            let encrypted = item.get("encrypted_content")?;
            let mut keep = Map::new();
            for key in ["type", "id", "summary", "encrypted_content"] {
                if let Some(value) = item.get(key) {
                    keep.insert(key.to_string(), value.clone());
                }
            }
            // `{"type": …, "encrypted_content": …}` is the only required shape; keep the rest when present.
            keep.get("type")?;
            keep.insert("encrypted_content".into(), encrypted.clone());
            Some(Value::Object(keep))
        })
        .collect();
    if kept.is_empty() {
        return Ok((false, "no encrypted reasoning item was returned".to_string()));
    }
    let answer: Vec<Value> = first
        .items
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
        .map(|item| {
            serde_json::json!({
                "type": "message",
                "role": "assistant",
                "content": item.get("content").cloned().unwrap_or(Value::Array(Vec::new()))
            })
        })
        .collect();
    let mut second_items = items;
    second_items.extend(kept.iter().cloned());
    second_items.extend(answer);
    second_items.push(user("Add 1 hour 5 minutes to that. Time only."));
    let second = call(serde_json::json!(second_items)).await?;
    Ok((
        second.status.as_deref() == Some("completed"),
        format!("{} item(s) returned and accepted on the next request", kept.len()),
    ))
}

/// `freehand check [service]` (`cli.reasoning_round_trip`): a live check of a provider or the ChatGPT sign-in — model list, then a
/// tiny agent run that streams, calls `bash`, carries the harness status across requests, and finishes.
///
/// This is upstream's command, not the offline file validation an earlier build used (`doctor` is the offline one).
/// The one branch not ported is the ChatGPT plan's `encrypted reasoning round trip`, which needs two hand-built
/// `/responses` SSE calls; it reports `✗ … not implemented` instead of claiming a pass.
pub async fn check(args: CheckArgs) -> Result<i32, String> {
    let service = args.service.as_deref().unwrap_or("");
    let mut out = std::io::stdout();
    let mut ok = true;

    let mut preset: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    if let Some(entry) = crate::service::preset(service) {
        preset.insert("provider".to_string(), entry.provider.to_string());
        if let Some(env) = entry.api_key_env {
            preset.insert("api_key_env".to_string(), env.to_string());
        }
        if let Some(base) = entry.api_base {
            preset.insert("api_base".to_string(), base.to_string());
        }
        if let Some(model) = entry.model {
            preset.insert("model".to_string(), model.to_string());
        }
        if let Some(auth) = entry.auth {
            preset.insert("auth".to_string(), auth.to_string());
        }
    }
    match crate::service::service_settings(service, None, None) {
        Ok(extra) => preset.extend(extra),
        Err(problem) => {
            // `cli._tool_outputs`: an Azure resource (or any open place) can only be named by the person.
            if args.api_base.is_none() {
                eprintln!("{problem} Pass --api-base with the service's address.");
                return Ok(2);
            }
            preset.remove("api_base");
        }
    }

    let mut overrides = Map::new();
    let mut put = |key: &str, value: Option<String>| {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            overrides.insert(key.to_string(), Value::String(value));
        }
    };
    put(
        "provider",
        args.provider.clone().or_else(|| preset.get("provider").cloned()),
    );
    put(
        "api_base",
        args.api_base.clone().or_else(|| preset.get("api_base").cloned()),
    );
    put(
        "api_key_env",
        args.api_key_env.clone().or_else(|| preset.get("api_key_env").cloned()),
    );
    put("model", args.model.clone().or_else(|| preset.get("model").cloned()));

    let cwd = std::env::current_dir().map_err(|error| format!("could not read the working directory: {error}"))?;
    let settings = headless_settings();
    let trusted = crate::headless::trust(&settings, &cwd) == Some(true);
    let cfg = crate::headless::new_config(&cwd, false, &overrides, &settings, trusted);
    let prov_name = cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES)
        .to_string();
    let store = Store::new();
    let account = store.active().map_err(|error| error.to_string())?;
    let responses_base = freehand_providers::provider::Provider::parse(freehand_providers::RESPONSES)
        .map(|provider| provider.api_base().trim_end_matches('/').to_string())
        .unwrap_or_default();
    let use_chatgpt = prov_name == freehand_providers::RESPONSES
        && py_str(cfg.get(k::API_BASE).unwrap_or(&Value::Null)).trim_end_matches('/') == responses_base
        && account
            .as_ref()
            .map(|account| py_truthy(account.get("refresh_token").unwrap_or(&Value::Null)))
            .unwrap_or(false)
        && !overrides.contains_key("api_key_env");

    let mut chatgpt_token: Option<String> = None;
    let model = args.model.clone();
    let (run_cfg, model): (Map<String, Value>, String) = if use_chatgpt {
        let account = account.as_ref().expect("use_chatgpt implies an account");
        let _ = writeln!(
            out,
            "Freehand {PRODUCT_VERSION} check: Sign in with ChatGPT as {}",
            who(account)
        );
        let _ = writeln!(out, "  {}", crate::auth::plan_line());
        let _ = writeln!(out, "  This sends a few small requests on your ChatGPT plan.");
        let token = match store.access_token(false) {
            Ok(token) => token,
            Err(error) => {
                check_report(&mut out, &mut ok, false, &format!("listing models failed: {error}"));
                return Ok(1);
            }
        };
        chatgpt_token = Some(token.clone());
        let listed = match crate::auth::list_models(&token, &responses_base, freehand_providers::RESPONSES) {
            Ok(listed) => listed,
            Err(error) => {
                check_report(
                    &mut out,
                    &mut ok,
                    false,
                    &format!("listing models failed: {}", crate::auth::discovery_message(&error)),
                );
                return Ok(1);
            }
        };
        let slugs: Vec<String> = listed.into_iter().map(|model| model.slug).collect();
        check_report(
            &mut out,
            &mut ok,
            !slugs.is_empty(),
            &format!(
                "{} models available: {}",
                slugs.len(),
                if slugs.is_empty() {
                    "none".to_string()
                } else {
                    slugs.iter().take(12).cloned().collect::<Vec<_>>().join(", ")
                }
            ),
        );
        let model = model.unwrap_or_else(|| {
            if slugs.iter().any(|slug| slug == CHECK_MODEL) {
                CHECK_MODEL.to_string()
            } else {
                slugs.first().cloned().unwrap_or_default()
            }
        });
        if model.is_empty() {
            return Ok(1);
        }
        let mut run_cfg = Map::new();
        run_cfg.insert("model".into(), Value::String(model.clone()));
        run_cfg.insert("reasoning_effort".into(), Value::String(args.effort.clone()));
        run_cfg.insert("auth".into(), Value::String("chatgpt".into()));
        run_cfg.insert("max_turns".into(), Value::from(6));
        (run_cfg, model)
    } else {
        if let Some(problem) = credentials_problem(&cfg, &store) {
            eprintln!("{problem}");
            return Ok(1);
        }
        let base = py_str(cfg.get(k::API_BASE).unwrap_or(&Value::Null));
        let env = py_str(cfg.get(k::API_KEY_ENV).unwrap_or(&Value::Null));
        let key = match resolved_key(&cfg, &env) {
            Ok(key) => key,
            Err(message) => {
                eprintln!("{message}");
                return Ok(1);
            }
        };
        let _ = writeln!(out, "Freehand {PRODUCT_VERSION} check: {prov_name} at {base}");
        let mut slugs: Vec<String> = Vec::new();
        let listed = if prov_name == crate::copilot::PROVIDER {
            // `cli.cmd_check`: the bridge's list, and the display status it carries remembered for `status`.
            let home = paths::home();
            match crate::copilot::invoke(&home, "models", None, crate::copilot::DEFAULT_TIMEOUT) {
                Ok(result) => {
                    crate::copilot::remember(&home, result.get("status").unwrap_or(&Value::Null));
                    result
                        .get("models")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|model| {
                            let slug = model.get("slug")?.as_str()?.to_string();
                            Some(crate::auth::ModelEntry {
                                slug: slug.clone(),
                                name: slug,
                            })
                        })
                        .collect::<Vec<_>>()
                }
                Err(error) => {
                    let _ = writeln!(out, "  · model list skipped ({error})");
                    Vec::new()
                }
            }
        } else {
            match crate::auth::list_models(key.as_deref().unwrap_or(""), &base, &prov_name) {
                Ok(listed) => listed,
                Err(error) => {
                    let _ = writeln!(
                        out,
                        "  · model list skipped ({})",
                        crate::auth::discovery_message(&error)
                    );
                    Vec::new()
                }
            }
        };
        slugs.extend(listed.into_iter().map(|model| model.slug));
        check_report(
            &mut out,
            &mut ok,
            !slugs.is_empty(),
            &format!(
                "{} models listed (sample: {})",
                slugs.len(),
                if slugs.is_empty() {
                    "none".to_string()
                } else {
                    slugs.iter().take(6).cloned().collect::<Vec<_>>().join(", ")
                }
            ),
        );
        let configured = py_str(cfg.get(k::MODEL).unwrap_or(&Value::Null));
        let model = model.unwrap_or_else(|| {
            if configured.is_empty() {
                slugs.first().cloned().unwrap_or_default()
            } else {
                configured
            }
        });
        if model.is_empty() {
            eprintln!("Pass --model MODEL (none configured and model list returned none).");
            return Ok(1);
        }
        let mut run_cfg = cfg.clone();
        run_cfg.insert("model".into(), Value::String(model.clone()));
        run_cfg.insert("reasoning_effort".into(), Value::String(args.effort.clone()));
        run_cfg.insert("max_turns".into(), Value::from(6));
        (run_cfg, model)
    };

    let _ = writeln!(out, "  model for the run: {model} (reasoning effort {})", args.effort);

    // `cli.cmd_check`: a throwaway session and work directory; the task makes the model read a file through bash.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|age| age.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("freehand-check-{}-{nanos}", std::process::id()));
    let sdir = root.join("session");
    let work = root.join("work");
    let setup = (|| -> Result<(), String> {
        fs::create_dir_all(&sdir).map_err(|error| format!("could not create the check session: {error}"))?;
        fs::create_dir_all(&work).map_err(|error| format!("could not create the check workdir: {error}"))?;
        fs::write(work.join("check_token.txt"), "ok\n")
            .map_err(|error| format!("could not write the check token: {error}"))?;
        fs::write(sdir.join("prompt.md"), freehand_core::prompt::TEMPLATE)
            .map_err(|error| format!("could not write prompt.md: {error}"))?;
        let task = format!("{}{CHECK_TASK}\n", crate::headless::context_block(&work, 40000, false));
        fs::write(sdir.join("task.md"), task).map_err(|error| format!("could not write task.md: {error}"))?;
        let mut config = run_cfg.clone();
        config.insert("workdir".into(), Value::String(path_text(&work)));
        fs::write(
            sdir.join("config.json"),
            serde_json::to_string(&Value::Object(config)).unwrap_or_default(),
        )
        .map_err(|error| format!("could not write the check config: {error}"))?;
        Ok(())
    })();
    if let Err(message) = setup {
        eprintln!("{message}");
        let _ = fs::remove_dir_all(&root);
        return Ok(1);
    }
    let run = crate::headless::run_check_agent(&sdir).await;
    let _ = fs::remove_dir_all(&root);
    let run = match run {
        Ok(run) => run,
        Err(message) => {
            eprintln!("{message}");
            return Ok(1);
        }
    };
    let rc = run.exit_code;
    let done = run.meta.get("status").and_then(Value::as_str) == Some("done");
    let model_calls = run.meta.get("model_calls").and_then(Value::as_u64).unwrap_or(0);
    let status = py_str(run.meta.get("status").unwrap_or(&Value::Null));
    let suffix = if done {
        String::new()
    } else {
        format!(
            " — {}",
            py_str(run.meta.get("finish_summary").unwrap_or(&Value::Null))
                .chars()
                .take(600)
                .collect::<String>()
        )
    };
    check_report(
        &mut out,
        &mut ok,
        done,
        &format!("agent run: status {status} after {model_calls} model calls{suffix}"),
    );
    let completed = run
        .events
        .get(EventKind::ResponseCompleted.as_str())
        .copied()
        .unwrap_or(0);
    let output_items = run
        .events
        .get(EventKind::ResponseOutputItemDone.as_str())
        .copied()
        .unwrap_or(0);
    let total: u64 = run.events.values().sum();
    check_report(
        &mut out,
        &mut ok,
        completed >= 1 && output_items >= 1,
        &format!("streaming: {completed} completed responses, {total} events"),
    );
    let outputs = tool_outputs(&run.items, &prov_name);
    check_report(
        &mut out,
        &mut ok,
        outputs.iter().any(|output| output.contains("freehand-check")),
        "function tool call (bash) accepted and executed",
    );
    if use_chatgpt {
        // `cli.reasoning_round_trip.call`: two direct `/responses` calls; the second must accept the first call's encrypted reasoning.
        let round_trip = match chatgpt_token.as_deref() {
            Some(token) => reasoning_round_trip(token, &model, &responses_base).await,
            None => Err("no ChatGPT access token is available".to_string()),
        };
        match round_trip {
            Ok((passed, detail)) => check_report(
                &mut out,
                &mut ok,
                passed,
                &format!("encrypted reasoning round trip: {detail}"),
            ),
            Err(error) => check_report(
                &mut out,
                &mut ok,
                false,
                &format!("encrypted reasoning round trip failed: {error}"),
            ),
        }
        let developer = run
            .items
            .iter()
            .filter(|item| item.get("role").and_then(Value::as_str) == Some("developer"))
            .count();
        check_report(
            &mut out,
            &mut ok,
            developer > 0 && done && model_calls >= 2,
            &format!("developer-role status messages accepted ({developer} in the transcript)"),
        );
    } else {
        check_report(
            &mut out,
            &mut ok,
            done && model_calls >= 2,
            &format!("multi-turn tool + status round trip accepted ({model_calls} model calls)"),
        );
    }
    let meta = &run.meta;
    let _ = writeln!(
        out,
        "  tokens: input {} (cached {}), output {}",
        thousands_u64(meta.get("input_tokens").and_then(Value::as_u64).unwrap_or(0)),
        thousands_u64(meta.get("cached_tokens").and_then(Value::as_u64).unwrap_or(0)),
        thousands_u64(meta.get("output_tokens").and_then(Value::as_u64).unwrap_or(0)),
    );
    let _ = writeln!(
        out,
        "{}",
        if ok && rc == 0 {
            "All checks passed."
        } else {
            "Some checks failed."
        }
    );
    Ok(if ok && rc == 0 { 0 } else { 1 })
}

/// The settings `check` builds its config from; the CLI's own reader, so the two commands cannot drift.
fn headless_settings() -> Map<String, Value> {
    crate::headless::load_settings()
}

/// The API key this config would send: the explicit `api_key_env` first, then the provider's own variable, validated
/// like `providers.request_key`.
fn resolved_key(cfg: &Map<String, Value>, env: &str) -> Result<Option<String>, String> {
    let provider = freehand_providers::provider::Provider::parse(
        cfg.get(k::PROVIDER)
            .and_then(Value::as_str)
            .unwrap_or(freehand_providers::RESPONSES),
    )
    .unwrap_or(freehand_providers::provider::Provider::Responses);
    let name = if env.is_empty() {
        freehand_session::presets::key_env(
            cfg,
            cfg.get(k::PROVIDER)
                .and_then(Value::as_str)
                .unwrap_or(freehand_providers::RESPONSES),
        )
        .unwrap_or_default()
    } else {
        env.to_string()
    };
    if name.is_empty() {
        return Ok(None);
    }
    let store = Store::new();
    let key = crate::auth::resolve_api_key(&store, provider, None, Some(&name));
    crate::auth::validate_api_key(key, &name)
}

/// `f"{n:,}"`.
fn thousands_u64(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `str(path)` as Python spells it: no `\\?\` prefix (see `freehand-session`'s reader for the same rule).
fn path_text(path: &Path) -> String {
    path.to_string_lossy()
        .strip_prefix(r"\\?\")
        .map(str::to_string)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// `acct.get("email") or acct["subject"]` (`cli.remote_sign_in`).
fn who(account: &Value) -> String {
    match account.get("email") {
        Some(email) if py_truthy(email) => py_str(email),
        _ => account
            .get("subject")
            .map(py_str)
            .unwrap_or_else(|| "(unknown)".to_string()),
    }
}

// `_dir_bytes`/`_fmt_bytes` stay for `doctor`; `gc` delegates to `freehand-session`.
#[cfg(test)]
mod tests;

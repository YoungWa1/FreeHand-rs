// FreeHand desktop shell (Tauri v2).
//
// The page is the untouched upstream web UI served by the local FreeHand service; this shell supplies the process,
// the window, and the `window.freehandDesktop` bridge that the Electron preload used to provide.
//
// Three facts learned by building it here:
//   * an application command is refused ("not allowed. Plugin not found") unless a permission file grants it;
//   * the WebView2 profile must be an explicitly chosen writable directory;
//   * `desktop.platform` must be darwin/win32/linux, not macos/windows/linux.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use freehand_desktop_core::{
    feed_from_github_release, installer_path_allowed as installer_path_allowed_in, is_release_asset_url,
    manifest_sha256, navigation_allowed, service_url_from_line, split_service_url, update_public_key, verify_manifest,
    version_newer, GITHUB_REPO,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

mod drag;
mod menu;
mod notify;

pub(crate) fn project_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// Where the shell keeps the little state the page asks it to remember.
fn state_file() -> PathBuf {
    service_home().join("desktop-state.json")
}

/// Is this an installed copy rather than a checkout? NSIS puts `uninstall.exe` beside the shell; a `cargo build`
/// output has no such file. Guessing from the path alone would be wrong for a packaged debug build.
fn installed_layout() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let has_runtime = dir.join("freehand-rs.exe").exists() || dir.join("freehand.exe").exists();
    if dir.join("uninstall.exe").exists() || has_runtime && dir.join("Uninstall.exe").exists() {
        Some(dir)
    } else {
        None
    }
}

/// `project_root()` is a compile-time constant, which is right for a checkout and wrong for anything installed:
/// it would point at the machine that built the package. An installed copy keeps its state under the user's local
/// app data instead, and adopts a checkout's home the first time it runs so existing sessions do not vanish.
pub(crate) fn service_home() -> PathBuf {
    if let Some(explicit) = std::env::var_os("FREEHAND_HOME") {
        return PathBuf::from(explicit);
    }
    if installed_layout().is_some() {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            let home = base.join("FreeHand-rs").join(".freehand-home");
            // 旧品牌的数据目录（`%LOCALAPPDATA%\FreeHand\.freehand-home`）自动迁移到 FreeHand-rs，旧目录保留不删。
            adopt_legacy_home(&home, &base.join("FreeHand").join(".freehand-home"));
            adopt_checkout_home(&home);
            return home;
        }
    }
    project_root().join(".freehand-home")
}

/// Adopt the previous brand's user data (`%LOCALAPPDATA%\FreeHand\.freehand-home`) into FreeHand-rs once. WebView2
/// caches and logs are not copied; the old directory is left in place (nothing is deleted).
fn adopt_legacy_home(target: &Path, legacy: &Path) {
    if target.exists() || !legacy.is_dir() {
        return;
    }
    if copy_tree(legacy, target, true).is_ok() {
        shell_log("migrated the previous FreeHand data directory into FreeHand-rs");
    }
}

/// Copy a directory tree. With `skip_ephemeral` (the brand migration), regenerable caches and logs
/// (`.webview-data`, `shell.log*`, `web.log*`, `shell-report.txt`, `web-fallback*`) are left out; the checkout
/// adoption copies everything. One implementation for both callers (X F19).
fn copy_tree(from: &Path, to: &Path, skip_ephemeral: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if skip_ephemeral {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let ephemeral = matches!(
                name.as_ref(),
                ".webview-data" | "shell.log" | "shell.log.1" | "shell-report.txt" | "web.log" | "web.log.1"
            ) || name.starts_with("web-fallback");
            if ephemeral {
                continue;
            }
        }
        let path = entry.path();
        let destination = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &destination, skip_ephemeral)?;
        } else {
            std::fs::copy(&path, &destination)?;
        }
    }
    Ok(())
}

/// Copy a checkout's `.freehand-home` into an installed copy's home, once. Copy rather than move: if anything is
/// still running from the checkout, moving files it holds open fails halfway and leaves neither location usable.
fn adopt_checkout_home(target: &Path) {
    if target.exists() {
        return;
    }
    let legacy = project_root().join(".freehand-home");
    if !legacy.is_dir() {
        return;
    }
    if copy_tree(&legacy, target, false).is_ok() {
        shell_log("adopted the checkout's .freehand-home into the installed home");
    }
}

/// The FreeHand runtime binary the shell drives with `web --background`.
///
/// The installer ships one unified runtime, `freehand-rs.exe` (core CLI plus the productization layer), so that
/// name is preferred next to the shell. A separate `freehand.exe` is still accepted as a fallback for checkouts and
/// pre-unification installations; the Python venv remains the last resort for side-by-side comparison only.
fn freehand_bin() -> PathBuf {
    if let Ok(explicit) = std::env::var("FREEHAND_BIN") {
        return PathBuf::from(explicit);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["freehand-rs.exe", "freehand.exe"] {
                let candidate = dir.join(name);
                if candidate.exists() {
                    return candidate;
                }
            }
        }
    }
    // Developing in this workspace: use the runtime cargo just built, release before debug. `freehand-rs.exe`
    // first (the unified runtime), then the plain core binary.
    let root = project_root();
    for candidate in [
        root.join("target").join("release").join("freehand-rs.exe"),
        root.join("target").join("debug").join("freehand-rs.exe"),
        root.join("target").join("release").join("freehand.exe"),
        root.join("target").join("debug").join("freehand.exe"),
    ] {
        if candidate.exists() {
            return candidate;
        }
    }
    root.join("..")
        .join("FreeHand")
        .join(".venv")
        .join("Scripts")
        .join("freehand.exe")
}

/// `shell.log` is rotated to `shell.log.1` once it grows past 1 MiB.
const SHELL_LOG_MAX_BYTES: u64 = 1024 * 1024;

/// Append one line about what the shell did. A window that flashes looks the same whether the shell is navigating
/// it repeatedly or the page is repainting itself, and neither is visible from a terminal — so the shell records
/// what it does and the question becomes a file to read instead of a description to interpret.
fn shell_log(message: &str) {
    // The service URL carries the bearer token as `?token=...`; never write it to the log (F77).
    let message = &redact_tokens(message);
    let home = service_home();
    let _ = std::fs::create_dir_all(&home);
    // Keep the log bounded: rotate to `shell.log.1` once it passes 1 MiB (docs/28 §1.5).
    freehand_desktop_core::rotate_log_if_big(&home.join("shell.log"), SHELL_LOG_MAX_BYTES);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join("shell.log"))
    {
        let _ = writeln!(file, "{stamp:.3} {message}");
    }
}

/// Replace the value of every `token=` / `ticket=` query parameter with `***` (F77).
fn redact_tokens(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let bytes = message.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let rest = &message[index..];
        let key = if rest.starts_with("token=") {
            Some("token=")
        } else if rest.starts_with("ticket=") {
            Some("ticket=")
        } else {
            None
        };
        if let Some(key) = key {
            out.push_str(key);
            out.push_str("***");
            index += key.len();
            while index < bytes.len() {
                let ch = message[index..].chars().next().unwrap_or(' ');
                if matches!(ch, '&' | ' ' | '"' | '\'' | ')' | ']' | '\n' | '\r') {
                    break;
                }
                index += ch.len_utf8();
            }
            continue;
        }
        let ch = message[index..].chars().next().unwrap_or(' ');
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

/// `freehand web --background` prints one JSON line and exits; the daemon keeps serving.
fn start_service() -> Result<String, String> {
    let mut command = Command::new(freehand_bin());
    command
        .args(["web", "--background"])
        .env("FREEHAND_HOME", service_home())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // A console executable started from a GUI table gets a console window of its own; upstream Electron hid it the
    // same way. Without this the installed app shows a black window next to it for as long as the service runs.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let out = command.output().map_err(|error| {
        format!(
            "FreeHand-rs could not run `{} web --background`: {error}",
            freehand_bin().display()
        )
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = stderr.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("");
        return Err(format!(
            "FreeHand-rs's local service exited with {}. {}",
            out.status,
            if detail.is_empty() {
                "There was no error text."
            } else {
                detail
            }
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next().unwrap_or_default().trim();
    let url = with_desktop_marker(&service_url_from_line(first)?);
    shell_log(&format!("service started: {url}"));
    Ok(url)
}

/// Mark a service URL as the desktop shell's main page (`GET /?desktop=1` serves a CSP whose `connect-src` allows
/// Tauri's IPC custom protocol, so the browser attaches a real `Origin` header to every `invoke`). `auth.js` strips
/// only `token` from the address, so reloads keep the marker. Plain browsers never request the marker and keep the
/// upstream CSP byte for byte.
fn with_desktop_marker(url: &str) -> String {
    if url.split(['?', '&']).any(|part| part == "desktop=1") {
        return url.to_string();
    }
    format!("{url}{}desktop=1", if url.contains('?') { "&" } else { "?" })
}

/// Pid of the service when it answers a cookie-authenticated ping, or `None` when it does not.
fn service_pid() -> Option<u64> {
    let raw = std::fs::read(service_home().join("web.json")).ok()?;
    let state: Value = serde_json::from_slice(&raw).ok()?;
    let (port, token) = split_service_url(state["url"].as_str()?)?;
    let (status, body) = http_local(port, "GET", "/api/ping", Some(&token))?;
    if status != 200 {
        return None;
    }
    let digits: String = body
        .split("\"pid\"")
        .nth(1)?
        .chars()
        .take_while(|c| c.is_ascii_digit() || c.is_whitespace() || *c == ':')
        .filter(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// Watch the service the way the upstream Electron shell does: a ping on a timer, and two failures in a row replace
/// it. The page is navigated to the new URL afterwards, so a replaced service does not leave a dead document.
///
/// `FREEHAND_WATCHDOG_SECS` shortens the interval for tests; the shipped value is 60.
fn spawn_watchdog(app: AppHandle) {
    let interval = std::env::var("FREEHAND_WATCHDOG_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|s| *s > 0)
        .unwrap_or(60);
    std::thread::spawn(move || {
        let mut failures = 0u32;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(interval));
            if service_pid().is_some() {
                failures = 0;
                continue;
            }
            failures += 1;
            if failures < 2 {
                continue;
            }
            failures = 0;
            eprintln!("[watchdog] the service stopped answering; restarting it");
            shell_log("watchdog: restarting the service after two failed pings");
            let reply = restart_blocking();
            if let Some(url) = reply["url"].as_str() {
                navigate_to_service(&app, url);
                eprintln!("[watchdog] service replaced: {url}");
                shell_log(&format!("watchdog: navigated to the replacement service {url}"));
                continue;
            }
            // The restart itself failed: ask instead of looping silently (`12-manual-walkthrough.md`'s recovery step).
            eprintln!("[watchdog] restart failed: {reply}");
            shell_log(&format!("watchdog: restart failed: {reply}"));
            let detail = format!(
                "FreeHand-rs's background service stopped and could not be restarted.\n\nShell log: {}",
                service_home().join("shell.log").display()
            );
            ask_to_recover(app.clone(), &detail);
            break;
        }
    });
}

/// Publish a replacement service's port and navigate the main window to it (X F1): `on_navigation` and
/// `trusted_caller` read [`SERVICE_PORT`], so both follow the restarted service instead of rejecting it forever.
fn navigate_to_service(app: &AppHandle, url: &str) {
    let url = with_desktop_marker(url);
    if let Some((port, _)) = split_service_url(&url) {
        SERVICE_PORT.store(port, std::sync::atomic::Ordering::Relaxed);
    }
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    match url.parse() {
        Ok(parsed) => {
            if let Err(error) = window.navigate(parsed) {
                shell_log(&format!("navigation to the replacement service failed: {error}"));
            }
        }
        Err(error) => shell_log(&format!("replacement service URL is invalid ({error}): {url}")),
    }
}

/// The recovery prompt after a failed restart: **Retry** runs the start path again (and re-arms the watchdog), **Quit**
/// exits. Unlike the silent restart this keeps a broken install from thrashing forever without saying anything.
fn ask_to_recover(app: AppHandle, detail: &str) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    let app_for_answer = app.clone();
    app.dialog()
        .message(detail)
        .title("FreeHand-rs could not start")
        .buttons(MessageDialogButtons::OkCancelCustom("Retry".into(), "Quit".into()))
        .show(move |retry| {
            if !retry {
                app_for_answer.exit(0);
                return;
            }
            let reply = restart_blocking();
            if let Some(url) = reply["url"].as_str() {
                navigate_to_service(&app_for_answer, url);
                shell_log(&format!("recovery: retry started the service at {url}"));
            } else {
                shell_log(&format!("recovery: retry failed: {reply}"));
            }
            spawn_watchdog(app_for_answer.clone());
        });
}

/// Serialises every read-modify-write of `desktop-state.json` in this process (X F3): `menu::save_window` and the
/// IPC commands used to hold different (or no) locks and overwrote each other's keys.
pub(crate) static STATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn read_state() -> Value {
    let path = state_file();
    let raw = match std::fs::read(&path) {
        Ok(raw) => raw,
        Err(_) => return json!({}),
    };
    match serde_json::from_slice::<Value>(&raw) {
        Ok(value) if value.is_object() => value,
        _ => {
            // A corrupt or non-object file is backed up instead of being silently replaced or indexed into (X F3).
            let backup = path.with_extension("json.corrupt");
            let _ = std::fs::remove_file(&backup);
            let _ = std::fs::rename(&path, &backup);
            json!({})
        }
    }
}

fn write_state_locked(value: &Value) {
    let path = state_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(raw) = serde_json::to_vec_pretty(value) {
        // Atomic replace: a crash mid-write keeps the previous state instead of leaving half a JSON file (X F3).
        let _ = freehand_core::fsutil::write_atomic_unique(&path, &raw);
    }
}

/// Read, mutate and write `desktop-state.json` under [`STATE_LOCK`], returning the new state.
pub(crate) fn update_state(change: impl FnOnce(&mut Value)) -> Value {
    let _guard = STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = read_state();
    change(&mut state);
    write_state_locked(&state);
    state
}

/// Merge one level deep, the way the page's `saveUIState({k: v})` calls expect.
fn merge(target: &mut Value, patch: &Value) {
    if let (Some(dst), Some(src)) = (target.as_object_mut(), patch.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
}

// ---- the 13 bridge members ------------------------------------------------------------------------------------ //

async fn pick_folder_impl(app: AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog().file().pick_folder(move |p| {
        let _ = tx.send(p);
    });
    rx.recv().ok().flatten().map(|p| p.to_string())
}

/// The menu's "Open Folder…": calls the same picker without a `#[tauri::command]` name clash.
pub(crate) async fn pick_folder_for_menu(app: AppHandle) -> Option<String> {
    pick_folder_impl(app).await
}

async fn save_as_impl(app: AppHandle, name: String) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog().file().set_file_name(&name).save_file(move |p| {
        let _ = tx.send(p);
    });
    rx.recv().ok().flatten().map(|p| p.to_string())
}

fn set_shortcuts_impl(keys: Value) -> Value {
    // The menu is rebuilt from these keys; until the menu module lands, record them so the page can read them back.
    update_state(|state| state["shortcuts"] = keys);
    json!({"ok": true})
}

/// The page owns the interface language; the injected shim reports it here so the native menu can follow.
///
/// Upstream only translates DOM text (`web/i18n.js`); a native menu is outside the DOM, so without this the shell
/// stays English whatever the page shows.
fn set_language_impl(app: AppHandle, lang: String) -> Value {
    let lang = if lang.to_ascii_lowercase().starts_with("zh") {
        "zh"
    } else {
        "en"
    };
    let mut changed = false;
    update_state(|state| {
        if state.get("lang").and_then(Value::as_str) != Some(lang) {
            state["lang"] = Value::String(lang.to_string());
            changed = true;
        }
    });
    if changed {
        menu::relabel(&app);
    }
    json!({"ok": true, "lang": lang})
}

/// One blocking HTTP request to the local service. Loopback only, so a hand-written request keeps `reqwest` out of
/// the shell; the service answers with a small JSON body and closes.
fn http_local(port: u16, method: &str, path: &str, token: Option<&str>) -> Option<(u16, String)> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).ok()?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if method == "POST" {
        req.push_str("Content-Type: application/json\r\nContent-Length: 0\r\n");
    }
    if let Some(t) = token {
        // 0.1.4 authenticates with `Authorization: Bearer`; the Cookie is kept only for older builds.
        req.push_str(&format!("Authorization: Bearer {t}\r\n"));
        req.push_str(&format!("Cookie: freehand_token_{port}={t}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text.split_whitespace().nth(1)?.parse().ok()?;
    Some((status, text))
}

async fn restart_service_impl() -> Value {
    // The stop waits for the old service to disappear; run it off the IPC thread so the page never freezes.
    tauri::async_runtime::spawn_blocking(restart_blocking)
        .await
        .unwrap_or_else(|_| json!({"ok": false, "error": "the restart task panicked"}))
}

fn restart_blocking() -> Value {
    // The service is stopped through its own `/api/shutdown` endpoint: the CLI also has a hidden `web --stop`, but
    // it removes `web.json` after an authenticated ping, so the shell drives the shutdown directly instead.
    if let Ok(raw) = std::fs::read(service_home().join("web.json")) {
        if let Ok(state) = serde_json::from_slice::<Value>(&raw) {
            let url = state["url"].as_str().unwrap_or_default();
            if let Some((port, token)) = split_service_url(url) {
                let _ = http_local(port, "POST", "/api/shutdown", Some(&token));
                for _ in 0..25 {
                    if http_local(port, "GET", "/api/ping", Some(&token)).is_none() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
            }
        }
    }
    let _ = std::fs::remove_file(service_home().join("web.json"));
    match start_service() {
        Ok(url) => json!({"ok": true, "url": url}),
        Err(message) => json!({"ok": false, "error": message}),
    }
}

/// A `Command` that never opens a console window over the app, the same rule `start_service` follows for the
/// service it launches.
fn quiet_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// The feed the last "Check for Updates" read, so the install step verifies against the same release without a
/// second GitHub API request (the unauthenticated API is rate limited).
static LAST_FEED: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

fn remembered_feed() -> Option<Value> {
    LAST_FEED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// The latest published release of this project, as the GitHub REST API describes it.
fn github_latest_release_url() -> String {
    format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest")
}

/// Where an update feed lives, in precedence order:
///
/// 1. `FREEHAND_UPDATE_FEED` (a local path or an `http(s)` URL) — an explicit override;
/// 2. `$FREEHAND_HOME/update-feed.json` — a local feed a person dropped in;
/// 3. the latest release of [`GITHUB_REPO`], translated by [`feed_from_github_release`].
///
/// The feed shape stays `{version, url, notes, sha256?}` so the page and the menu ask one question.
fn update_feed() -> Option<Value> {
    let source = std::env::var("FREEHAND_UPDATE_FEED")
        .ok()
        .filter(|value| !value.is_empty());
    let raw = match source {
        Some(source) if source.starts_with("http://") || source.starts_with("https://") => fetch_text(&source)?,
        Some(source) => std::fs::read_to_string(source).ok()?,
        None => {
            let path = service_home().join("update-feed.json");
            if path.is_file() {
                std::fs::read_to_string(path).ok()?
            } else {
                let release: Value = serde_json::from_str(&fetch_text(&github_latest_release_url())?).ok()?;
                return feed_from_github_release(&release);
            }
        }
    };
    serde_json::from_str(&raw).ok()
}

/// `curl` is bundled with Windows 10+; the PowerShell fallback covers a host that removed it.
fn fetch_text(url: &str) -> Option<String> {
    let output = quiet_command("curl")
        .args([
            "-L",
            "--fail",
            "--silent",
            "--show-error",
            "--connect-timeout",
            "5",
            "--max-time",
            "20",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: FreeHand-Desktop",
            url,
        ])
        .output()
        .ok()?;
    if output.status.success() {
        return String::from_utf8(output.stdout).ok();
    }
    let script = format!(
        "(Invoke-WebRequest -UseBasicParsing -Uri '{url}').Content",
        url = url.replace('\'', "''")
    );
    let output = quiet_command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `check_updates` against [`update_feed`]: by default the latest release of [`GITHUB_REPO`] on GitHub, unless
/// `FREEHAND_UPDATE_FEED` or `$FREEHAND_HOME/update-feed.json` overrides it. No feed reachable means "you are on
/// the latest version", never an error sentence.
fn check_updates_impl() -> Value {
    let current = freehand_core::APP_VERSION;
    let feed = update_feed();
    if let Some(feed) = feed.as_ref() {
        *LAST_FEED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(feed.clone());
    }
    let latest = feed
        .as_ref()
        .and_then(|feed| feed.get("version").and_then(Value::as_str))
        .unwrap_or(current)
        .to_string();
    let available = version_newer(&latest, current);
    let url = feed
        .as_ref()
        .and_then(|feed| feed.get("url").and_then(Value::as_str))
        .unwrap_or_default()
        .to_string();
    let notes = feed
        .as_ref()
        .and_then(|feed| feed.get("notes").and_then(Value::as_str))
        .unwrap_or_default()
        .to_string();
    let message = if available {
        format!("FreeHand-rs {latest} is available.")
    } else {
        "You are on the latest version.".to_string()
    };
    let sha256 = feed
        .as_ref()
        .and_then(|feed| feed.get("sha256").and_then(Value::as_str))
        .unwrap_or_default()
        .to_string();
    // Whether the feed also carries a signed update manifest (optional since 2026-12-23: automatic installs use it
    // when present and fall back to the release feed's own SHA-256 otherwise).
    let signed = feed.as_ref().is_some_and(|feed| {
        ["manifest_url", "manifest_sig_url"].iter().all(|key| {
            feed.get(*key)
                .and_then(Value::as_str)
                .is_some_and(|url| !url.is_empty())
        })
    });
    json!({
        "available": available,
        "version": current,
        "latest": latest,
        "url": url,
        "notes": notes,
        "sha256": sha256,
        "signed": signed,
        "message": message
    })
}

/// The menu's "Check for Updates": the same answer the page gets, without a `#[tauri::command]` name clash.
pub(crate) fn check_updates_for_menu() -> Value {
    check_updates_impl()
}

/// Download (or open) the new installer and hand over to it.
///
/// A download is allowed without `FREEHAND_ALLOW_UNSIGNED_UPDATE` only when it is one of this project's own GitHub
/// release assets, and then the bytes must match the `sha256` the latest-release API reports for that asset (the
/// digest GitHub computes on upload). Feeds without a digest still need the explicit environment switch. Local
/// installers are checked by [`installer_path_allowed`].
/// Download `url` to `path`, resuming and retrying until it finishes.
///
/// A single curl with `--max-time 600` turned a slow or stalled GitHub connection into a permanent "could not be
/// downloaded": this machine reaches the release assets at ~100 KB/s with occasional stalls, so a 12.7 MB installer
/// could neither finish inside 600 s nor survive a reset. Each attempt resumes from the partial file (`-C -`) and
/// aborts after 20 s below 4 KB/s, so a stalled transfer restarts from where it stopped instead of hanging.
///
/// curl's `--speed-time` only covers an established transfer. A TCP connect can succeed and the TLS handshake (or a
/// proxy tunnel) can then hang forever with a zero-byte output file; that is exactly what happened when 0.1.5.43
/// tried to install 0.1.5.45 and the window looked dead. The child is therefore watched here: if the partial file
/// does not grow for 20 s it is killed and the next attempt resumes. `--max-time` is a hard ceiling per attempt, and
/// when the feed reports the asset size (`expected_size`) reaching that many bytes completes immediately, even if
/// curl has not exited yet.
fn download_installer(url: &str, path: &std::path::Path, expected_size: Option<u64>) -> Result<(), String> {
    download_installer_with(url, path, expected_size, std::time::Duration::from_secs(20))
}

fn download_installer_with(
    url: &str,
    path: &std::path::Path,
    expected_size: Option<u64>,
    stall_after: std::time::Duration,
) -> Result<(), String> {
    let current_len = || std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    let mut last_error = String::new();
    for attempt in 1..=40 {
        if expected_size.is_some_and(|total| total > 0 && current_len() >= total) {
            return Ok(());
        }
        let mut child = match quiet_command("curl")
            .args([
                "-L",
                "--fail",
                "--silent",
                "--show-error",
                "--connect-timeout",
                "10",
                "--max-time",
                "300",
                "--speed-limit",
                "4096",
                "--speed-time",
                "20",
                "-C",
                "-",
                "-w",
                "%{http_code}",
                "-o",
            ])
            .arg(path)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                last_error = error.to_string();
                if attempt < 40 {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                }
                continue;
            }
        };
        let mut seen = current_len();
        let mut grew_at = std::time::Instant::now();
        let mut stalled = false;
        let mut wait_error: Option<String> = None;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {}
                Err(error) => {
                    wait_error = Some(error.to_string());
                    let _ = child.kill();
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
            let size = current_len();
            if size > seen {
                seen = size;
                grew_at = std::time::Instant::now();
            }
            // The feed knows the exact asset size. All bytes present means the download is complete even if curl is
            // still tearing down its connection (and retrying with `-C -` against a complete file would get HTTP 416).
            if expected_size.is_some_and(|total| total > 0 && size >= total) {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(());
            }
            if grew_at.elapsed() >= stall_after {
                // curl may have finished (or failed, e.g. with HTTP 416) during this poll interval: judge it by
                // its exit status rather than reporting a stall.
                if matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
                stalled = true;
                let _ = child.kill();
                break;
            }
        }
        let output = child.wait_with_output();
        let stderr = output
            .as_ref()
            .map(|out| String::from_utf8_lossy(&out.stderr).trim().to_string())
            .unwrap_or_default();
        let size = current_len();
        if expected_size.is_some_and(|total| total > 0 && size >= total) {
            return Ok(());
        }
        // `curl -C -` exits 0 when the server answers HTTP 416 ("already complete"): with only a truncated partial
        // file that is a false success which would otherwise repeat on every retry with the same bytes. The
        // `--write-out` status tells 416 apart from a real 200/206 without depending on the feed carrying a size.
        let http_status: String = output
            .as_ref()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .unwrap_or_default();
        let resume_refused = http_status == "416"
            || output.as_ref().ok().is_some_and(|out| {
                out.status.code() == Some(33) || {
                    let lower = stderr.to_ascii_lowercase();
                    lower.contains("416") || lower.contains("byte ranges")
                }
            });
        if resume_refused {
            let _ = std::fs::remove_file(path);
            last_error = "the server refused to resume the download; restarting from the beginning".to_string();
            if attempt < 40 {
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            continue;
        }
        let status = output.as_ref().ok().map(|out| out.status);
        if let Some(error) = wait_error {
            last_error = error;
        } else if stalled {
            last_error = format!(
                "download made no progress for 20s{}{}",
                if stderr.is_empty() { "" } else { ": " },
                stderr
            );
        } else if let Some(status) = status {
            if status.success() {
                return Ok(());
            }
            last_error = format!(
                "curl exited with {status}{}{}",
                if stderr.is_empty() { "" } else { ": " },
                stderr
            );
        } else if let Some(error) = output.err() {
            last_error = error.to_string();
        }
        if attempt < 40 {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    }
    Err(format!("the installer could not be downloaded ({last_error})"))
}

/// R2 (2026-12-18): download and verify the signed update manifest. `Ok(Some(digest))` is the manifest's SHA-256
/// for this installer; `Ok(None)` means the feed carries no signed manifest; `Err` means a manifest or signature was
/// present but did not verify (the caller must not install).
fn verified_update_digest(feed: &Value, asset_name: &str) -> Result<Option<String>, String> {
    let manifest_url = feed.get("manifest_url").and_then(Value::as_str).unwrap_or_default();
    let signature_url = feed.get("manifest_sig_url").and_then(Value::as_str).unwrap_or_default();
    if manifest_url.is_empty() || signature_url.is_empty() {
        return Ok(None);
    }
    let manifest = fetch_text(manifest_url).ok_or_else(|| "the update manifest could not be downloaded".to_string())?;
    let signature =
        fetch_text(signature_url).ok_or_else(|| "the update manifest signature could not be downloaded".to_string())?;
    let verified = verify_manifest(manifest.as_bytes(), &signature, &update_public_key())?;
    // A signed manifest for an older version is refused: a downgrade must never be installed automatically (F103).
    if let Some(version) = verified
        .get("version")
        .and_then(Value::as_str)
        .filter(|version| !version.is_empty())
    {
        if !version_newer(version, freehand_core::APP_VERSION) {
            return Err(format!(
                "the signed update manifest is for version {version}, which is not newer than {}.",
                freehand_core::APP_VERSION
            ));
        }
    }
    manifest_sha256(&verified, asset_name)
        .map(Some)
        .ok_or_else(|| format!("the signed update manifest has no SHA-256 for {asset_name}"))
}

/// The SHA-256 the downloaded installer must match: the verified signed manifest's digest when the release has one,
/// otherwise the release feed's own `sha256` (GitHub's asset digest). A signed manifest is optional since
/// 2026-12-23: an automatic update installs without one.
fn expected_update_digest(feed: Option<&Value>, signed: Option<String>) -> Option<String> {
    signed.or_else(|| {
        feed.and_then(|feed| feed.get("sha256").and_then(Value::as_str))
            .filter(|digest| !digest.is_empty())
            .map(str::to_string)
    })
}

pub(crate) fn install_update_impl(url: String) -> Value {
    shell_log(&format!("update: install requested for {url}"));
    // Only the exact value "1" turns the signature requirement off (F73); any other value keeps it on.
    let explicit = std::env::var("FREEHAND_ALLOW_UNSIGNED_UPDATE")
        .map(|value| value == "1")
        .unwrap_or(false);
    let remote = url.starts_with("http://") || url.starts_with("https://");
    if !explicit && remote && !is_release_asset_url(&url) {
        return json!({
            "ok": false,
            "error": "Automatic installation is only allowed for this project's GitHub release assets. Download the installer from the release page and run it yourself."
        });
    }
    // Resolve the feed (remembered by the preceding "Check for updates") before downloading so the downloader knows
    // the asset size, and so the later signature verification is against that same feed.
    let same_url = |feed: &Value| feed.get("url").and_then(Value::as_str) == Some(url.as_str());
    let feed = if remote {
        remembered_feed()
            .filter(same_url)
            .or_else(|| update_feed().filter(same_url))
    } else {
        None
    };
    let expected_size = feed
        .as_ref()
        .and_then(|feed| feed.get("size").and_then(Value::as_u64))
        .filter(|size| *size > 0);
    let installer = if remote {
        // The URL is feed-controlled: keep the temporary file name to a safe alphabet so it cannot escape the
        // temporary directory or smuggle path separators.
        let name: String = url
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or("FreeHand-setup.exe")
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let path = std::env::temp_dir().join(format!("freehand-update-{}-{name}", std::process::id()));
        if let Err(error) = download_installer(&url, &path, expected_size) {
            shell_log(&format!("update: download failed: {error}"));
            return json!({"ok": false, "error": error});
        }
        shell_log("update: installer downloaded");
        path
    } else {
        // A local installer is unsigned by construction; refuse it unless the person explicitly turned the
        // signature requirement off, so a page can never hand the shell an arbitrary executable (F103).
        if !explicit {
            shell_log("update: local installer refused without FREEHAND_ALLOW_UNSIGNED_UPDATE=1");
            return json!({
                "ok": false,
                "error": "A local installer is unsigned; set FREEHAND_ALLOW_UNSIGNED_UPDATE=1 to install it anyway."
            });
        }
        let path = std::path::PathBuf::from(&url);
        if !installer_path_allowed_in(&path, &service_home(), &std::env::temp_dir()) {
            return json!({
                "ok": false,
                "error": "A local installer must be a .exe/.msi/.dmg/.pkg/.deb/.AppImage file inside the FreeHand-rs home or the temporary directory."
            });
        }
        path
    };
    if remote {
        // A signed update manifest (`update-manifest.json` + `.sig`, ed25519) is optional: when the release has one
        // it is verified with the embedded key and its SHA-256 is used; otherwise the release feed's own `sha256`
        // (GitHub's asset digest) checks the installer. An update with neither is still installed — automatic
        // installation no longer requires a signed manifest.
        let asset_name = url
            .split('?')
            .next()
            .unwrap_or(url.as_str())
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_string();
        let signed = match feed.as_ref().map(|feed| verified_update_digest(feed, &asset_name)) {
            Some(Ok(digest)) => digest,
            Some(Err(error)) => {
                let _ = std::fs::remove_file(&installer);
                shell_log(&format!("update: {error}"));
                return json!({"ok": false, "error": error});
            }
            None => None,
        };
        let expected = expected_update_digest(feed.as_ref(), signed);
        match expected {
            Some(digest) => match freehand_core::hash::sha256_file_hex(&installer) {
                Ok(actual) if actual.eq_ignore_ascii_case(&digest) => {}
                _ => {
                    let _ = std::fs::remove_file(&installer);
                    shell_log("update: downloaded installer failed the SHA-256 check; discarded");
                    return json!({
                        "ok": false,
                        "error": "The downloaded installer does not match the expected SHA-256; it was discarded and not run."
                    });
                }
            },
            None => shell_log("update: the feed carries no SHA-256; installing without a digest check"),
        }
    }
    match quiet_command(&installer).spawn() {
        Ok(mut child) => {
            // Give an installer that fails immediately a chance to show it (X F2).
            std::thread::sleep(std::time::Duration::from_millis(300));
            if let Ok(Some(status)) = child.try_wait() {
                if !status.success() {
                    let _ = std::fs::remove_file(&installer);
                    shell_log(&format!("update: installer exited immediately with {status}"));
                    return json!({"ok": false, "error": format!("the installer exited immediately with {status}")});
                }
            }
            shell_log("update: installer launched; exiting so it can replace the binaries");
            // The installer replaces this binary; leaving now lets it write the file.
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                std::process::exit(0);
            });
            json!({"ok": true})
        }
        Err(error) => {
            shell_log(&format!("update: installer could not start: {error}"));
            json!({"ok": false, "error": format!("the installer could not start: {error}")})
        }
    }
}

fn save_ui_state_impl(changes: Value) -> Value {
    // Re-read before merging: `set_shortcuts` and `remember_folder` write the same file, and a snapshot taken at
    // startup would silently undo them.
    update_state(|ui| merge(ui, &changes));
    json!({"ok": true})
}

fn ack_ui_state_impl(_changes: Value) -> Value {
    // Acknowledged changes are already persisted; acknowledging must not write again.
    json!({"ok": true})
}

fn last_folder_impl() -> Option<String> {
    read_state()["folder"].as_str().map(str::to_string)
}

fn remember_folder_impl(folder: Option<String>) {
    update_state(|state| state["folder"] = folder.map(Value::String).unwrap_or(Value::Null));
}

fn attention_impl(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
    }
}

fn focus_impl(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

async fn notify_impl(app: AppHandle, title: String, body: String, id: String, look: Value) -> Value {
    notify::show(&app, &title, &body, &id, &look)
}

fn file_thumbnail_impl(path: String) -> String {
    // The page falls back to its own placeholder when this is empty; a real thumbnail comes with P0-e.
    if Path::new(&path).exists() {
        path
    } else {
        String::new()
    }
}

fn report_impl(text: String) {
    // A smoke-test hook, not a general file write: debug builds write into FreeHand's own home, and a release
    // build only does so when `FREEHAND_ALLOW_REPORT` is set.
    if !cfg!(debug_assertions) && std::env::var_os("FREEHAND_ALLOW_REPORT").is_none() {
        return;
    }
    let home = service_home();
    let _ = std::fs::create_dir_all(&home);
    let _ = std::fs::write(home.join("shell-report.txt"), text);
}

fn ping_impl() -> String {
    "pong".to_string()
}

// ---- IPC caller guard ---------------------------------------------------------------------------------------- //

/// The port the local service listens on, published by `setup` before the window exists.
static SERVICE_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

/// Whether a bridge call comes from the service page itself.
///
/// The capability grants the IPC bridge to loopback (`http://127.0.0.1:*`) because the port is picked at run time.
/// This runtime check narrows that to the one origin the main window is actually showing, so another local page
/// loaded into any webview cannot drive the shell's commands.
fn trusted_caller(window: &tauri::WebviewWindow) -> bool {
    let port = SERVICE_PORT.load(std::sync::atomic::Ordering::Relaxed);
    if port == 0 || window.label() != "main" {
        return false;
    }
    match window.url() {
        Ok(url) => {
            url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1") | Some("localhost"))
                && url.port() == Some(port)
        }
        Err(_) => false,
    }
}

/// An owned extractor for the `Origin` header of an IPC call: it names the frame that made the request, so a
/// nested frame from another local port or page is refused even when the top-level window shows the trusted
/// service (F71/K-2). Owned so async commands can take it without borrowing the invoke message.
///
/// Two origins belong to the shell itself: the local service page (`http://127.0.0.1:<port>`) and the bundled
/// shell pages served by Tauri (`http://tauri.localhost`, `tauri://localhost`). They are tracked separately because
/// only `focus` accepts the bundled notice card; every service command requires the service origin.
#[derive(Clone, Copy, Debug, Default)]
struct TrustedOrigin {
    service: bool,
    shell: bool,
}

/// Classify an IPC `Origin` header. A missing header, another loopback port or any remote origin classifies as
/// neither the service page nor a bundled shell page.
fn classify_origin(origin: &str, service_port: u16) -> TrustedOrigin {
    let Ok(url) = origin.parse::<tauri::Url>() else {
        return TrustedOrigin::default();
    };
    let service = service_port != 0
        && url.scheme() == "http"
        && matches!(url.host_str(), Some("127.0.0.1") | Some("localhost"))
        && url.port() == Some(service_port);
    let shell = match url.scheme() {
        "http" | "https" => url.host_str() == Some("tauri.localhost"),
        "tauri" => url.host_str() == Some("localhost"),
        _ => false,
    };
    TrustedOrigin { service, shell }
}

impl<'de, R: tauri::Runtime> tauri::ipc::CommandArg<'de, R> for TrustedOrigin {
    fn from_command(command: tauri::ipc::CommandItem<'de, R>) -> Result<Self, tauri::ipc::InvokeError> {
        let port = SERVICE_PORT.load(std::sync::atomic::Ordering::Relaxed);
        let origin = command
            .message
            .headers()
            .get("origin")
            .and_then(|value| value.to_str().ok());
        Ok(origin.map(|value| classify_origin(value, port)).unwrap_or_default())
    }
}

fn refused_json() -> Value {
    json!({"ok": false, "error": "This request did not come from the FreeHand-rs page."})
}

/// `focus` is the one command the shell-owned notice card may invoke: the card is non-focusable by design and raises
/// the main window when clicked. The notice window is a bundled shell page and is checked against the shell origin;
/// the main window additionally needs `trusted_caller` (service URL) and the service origin. Every other guarded
/// command requires the service origin too.
fn focus_caller_allowed(label: &str, main_trusted: bool, origin: TrustedOrigin) -> bool {
    match label {
        "notice" => origin.shell,
        "main" => main_trusted && origin.service,
        _ => false,
    }
}

/// Wrap an inner command with the caller check, so the page-facing name is always guarded.
macro_rules! guarded_command {
    ($name:ident($($arg:ident : $ty:ty),*) -> $ret:ty, $refuse:expr, $inner:ident) => {
        #[tauri::command]
        fn $name(window: tauri::WebviewWindow, origin: TrustedOrigin, $($arg: $ty),*) -> $ret {
            if !trusted_caller(&window) || !origin.service {
                return $refuse;
            }
            $inner($($arg),*)
        }
    };
    (async $name:ident($($arg:ident : $ty:ty),*) -> $ret:ty, $refuse:expr, $inner:ident) => {
        #[tauri::command]
        async fn $name(window: tauri::WebviewWindow, origin: TrustedOrigin, $($arg: $ty),*) -> $ret {
            // Drop the window handle before awaiting so the future stays `Send`.
            let trusted = trusted_caller(&window) && origin.service;
            drop(window);
            if !trusted {
                return $refuse;
            }
            $inner($($arg),*).await
        }
    };
    (unit $name:ident($($arg:ident : $ty:ty),*), $inner:ident) => {
        #[tauri::command]
        fn $name(window: tauri::WebviewWindow, origin: TrustedOrigin, $($arg: $ty),*) {
            if !trusted_caller(&window) || !origin.service {
                return;
            }
            $inner($($arg),*)
        }
    };
}

guarded_command!(async pick_folder(app: AppHandle) -> Option<String>, None, pick_folder_impl);
guarded_command!(async save_as(app: AppHandle, name: String) -> Option<String>, None, save_as_impl);
guarded_command!(set_shortcuts(keys: Value) -> Value, refused_json(), set_shortcuts_impl);
guarded_command!(
    set_language(app: AppHandle, lang: String) -> Value,
    refused_json(),
    set_language_impl
);
guarded_command!(async restart_service() -> Value, refused_json(), restart_service_impl);
#[tauri::command]
async fn check_updates(window: tauri::WebviewWindow, origin: TrustedOrigin) -> Value {
    if !trusted_caller(&window) || !origin.service {
        return refused_json();
    }
    // The GitHub round trip runs on the blocking pool, not the UI/async worker (X F2).
    match tauri::async_runtime::spawn_blocking(check_updates_impl).await {
        Ok(value) => value,
        Err(_) => json!({"ok": false, "error": "Could not check for updates."}),
    }
}
/// Download, verify and start the installer on a blocking worker while the page awaits the answer. The command is
/// async, so the window keeps painting during the one-to-two-minute download; the About page shows a "Downloading
/// update…" state on the disabled button until this resolves. Only a failure returns here (the success path exits the
/// shell so the installer can replace it), and the page shows that error as a toast. A second click while an install
/// is in flight is a no-op.
#[tauri::command]
async fn install_update(window: tauri::WebviewWindow, origin: TrustedOrigin, url: String) -> Value {
    if !trusted_caller(&window) || !origin.service {
        return refused_json();
    }
    static INSTALLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if INSTALLING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return json!({"ok": true});
    }
    let outcome = match tauri::async_runtime::spawn_blocking(move || install_update_impl(url)).await {
        Ok(outcome) => outcome,
        Err(error) => {
            shell_log(&format!("update: worker failed: {error}"));
            json!({"ok": false, "error": "The update could not be installed."})
        }
    };
    if outcome.get("ok").and_then(Value::as_bool) != Some(true) {
        INSTALLING.store(false, std::sync::atomic::Ordering::SeqCst);
        let error = outcome
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("The update could not be installed.");
        shell_log(&format!("update: failed: {error}"));
    }
    outcome
}
guarded_command!(
    save_ui_state(changes: Value) -> Value,
    refused_json(),
    save_ui_state_impl
);
guarded_command!(
    ack_ui_state(_changes: Value) -> Value,
    refused_json(),
    ack_ui_state_impl
);
guarded_command!(last_folder() -> Option<String>, None, last_folder_impl);
guarded_command!(unit remember_folder(folder: Option<String>), remember_folder_impl);
guarded_command!(unit attention(app: AppHandle), attention_impl);
/// The notice card is deliberately non-focusable and asks the shell to raise the main window when clicked. It is a
/// shell-owned window (label `notice`, only ever loaded from the bundled `notice.html`), so `focus` alone accepts it
/// in addition to the main service page; every other guarded command still requires `trusted_caller` (`main`). Like
/// those commands it takes `TrustedOrigin`, so a frame on a foreign origin cannot reach it either.
#[tauri::command]
fn focus(window: tauri::WebviewWindow, origin: TrustedOrigin, app: AppHandle) {
    if focus_caller_allowed(window.label(), trusted_caller(&window), origin) {
        focus_impl(app);
    }
}
guarded_command!(async notify(app: AppHandle, title: String, body: String, id: String, look: Value) -> Value, refused_json(), notify_impl);
guarded_command!(
    file_thumbnail(path: String) -> String,
    String::new(),
    file_thumbnail_impl
);
guarded_command!(unit report(text: String), report_impl);
guarded_command!(ping() -> String, String::new(), ping_impl);

/// The bridge, injected into the page before any of its own scripts run.
fn shim_script(platform: &str) -> String {
    format!(
        r#"
window.freehandDesktop = (() => {{
  const internals = window.__TAURI_INTERNALS__;
  const invoke = (cmd, args) => internals.invoke(cmd, args);
  const send = (cmd, args) => {{ invoke(cmd, args).catch((e) => console.error("[shell]", cmd, e)); }};
  const paths = new WeakMap();
  return {{
    platform: "{platform}",
    pickFolder: () => invoke("pick_folder"),
    setShortcuts: (keys) => invoke("set_shortcuts", {{ keys }}),
    saveAs: (name) => invoke("save_as", {{ name: String(name) }}),
    restartService: () => invoke("restart_service"),
    checkUpdates: () => invoke("check_updates"),
    installUpdate: (url) => invoke("install_update", {{ url: String(url) }}),
    saveUIState: (changes) => invoke("save_ui_state", {{ changes }}),
    ackUIState: (changes) => invoke("ack_ui_state", {{ changes }}),
    lastFolder: () => invoke("last_folder"),
    rememberFolder: (folder) => send("remember_folder", {{ folder: folder === null ? null : String(folder) }}),
    attention: () => send("attention", {{}}),
    focus: () => send("focus", {{}}),
    notify: (title, body, id, look) => send("notify", {{
      title: String(title || ""), body: String(body || ""), id: String(id || ""),
      look: {{ ok: Boolean(look && look.ok), dark: Boolean(look && look.dark), lang: String((look && look.lang) || "") }}
    }}),
    pathFor: (file) => paths.get(file) || "",
    thumbnailFor: async (file) => {{
      const p = paths.get(file);
      return p ? await invoke("file_thumbnail", {{ path: p }}) : "";
    }},
    onCommand: (listener) => {{
      const handler = internals.transformCallback((e) => listener(e.payload.name, e.payload.value));
      return internals
        .invoke("plugin:event|listen", {{ event: "command", target: {{ kind: "Any" }}, handler }})
        .then((eventId) => () =>
          internals.invoke("plugin:event|unlisten", {{ event: "command", eventId }}).catch(() => {{}}));
    }},
    // Internal: the drag shim records each synthesized File's on-disk path here.
    __setPath: (file, path) => paths.set(file, path)
  }};
}})();

// The page's interface language lives in the DOM (`documentElement.lang`, set by web/i18n.js). A native menu
// cannot read it, so the shim reports the value and every change.
//
// The report must wait for `window.__TAURI_INTERNALS__` (the page bridge with `withGlobalTauri: false`): an
// initialization script runs before Tauri's IPC globals are installed, so reporting here immediately would throw
// and be swallowed, leaving the menu English while the page is Chinese.
(() => {{
  const report = () => {{
    try {{
      const raw = (document.documentElement && document.documentElement.lang) || navigator.language || "en";
      window.__TAURI_INTERNALS__.invoke("set_language", {{ lang: String(raw) }}).catch(() => {{}});
    }} catch (e) {{ /* reported again on the next mutation */ }}
  }};
  const start = () => {{
    if (!window.__TAURI_INTERNALS__ || typeof window.__TAURI_INTERNALS__.invoke !== "function") {{
      setTimeout(start, 60);
      return;
    }}
    report();
    if (document.documentElement) {{
      new MutationObserver(report).observe(document.documentElement, {{ attributes: true, attributeFilter: ["lang"] }});
    }}
  }};
  start();
}})();

// Throttle `focus` listeners. Measured on Windows: the window reports 236 focused true/false transitions in 25
// seconds, and `web/panels.js` refreshes the side panels on every one of them, so the Git panel redraws forever and
// the window reads as flashing. The flapping is in the host, not the page, and the page is not ours to edit, so the
// events delivered to it are rate limited instead: the first still arrives, the repeated ones inside the window do
// not. This is a delivery filter, not a change to what the page is.
(() => {{
  const gap = 30000;
  const add = window.addEventListener;
  const wrapped = new Map();
  window.addEventListener = function (type, handler, options) {{
    if (type !== "focus" || typeof handler !== "function") {{
      return add.call(this, type, handler, options);
    }}
    let throttled = wrapped.get(handler);
    if (!throttled) {{
      throttled = function (event) {{
        const now = Date.now();
        if (now - (throttled.__last || 0) < gap) return;
        throttled.__last = now;
        return handler.call(this, event);
      }};
      wrapped.set(handler, throttled);
    }}
    return add.call(this, type, throttled, options);
  }};
}})();
"#
    )
}

fn main() {
    let profile = service_home().join(".webview-data");
    std::fs::create_dir_all(&profile).ok();
    std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &profile);
    // WebView2 stops compositing an occluded window and repaints when it comes back, which on Windows shows as a
    // flash every time the window is raised - and as a burst of them at startup while the occlusion state settles.
    // Turning that calculation off keeps the surface composited; background throttling goes with it for the same
    // reason (a throttled page repaints everything when it is resumed).
    std::env::set_var(
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        "--disable-features=CalculateNativeWinOcclusion --disable-backgrounding-occluded-windows \
         --disable-renderer-backgrounding",
    );
    std::fs::create_dir_all(service_home()).ok();
    let service = start_service();

    // darwin/win32/linux, not macos/windows/linux: the page keys its whole macOS layout off `darwin`.
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let shim = shim_script(platform);

    tauri::Builder::default()
        // First, so a second launch never reaches the rest of the setup: it raises the existing window instead.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            pick_folder,
            save_as,
            set_shortcuts,
            set_language,
            restart_service,
            check_updates,
            install_update,
            save_ui_state,
            ack_ui_state,
            last_folder,
            remember_folder,
            attention,
            focus,
            notify,
            file_thumbnail,
            report,
            ping,
        ])
        .setup(move |app| {
            // A service that could not start is a sentence to read, not a panic in a windowless process: the page
            // cannot exist without its address, so the shell says what happened and leaves.
            let url = match &service {
                Ok(url) => url.clone(),
                Err(message) => {
                    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                    shell_log(&format!("service failed: {message}"));
                    app.dialog()
                        .message(message.as_str())
                        .title("FreeHand-rs could not start")
                        .kind(MessageDialogKind::Error)
                        .blocking_show();
                    app.handle().exit(1);
                    return Ok(());
                }
            };
            // The window is created visible on purpose; see the comment on the builder below. The page-load event
            // is still logged, which is what the flashing-window investigations read.
            let service_port = split_service_url(&url).map(|(port, _)| port).unwrap_or(0);
            SERVICE_PORT.store(service_port, std::sync::atomic::Ordering::Relaxed);
            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.parse()?))
                .title("FreeHand-rs")
                .inner_size(1280.0, 860.0)
                .data_directory(service_home().join(".webview-data"))
                .initialization_script(&shim)
                .on_navigation(move |target| {
                    // Read the live port, not the one captured at window creation (X F1).
                    let allowed = navigation_allowed(target, SERVICE_PORT.load(std::sync::atomic::Ordering::Relaxed));
                    if !allowed {
                        shell_log(&format!("navigation refused: {target}"));
                    }
                    allowed
                })
                // Deliberately visible from the start. Creating the window hidden and calling show() later looked
                // like the way to avoid a launch flash, but on Windows the WebView2 host created hidden does not
                // paint when it is finally shown: the window comes up with a transparent content area, so whatever
                // is behind it shows through and the app looks like it is flickering. A brief unpainted frame is the
                // lesser problem.
                .on_page_load(move |_window, payload| {
                    shell_log(&format!("page load: {:?}", payload.event()));
                })
                .build()?;
            drag::install(&window);
            // Focus transitions are logged because the page refreshes its side panels whenever the window gains
            // focus; a window that keeps losing and regaining it therefore redraws them in a loop, which reads as
            // flashing and never shows up as a network problem on its own.
            {
                let watcher = window.clone();
                window.on_window_event(move |event| {
                    if let tauri::WindowEvent::Focused(state) = event {
                        shell_log(&format!("window focused={state}"));
                    }
                    let _ = &watcher;
                });
            }
            menu::setup(&app.handle().clone());
            spawn_watchdog(app.handle().clone());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running the Tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unsigned_feed_uses_its_sha256_and_needs_no_signature_manifest() {
        let digest = json!({"sha256": "abc123"});
        assert_eq!(expected_update_digest(Some(&digest), None).as_deref(), Some("abc123"));
        let empty = json!({"sha256": ""});
        assert_eq!(expected_update_digest(Some(&empty), None), None);
        assert_eq!(
            expected_update_digest(Some(&digest), Some("signed".to_string())).as_deref(),
            Some("signed")
        );
        assert_eq!(expected_update_digest(None, None), None);
    }

    #[test]
    fn a_download_stalled_before_its_first_byte_is_killed_and_retried() {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("local listener");
        let addr = listener.local_addr().expect("address");
        let server = std::thread::spawn(move || {
            // First connection: TCP is accepted but no HTTP response ever arrives (the TLS/proxy-tunnel hang shape).
            let (mut first, _) = listener.accept().expect("first connection");
            let mut request = [0u8; 2048];
            let _ = first.read(&mut request);
            std::thread::sleep(std::time::Duration::from_millis(900));
            drop(first);
            // The retry gets the real bytes.
            let (mut second, _) = listener.accept().expect("retry connection");
            let _ = second.read(&mut request);
            let _ = second.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
            let _ = second.flush();
        });
        let path = std::env::temp_dir().join(format!("freehand-watchdog-{}.bin", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let started = std::time::Instant::now();
        let result = download_installer_with(
            &format!("http://{addr}/FreeHand-setup.exe"),
            &path,
            Some(5),
            std::time::Duration::from_millis(250),
        );
        assert!(result.is_ok(), "the stalled first attempt must be retried: {result:?}");
        assert_eq!(std::fs::read(&path).expect("downloaded file"), b"hello");
        assert!(
            started.elapsed() >= std::time::Duration::from_millis(900),
            "the first attempt really stalled"
        );
        let _ = std::fs::remove_file(&path);
        server.join().expect("server thread");
    }

    #[test]
    fn a_partial_file_that_already_has_the_feed_size_needs_no_more_network_attempts() {
        let path = std::env::temp_dir().join(format!("freehand-complete-{}.bin", std::process::id()));
        std::fs::write(&path, b"hello").unwrap();
        // Port 1 is closed: any contact would fail, so Ok proves the size check short-circuited before spawning curl.
        let result = download_installer_with(
            "http://127.0.0.1:1/never-contacted.exe",
            &path,
            Some(5),
            std::time::Duration::from_millis(250),
        );
        assert!(result.is_ok(), "{result:?}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_notice_window_may_only_raise_the_main_window_through_the_focus_allowlist() {
        let service = TrustedOrigin {
            service: true,
            shell: false,
        };
        let shell = TrustedOrigin {
            service: false,
            shell: true,
        };
        let remote = TrustedOrigin::default();
        assert!(
            focus_caller_allowed("notice", false, shell),
            "the bundled notice card can ask for focus"
        );
        assert!(
            !focus_caller_allowed("notice", false, service),
            "the service page cannot use the notice exception"
        );
        assert!(
            !focus_caller_allowed("notice", false, remote),
            "a foreign origin cannot use the notice exception"
        );
        assert!(focus_caller_allowed("main", true, service));
        assert!(
            !focus_caller_allowed("main", true, shell),
            "a bundled page cannot reach the main window's command path"
        );
        assert!(
            !focus_caller_allowed("main", false, service),
            "a main window on another URL stays refused"
        );
        assert!(
            !focus_caller_allowed("other", true, shell),
            "another label cannot inherit the notice exception"
        );
    }

    #[test]
    fn ipc_origins_distinguish_the_service_page_from_the_bundled_shell_pages() {
        let service = classify_origin("http://127.0.0.1:4242", 4242);
        assert!(service.service && !service.shell);
        let localhost = classify_origin("http://localhost:4242", 4242);
        assert!(localhost.service && !localhost.shell);
        for shell in ["http://tauri.localhost", "https://tauri.localhost", "tauri://localhost"] {
            let origin = classify_origin(shell, 4242);
            assert!(origin.shell && !origin.service, "{shell} is a shell origin");
        }
        for foreign in [
            "",
            "not a url",
            "http://127.0.0.1:4243",
            "https://127.0.0.1:4242",
            "http://example.test",
            "http://tauri.localhost.evil.test",
            "tauri://localhost.evil.test",
        ] {
            let origin = classify_origin(foreign, 4242);
            assert!(!origin.service && !origin.shell, "{foreign} must not be trusted");
        }
        let disabled = classify_origin("http://127.0.0.1:0", 0);
        assert!(
            !disabled.service && !disabled.shell,
            "no service port, no service origin"
        );
    }

    #[test]
    fn the_desktop_main_page_url_keeps_its_token_and_carries_the_csp_marker() {
        let marked = with_desktop_marker("http://127.0.0.1:4321/?token=deadbeef");
        assert_eq!(marked, "http://127.0.0.1:4321/?token=deadbeef&desktop=1");
        assert_eq!(
            split_service_url(&marked),
            Some((4321, "deadbeef".to_string())),
            "the desktop marker must not hide the token from port/token parsing"
        );
        assert_eq!(
            with_desktop_marker(&marked),
            marked,
            "the marker is added once, not on every restart or navigation"
        );
        assert_eq!(
            with_desktop_marker("http://127.0.0.1:4321/"),
            "http://127.0.0.1:4321/?desktop=1"
        );
    }

    #[test]
    fn every_command_the_shim_invokes_is_registered_under_the_same_name() {
        // Regression: guarding the bridge renamed the registered handlers to `cmd_*`, while the injected shim kept
        // invoking `check_updates` and friends ("Command check_updates not found" in the shell). The registered
        // names and the names the shim invokes are one contract; this test pins it.
        let source = include_str!("main.rs");
        let list_start = source.find("generate_handler![").expect("handler list") + "generate_handler![".len();
        let list_end = source[list_start..].find(']').expect("handler list end") + list_start;
        let registered: Vec<String> = source[list_start..list_end]
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect();
        let shim = shim_script("win32");
        let mut invoked = Vec::new();
        let mut rest = shim.as_str();
        while let Some(at) = rest.find("invoke(\"") {
            let after = &rest[at + "invoke(\"".len()..];
            let end = after.find('"').expect("closing quote");
            invoked.push(after[..end].to_string());
            rest = &after[end + 1..];
        }
        assert!(!invoked.is_empty(), "the shim must invoke the bridge");
        for name in &invoked {
            if name.starts_with("plugin:") {
                // Tauri's own event commands (`plugin:event|listen` / `plugin:event|unlisten`), used by the
                // `onCommand` listener (`__TAURI_INTERNALS__`, `withGlobalTauri: false`): not shell commands.
                continue;
            }
            assert!(
                registered.iter().any(|command| command == name),
                "the shim invokes `{name}` but the shell registers {registered:?}"
            );
        }
    }

    #[test]
    fn every_registered_command_has_a_permission_listed_in_the_default_capability() {
        // Regression: `install_update` was registered in `generate_handler!` but had no `[[permission]]` entry nor a
        // capability listing, so Tauri refused the page's invoke and the Install update button looked dead.
        let source = include_str!("main.rs");
        let start = source.find("generate_handler![").expect("handler list") + "generate_handler![".len();
        let end = source[start..].find(']').expect("handler list end") + start;
        let handlers: Vec<String> = source[start..end]
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect();
        let shell = include_str!("../permissions/shell.toml");
        let capability = include_str!("../capabilities/default.json");
        assert!(!handlers.is_empty(), "generate_handler! must list the commands");
        for name in &handlers {
            let needle = format!("\"{name}\"");
            let block = shell
                .split("[[permission]]")
                .find(|block| block.contains("commands.allow") && block.contains(&needle))
                .unwrap_or_else(|| panic!("shell.toml has no [[permission]] allowing command `{name}`"));
            let identifier = block
                .lines()
                .find_map(|line| line.trim().strip_prefix("identifier = "))
                .map(|value| value.trim().trim_matches('"').to_string())
                .unwrap_or_else(|| panic!("permission for `{name}` has no identifier"));
            assert!(
                capability.contains(&format!("\"{identifier}\"")),
                "capability default.json does not list `{identifier}` (permission for `{name}`)"
            );
        }
    }

    #[test]
    fn a_refused_resume_restarts_the_download_from_zero_instead_of_looping_on_http_416() {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("local listener");
        let addr = listener.local_addr().expect("address");
        let server = std::thread::spawn(move || {
            let mut saw_range = false;
            let mut served_full = false;
            for _ in 0..8 {
                let Ok((mut socket, _)) = listener.accept() else { break };
                let mut buffer = [0u8; 4096];
                let read = socket.read(&mut buffer).unwrap_or(0);
                let head = String::from_utf8_lossy(&buffer[..read]).to_ascii_lowercase();
                if head.contains("range:") {
                    saw_range = true;
                    let _ = socket.write_all(
                        b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                } else {
                    served_full = true;
                    let _ = socket
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n0123456789");
                }
                let _ = socket.flush();
                if served_full {
                    break;
                }
            }
            (saw_range, served_full)
        });
        let path = std::env::temp_dir().join(format!("freehand-416-{}.bin", std::process::id()));
        // A partial file from an earlier attempt, and a feed that carries no size.
        std::fs::write(&path, b"01234").unwrap();
        let result = download_installer_with(
            &format!("http://{addr}/FreeHand-setup.exe"),
            &path,
            None,
            std::time::Duration::from_secs(2),
        );
        assert!(result.is_ok(), "the 416 must restart the download: {result:?}");
        assert_eq!(std::fs::read(&path).expect("downloaded file"), b"0123456789");
        let (saw_range, served_full) = server.join().expect("server thread");
        assert!(saw_range, "the first attempt must try to resume the partial file");
        assert!(served_full, "after the refused resume the download restarts from zero");
        let _ = std::fs::remove_file(&path);
    }
}

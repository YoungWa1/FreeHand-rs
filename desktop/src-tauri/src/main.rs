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
    if dir.join("uninstall.exe").exists() || dir.join("freehand.exe").exists() && dir.join("Uninstall.exe").exists() {
        Some(dir)
    } else {
        None
    }
}

/// `project_root()` is a compile-time constant, which is right for a checkout and wrong for anything installed:
/// it would point at the machine that built the package. An installed copy keeps its state under the user's local
/// app data instead, and adopts a checkout's home the first time it runs so existing sessions do not vanish.
fn service_home() -> PathBuf {
    if let Some(explicit) = std::env::var_os("FREEHAND_HOME") {
        return PathBuf::from(explicit);
    }
    if installed_layout().is_some() {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let home = PathBuf::from(local).join("FreeHand").join(".freehand-home");
            adopt_checkout_home(&home);
            return home;
        }
    }
    project_root().join(".freehand-home")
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
    if copy_tree(&legacy, target).is_ok() {
        shell_log("adopted the checkout's .freehand-home into the installed home");
    }
}

fn copy_tree(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        let destination = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &destination)?;
        } else {
            std::fs::copy(&path, &destination)?;
        }
    }
    Ok(())
}

/// The FreeHand command line: packaged next to the shell, or the checkout's venv during development.
fn freehand_bin() -> PathBuf {
    if let Ok(explicit) = std::env::var("FREEHAND_BIN") {
        return PathBuf::from(explicit);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join("freehand.exe");
            if candidate.exists() {
                return candidate;
            }
        }
    }
    // Developing in this workspace: use the Rust backend cargo just built, release before debug. The Python
    // checkout is the last resort and exists only for comparing the two implementations side by side.
    let root = project_root();
    for candidate in [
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

/// Append one line about what the shell did. A window that flashes looks the same whether the shell is navigating
/// it repeatedly or the page is repainting itself, and neither is visible from a terminal — so the shell records
/// what it does and the question becomes a file to read instead of a description to interpret.
fn shell_log(message: &str) {
    let home = service_home();
    let _ = std::fs::create_dir_all(&home);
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
            "FreeHand could not run `{} web --background`: {error}",
            freehand_bin().display()
        )
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = stderr.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("");
        return Err(format!(
            "FreeHand's local service exited with {}. {}",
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
    let url = service_url_from_line(first)?;
    shell_log(&format!("service started: {url}"));
    Ok(url)
}

/// The one line `freehand web --background` prints: `{"url": "http://127.0.0.1:<port>/?token=…"}`.
///
/// The three checks are the upstream Electron shell's: the service must be on loopback, must carry a token, and a
/// line that is not JSON is an installation problem rather than a URL. Returning a sentence instead of panicking is
/// what lets `main` show it in a dialog: a GUI process that unwinds here dies without telling the person anything.
fn service_url_from_line(line: &str) -> Result<String, String> {
    if line.is_empty() {
        return Err("FreeHand's local service printed no address. Reinstall FreeHand.".to_string());
    }
    let value: Value = serde_json::from_str(line)
        .map_err(|error| format!("FreeHand's local service printed an unreadable address ({error}): {line}"))?;
    let url = value["url"].as_str().unwrap_or_default();
    if !url.starts_with("http://127.0.0.1:") {
        return Err(format!("FreeHand's local service did not stay on this machine: {url}"));
    }
    if !url.contains("token=") {
        return Err(format!(
            "FreeHand's local service printed an address without a sign-in token: {url}"
        ));
    }
    Ok(url.to_string())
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
                if let Some(window) = app.get_webview_window("main") {
                    if let Ok(parsed) = url.parse() {
                        let _ = window.navigate(parsed);
                    }
                }
                eprintln!("[watchdog] service replaced: {url}");
                shell_log(&format!("watchdog: navigated to the replacement service {url}"));
                continue;
            }
            // The restart itself failed: ask instead of looping silently (`12-manual-walkthrough.md`'s recovery step).
            eprintln!("[watchdog] restart failed: {reply}");
            shell_log(&format!("watchdog: restart failed: {reply}"));
            let detail = format!(
                "FreeHand's background service stopped and could not be restarted.\n\nShell log: {}",
                service_home().join("shell.log").display()
            );
            ask_to_recover(app.clone(), &detail);
            break;
        }
    });
}

/// The recovery prompt after a failed restart: **Retry** runs the start path again (and re-arms the watchdog), **Quit**
/// exits. Unlike the silent restart this keeps a broken install from thrashing forever without saying anything.
fn ask_to_recover(app: AppHandle, detail: &str) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    let app_for_answer = app.clone();
    app.dialog()
        .message(detail)
        .title("FreeHand could not start")
        .buttons(MessageDialogButtons::OkCancelCustom("Retry".into(), "Quit".into()))
        .show(move |retry| {
            if !retry {
                app_for_answer.exit(0);
                return;
            }
            let reply = restart_blocking();
            if let Some(url) = reply["url"].as_str() {
                if let Some(window) = app_for_answer.get_webview_window("main") {
                    if let Ok(parsed) = url.parse() {
                        let _ = window.navigate(parsed);
                    }
                }
                shell_log(&format!("recovery: retry started the service at {url}"));
            } else {
                shell_log(&format!("recovery: retry failed: {reply}"));
            }
            spawn_watchdog(app_for_answer.clone());
        });
}

fn read_state() -> Value {
    std::fs::read(state_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({}))
}

fn write_state(value: &Value) {
    let path = state_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(raw) = serde_json::to_vec_pretty(value) {
        let _ = std::fs::write(path, raw);
    }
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
    let mut state = read_state();
    state["shortcuts"] = keys;
    write_state(&state);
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
    let mut state = read_state();
    if state.get("lang").and_then(Value::as_str) != Some(lang) {
        state["lang"] = Value::String(lang.to_string());
        write_state(&state);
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

/// Whether the main window may navigate to `target`.
///
/// The capability file grants the IPC bridge to `http://127.0.0.1:*`, i.e. to any loopback port. That is wider than
/// this app needs: the page the shell loads is the local service's, nothing else on loopback should inherit the
/// bridge. The guard holds the window to the service's own origin (and the blank document the webview starts from);
/// any other main-frame navigation (a redirect, a stray link) is cancelled before the page can load, so no other
/// local page ever runs inside the webview that has the capability. Sub-frames (the HTML preview iframe on its own
/// random port) are not main-frame navigations and are not seen here.
fn navigation_allowed(target: &tauri::Url, service_port: u16) -> bool {
    if target.as_str() == "about:blank" {
        return true;
    }
    target.scheme() == "http"
        && matches!(target.host_str(), Some("127.0.0.1") | Some("localhost"))
        && target.port() == Some(service_port)
}

/// `127.0.0.1:<port>/?token=…` → (port, token).
fn split_service_url(url: &str) -> Option<(u16, String)> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    let (port, tail) = rest.split_once('/')?;
    let token = tail.split("token=").nth(1)?.split('&').next()?.to_string();
    Some((port.parse().ok()?, token))
}

async fn restart_service_impl() -> Value {
    // The stop waits for the old service to disappear; run it off the IPC thread so the page never freezes.
    tauri::async_runtime::spawn_blocking(restart_blocking)
        .await
        .unwrap_or_else(|_| json!({"ok": false, "error": "the restart task panicked"}))
}

fn restart_blocking() -> Value {
    // The service is stopped through its own endpoint: `freehand web --stop` does not exist (the CLI only has
    // `--background` and `--daemon`), which is why the first version of this command never changed the pid.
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

/// The GitHub project whose latest release "Check for Updates" reads by default.
const GITHUB_REPO: &str = "YoungWa1/FreeHand-rs";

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

/// Translate a GitHub release object into this shell's feed shape.
///
/// `version` comes from `tag_name` with the leading `v` removed; `url` and `sha256` from the asset for this platform
/// (Windows: the `*setup.exe`, else any `.exe`; elsewhere `.dmg`/`.pkg`/`.deb`/`.AppImage`), using the asset's own
/// `digest` (`sha256:<hex>`) when GitHub reports one; `notes` is the release body.
fn feed_from_github_release(release: &Value) -> Option<Value> {
    let tag = release.get("tag_name").and_then(Value::as_str)?;
    let version = tag.trim_start_matches('v');
    if version.is_empty() {
        return None;
    }
    let assets = release
        .get("assets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let name = |asset: &&Value| {
        asset
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let wanted: &[&str] = if cfg!(windows) {
        &[".exe"]
    } else if cfg!(target_os = "macos") {
        &[".dmg", ".pkg"]
    } else {
        &[".appimage", ".deb"]
    };
    let matches_platform = |asset: &&Value| {
        let lower = name(asset);
        wanted.iter().any(|suffix| lower.ends_with(suffix))
    };
    let asset = assets
        .iter()
        .find(|asset| matches_platform(asset) && name(asset).contains("setup"))
        .or_else(|| assets.iter().find(matches_platform))
        .or_else(|| assets.first());
    let url = asset
        .and_then(|asset| asset.get("browser_download_url"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let sha256 = asset
        .and_then(|asset| asset.get("digest"))
        .and_then(Value::as_str)
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .unwrap_or_default();
    let notes = release.get("body").and_then(Value::as_str).unwrap_or_default();
    Some(json!({
        "version": version,
        "url": url,
        "notes": notes,
        "sha256": sha256,
        "source": "github",
    }))
}

/// `curl` is bundled with Windows 10+; the PowerShell fallback covers a host that removed it.
fn fetch_text(url: &str) -> Option<String> {
    let output = quiet_command("curl")
        .args([
            "-L",
            "--fail",
            "--silent",
            "--show-error",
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

/// Compare dotted versions numerically; a missing segment is `0`, so `0.1.4` == `0.1.4.0`.
fn version_newer(candidate: &str, current: &str) -> bool {
    let parse = |text: &str| -> Vec<u64> {
        text.split('.')
            .map(|part| part.trim().parse::<u64>().unwrap_or(0))
            .collect()
    };
    let mut left = parse(candidate);
    let mut right = parse(current);
    let width = left.len().max(right.len());
    left.resize(width, 0);
    right.resize(width, 0);
    left > right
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
        format!("FreeHand {latest} is available.")
    } else {
        "You are on the latest version.".to_string()
    };
    let sha256 = feed
        .as_ref()
        .and_then(|feed| feed.get("sha256").and_then(Value::as_str))
        .unwrap_or_default()
        .to_string();
    json!({
        "available": available,
        "version": current,
        "latest": latest,
        "url": url,
        "notes": notes,
        "sha256": sha256,
        "message": message
    })
}

/// The menu's "Check for Updates": the same answer the page gets, without a `#[tauri::command]` name clash.
pub(crate) fn check_updates_for_menu() -> Value {
    check_updates_impl()
}

/// Extensions the shell will hand to the OS as an installer.
const INSTALLER_EXTENSIONS: [&str; 6] = ["exe", "msi", "dmg", "pkg", "deb", "appimage"];

/// Whether a local path is an installer the shell may run: an existing installer file inside FreeHand's own home or
/// the temporary directory. The page supplies the path, so without this check any executable on the machine could be
/// started through `install_update`.
fn installer_path_allowed(path: &Path) -> bool {
    let Ok(resolved) = path.canonicalize() else {
        return false;
    };
    if !resolved.is_file() {
        return false;
    }
    let extension = resolved
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !INSTALLER_EXTENSIONS.contains(&extension.as_str()) {
        return false;
    }
    let inside = |root: PathBuf| {
        root.canonicalize()
            .map(|root| resolved.starts_with(root))
            .unwrap_or(false)
    };
    inside(std::env::temp_dir()) || inside(service_home())
}

/// Whether `url` is a download asset of this project's own GitHub releases.
fn is_release_asset_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix(&format!("https://github.com/{GITHUB_REPO}/releases/download/")) else {
        return false;
    };
    !rest.is_empty() && !rest.split('/').any(|segment| segment.is_empty() || segment == "..")
}

/// Download (or open) the new installer and hand over to it.
///
/// A download is allowed without `FREEHAND_ALLOW_UNSIGNED_UPDATE` only when it is one of this project's own GitHub
/// release assets, and then the bytes must match the `sha256` the latest-release API reports for that asset (the
/// digest GitHub computes on upload). Feeds without a digest still need the explicit environment switch. Local
/// installers are checked by [`installer_path_allowed`].
pub(crate) fn install_update_impl(url: String) -> Value {
    let explicit = std::env::var_os("FREEHAND_ALLOW_UNSIGNED_UPDATE").is_some();
    let remote = url.starts_with("http://") || url.starts_with("https://");
    if !explicit && remote && !is_release_asset_url(&url) {
        return json!({
            "ok": false,
            "error": "Automatic installation is disabled: this build has no update signature. Download the installer from the release page and run it yourself."
        });
    }
    let installer = if url.starts_with("http://") || url.starts_with("https://") {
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
        let status = quiet_command("curl")
            .args(["-L", "--fail", "--silent", "--show-error", "-o"])
            .arg(&path)
            .arg(&url)
            .status();
        match status {
            Ok(status) if status.success() => path,
            _ => return json!({"ok": false, "error": "the installer could not be downloaded"}),
        }
    } else {
        let path = std::path::PathBuf::from(&url);
        if !installer_path_allowed(&path) {
            return json!({
                "ok": false,
                "error": "A local installer must be a .exe/.msi/.dmg/.pkg/.deb/.AppImage file inside the FreeHand home or the temporary directory."
            });
        }
        path
    };
    if remote {
        // A trusted release asset carries a digest from the releases API; verify the downloaded bytes before running
        // them. An explicit override without a digest keeps the old "run what you downloaded" behaviour.
        let same_url = |feed: &Value| feed.get("url").and_then(Value::as_str) == Some(url.as_str());
        let feed = remembered_feed()
            .filter(same_url)
            .or_else(|| update_feed().filter(same_url));
        let expected = feed
            .and_then(|feed| feed.get("sha256").and_then(Value::as_str).map(str::to_string))
            .filter(|digest| !digest.is_empty());
        match expected {
            Some(digest) => match std::fs::read(&installer) {
                Ok(bytes) if freehand_core::hash::sha256_hex(&bytes).eq_ignore_ascii_case(&digest) => {}
                _ => {
                    let _ = std::fs::remove_file(&installer);
                    return json!({
                        "ok": false,
                        "error": "The downloaded installer does not match the release's SHA-256; it was discarded and not run."
                    });
                }
            },
            None if !explicit => {
                let _ = std::fs::remove_file(&installer);
                return json!({"ok": false, "error": "The release has no SHA-256 digest to verify; set FREEHAND_ALLOW_UNSIGNED_UPDATE=1 to install anyway."});
            }
            None => {}
        }
    }
    match quiet_command(&installer).spawn() {
        Ok(_) => {
            // The installer replaces this binary; leaving now lets it write the file.
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                std::process::exit(0);
            });
            json!({"ok": true})
        }
        Err(error) => json!({"ok": false, "error": format!("the installer could not start: {error}")}),
    }
}

fn save_ui_state_impl(changes: Value) -> Value {
    // Re-read before merging: `set_shortcuts` and `remember_folder` write the same file, and a snapshot taken at
    // startup would silently undo them.
    let mut ui = read_state();
    merge(&mut ui, &changes);
    write_state(&ui);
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
    let mut state = read_state();
    state["folder"] = folder.map(Value::String).unwrap_or(Value::Null);
    write_state(&state);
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

fn refused_json() -> Value {
    json!({"ok": false, "error": "This request did not come from the FreeHand page."})
}

/// Wrap an inner command with the caller check, so the page-facing name is always guarded.
macro_rules! guarded_command {
    ($name:ident($($arg:ident : $ty:ty),*) -> $ret:ty, $refuse:expr, $inner:ident) => {
        #[tauri::command]
        fn $name(window: tauri::WebviewWindow, $($arg: $ty),*) -> $ret {
            if !trusted_caller(&window) {
                return $refuse;
            }
            $inner($($arg),*)
        }
    };
    (async $name:ident($($arg:ident : $ty:ty),*) -> $ret:ty, $refuse:expr, $inner:ident) => {
        #[tauri::command]
        async fn $name(window: tauri::WebviewWindow, $($arg: $ty),*) -> $ret {
            // Drop the window handle before awaiting so the future stays `Send`.
            let trusted = trusted_caller(&window);
            drop(window);
            if !trusted {
                return $refuse;
            }
            $inner($($arg),*).await
        }
    };
    (unit $name:ident($($arg:ident : $ty:ty),*), $inner:ident) => {
        #[tauri::command]
        fn $name(window: tauri::WebviewWindow, $($arg: $ty),*) {
            if !trusted_caller(&window) {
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
guarded_command!(check_updates() -> Value, refused_json(), check_updates_impl);
guarded_command!(
    install_update(url: String) -> Value,
    refused_json(),
    install_update_impl
);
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
guarded_command!(unit focus(app: AppHandle), focus_impl);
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
  const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);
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
    onCommand: (listener) => window.__TAURI__.event.listen("command", (e) => listener(e.payload.name, e.payload.value)),
    // Internal: the drag shim records each synthesized File's on-disk path here.
    __setPath: (file, path) => paths.set(file, path)
  }};
}})();

// The page's interface language lives in the DOM (`documentElement.lang`, set by web/i18n.js). A native menu
// cannot read it, so the shim reports the value and every change.
//
// The report must wait for `window.__TAURI__`: an initialization script runs before Tauri's own IPC globals are
// installed, so reporting here immediately would throw and be swallowed, leaving the menu English while the page
// is Chinese.
(() => {{
  const report = () => {{
    try {{
      const raw = (document.documentElement && document.documentElement.lang) || navigator.language || "en";
      window.__TAURI__.core.invoke("set_language", {{ lang: String(raw) }}).catch(() => {{}});
    }} catch (e) {{ /* reported again on the next mutation */ }}
  }};
  const start = () => {{
    if (!window.__TAURI__ || !window.__TAURI__.core) {{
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
                        .title("FreeHand could not start")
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
                .title("FreeHand")
                .inner_size(1280.0, 860.0)
                .data_directory(service_home().join(".webview-data"))
                .initialization_script(&shim)
                .on_navigation(move |target| {
                    let allowed = navigation_allowed(target, service_port);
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
    fn navigation_is_limited_to_the_service_origin() {
        let uri = |text: &str| tauri::Url::parse(text).expect("url");
        assert!(navigation_allowed(&uri("http://127.0.0.1:4321/?token=x"), 4321));
        assert!(navigation_allowed(&uri("http://127.0.0.1:4321/api/state"), 4321));
        assert!(navigation_allowed(&uri("http://localhost:4321/"), 4321));
        assert!(navigation_allowed(&uri("about:blank"), 4321));
        assert!(!navigation_allowed(&uri("http://127.0.0.1:9999/"), 4321));
        assert!(!navigation_allowed(&uri("http://localhost:9999/"), 4321));
        assert!(!navigation_allowed(&uri("https://example.com/"), 4321));
        assert!(!navigation_allowed(&uri("https://127.0.0.1:4321/"), 4321));
    }

    #[test]
    fn a_loopback_address_with_a_token_is_accepted() {
        let url = service_url_from_line(r#"{"url":"http://127.0.0.1:5678/?token=abc"}"#).unwrap();
        assert_eq!(url, "http://127.0.0.1:5678/?token=abc");
    }

    #[test]
    fn a_foreign_host_is_refused() {
        let error = service_url_from_line(r#"{"url":"http://example.com:5678/?token=abc"}"#).unwrap_err();
        assert!(error.contains("did not stay on this machine"), "{error}");
    }

    #[test]
    fn an_address_without_a_token_is_refused() {
        let error = service_url_from_line(r#"{"url":"http://127.0.0.1:5678/"}"#).unwrap_err();
        assert!(error.contains("without a sign-in token"), "{error}");
    }

    #[test]
    fn an_empty_or_unreadable_line_is_a_sentence_not_a_url() {
        assert!(service_url_from_line("").unwrap_err().contains("printed no address"));
        let error = service_url_from_line("not json").unwrap_err();
        assert!(error.contains("unreadable address"), "{error}");
    }

    #[test]
    fn split_service_url_reads_the_port_and_token() {
        assert_eq!(
            split_service_url("http://127.0.0.1:4321/?token=deadbeef"),
            Some((4321, "deadbeef".to_string()))
        );
        assert_eq!(split_service_url("http://127.0.0.1:4321/"), None);
        assert_eq!(split_service_url("https://127.0.0.1:4321/?token=x"), None);
    }

    #[test]
    fn a_local_installer_must_live_in_an_allowed_folder_and_have_an_installer_extension() {
        let dir = std::env::temp_dir().join(format!("freehand-installer-policy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let installer = dir.join("FreeHand-setup.exe");
        let script = dir.join("payload.txt");
        std::fs::write(&installer, b"stub").unwrap();
        std::fs::write(&script, b"stub").unwrap();
        assert!(
            installer_path_allowed(&installer),
            "an .exe inside the temp folder is allowed"
        );
        assert!(!installer_path_allowed(&script), "a non-installer extension is refused");
        assert!(
            !installer_path_allowed(&dir.join("missing.exe")),
            "a path that does not exist is refused"
        );
        assert!(
            !installer_path_allowed(Path::new("/etc/passwd")),
            "a file outside the allowed folders is refused"
        );
        let _ = std::fs::remove_dir_all(&dir);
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
            assert!(
                registered.iter().any(|command| command == name),
                "the shim invokes `{name}` but the shell registers {registered:?}"
            );
        }
    }

    #[test]
    fn a_github_release_becomes_the_feed_shape_with_its_asset_digest() {
        let release = json!({
            "tag_name": "v0.9.1",
            "body": "Notes here.",
            "assets": [
                {"name": "freehand-rs-src-0.9.1.zip", "browser_download_url": "https://example.test/src.zip", "digest": "sha256:aaaa"},
                {"name": "FreeHand_0.9.1_x64-setup.exe", "browser_download_url": "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.9.1/FreeHand_0.9.1_x64-setup.exe", "digest": "sha256:0123456789abcdef"}
            ]
        });
        let feed = feed_from_github_release(&release).expect("a tag and assets are enough");
        assert_eq!(feed["version"], "0.9.1");
        assert_eq!(feed["notes"], "Notes here.");
        assert_eq!(feed["sha256"], "0123456789abcdef");
        if cfg!(windows) {
            assert!(feed["url"].as_str().unwrap().ends_with("FreeHand_0.9.1_x64-setup.exe"));
        }
        assert!(
            feed_from_github_release(&json!({"assets": []})).is_none(),
            "no tag_name is no update"
        );
    }

    #[test]
    fn only_this_projects_release_assets_skip_the_unsigned_update_switch() {
        assert!(is_release_asset_url(
            "https://github.com/YoungWa1/FreeHand-rs/releases/download/v0.1.5.22/FreeHand_0.1.5.22_x64-setup.exe"
        ));
        assert!(!is_release_asset_url(
            "https://github.com/YoungWa1/FreeHand-rs/releases/download/../other/file.exe"
        ));
        assert!(!is_release_asset_url(
            "https://github.com/someone/FreeHand-rs/releases/download/v1/x.exe"
        ));
        assert!(!is_release_asset_url(
            "http://github.com/YoungWa1/FreeHand-rs/releases/download/v1/x.exe"
        ));
        assert!(!is_release_asset_url("https://example.test/FreeHand-setup.exe"));
    }
}

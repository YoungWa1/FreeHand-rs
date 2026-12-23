//! Application menu, accelerators and window-state persistence.
//!
//! Owned by the menu workstream. `main.rs` calls `setup` once during app setup, after the main window exists,
//! so everything here is *app state* rather than window construction.
//!
//! Three channels meet in this file:
//!   * menu items → page: `app.emit("command", {"name", "value"})`, which the page consumes via
//!     `freehandDesktop.onCommand(name, value)` (the shim listens for the `command` event);
//!   * page → menu: `setShortcuts(keys)` stores `{"<name>": "<accelerator>"}` under `shortcuts` in
//!     `$FREEHAND_HOME/desktop-state.json`; Tauri cannot mutate one accelerator in place, so the whole menu is
//!     rebuilt whenever that object changes (polled here, because `set_shortcuts` lives in `main.rs`);
//!   * window geometry: restored from, and saved to, the same file's `window` object.
//!
//! Accelerator syntax is muda's: `Ctrl+Shift+P`, `CmdOrCtrl+N`, `Alt+1`. The page may send Electron's `Mod+`
//! prefix, which is normalised to `CmdOrCtrl+`.

use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::menu::{Menu, MenuBuilder, MenuItem, SubmenuBuilder};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Position, Size, WebviewWindow, WindowEvent, Wry,
};

/// Shortcut names the page is allowed to rebind (the upstream whitelist, `main.js:457-468`).
const SHORTCUT_NAMES: [&str; 10] = [
    "new", "settings", "switcher", "sidebar", "files", "git", "terminal", "tasks", "health", "panel",
];

/// How often the state file is re-read looking for a `setShortcuts` result.
const SHORTCUT_POLL: Duration = Duration::from_millis(700);

/// Geometry writes are throttled while the user drags the window.
const GEOMETRY_THROTTLE_MS: u64 = 1000;

static LAST_GEOMETRY_SAVE: AtomicU64 = AtomicU64::new(0);

type Accels = Vec<(&'static str, Option<String>)>;

/// Build the menu, restore the saved window state, and start watching for shortcut changes.
pub fn setup(app: &AppHandle) {
    restore_window(app);
    watch_window(app.clone());

    let keys = resolve(&shortcuts_in_state());
    if let Err(e) = rebuild(app, &keys) {
        eprintln!("[menu] could not build the application menu: {e}");
    }
    install_menu_events(app);
    watch_shortcuts(app.clone(), keys);
}

/// Rebuild the application menu from the shortcuts currently stored on disk.
///
/// Public so a future `set_shortcuts` in `main.rs` can apply a rebind immediately instead of waiting for the
/// poll below.
pub fn rebuild(app: &AppHandle, keys: &Accels) -> tauri::Result<()> {
    let menu = build(app, keys)?;
    app.set_menu(menu)?;
    Ok(())
}

/// Rebuild after the page reported a different interface language.
///
/// The page owns the choice (`freehand.appearance.language` in localStorage) and signals it through
/// `document.documentElement.lang`; the injected shim reports changes here, because a native menu cannot read the DOM.
pub fn relabel(app: &AppHandle) {
    let keys = resolve(&shortcuts_in_state());
    if let Err(e) = rebuild(app, &keys) {
        eprintln!("[menu] could not relabel the menu: {e}");
    }
}

/// The interface language the page last reported: `zh` or `en`.
fn ui_lang() -> String {
    crate::read_state()
        .get("lang")
        .and_then(Value::as_str)
        .unwrap_or("en")
        .to_string()
}

/// Pick the label for the interface language. Only the shell's own chrome is translated: the page translates
/// itself, and anything the model or a provider produced stays as it came.
fn tr(lang: &str, en: &'static str, zh: &'static str) -> &'static str {
    if lang == "zh" {
        zh
    } else {
        en
    }
}

// ---- shortcuts ------------------------------------------------------------------------------------------------ //

fn shortcuts_in_state() -> Value {
    crate::read_state()
        .get("shortcuts")
        .cloned()
        .unwrap_or_else(|| json!({}))
}

/// Default accelerators, matching the upstream menu where the name is in the whitelist.
fn default_accel(name: &str) -> Option<&'static str> {
    match name {
        "new" => Some("CmdOrCtrl+N"),
        "settings" => Some("CmdOrCtrl+,"),
        "switcher" => Some("CmdOrCtrl+K"),
        "sidebar" => Some("CmdOrCtrl+B"),
        "files" => Some("Alt+1"),
        "git" => Some("Alt+2"),
        "terminal" => Some("Alt+3"),
        "tasks" => Some("Alt+4"),
        "health" => Some("Alt+5"),
        // `panel` has no upstream default: the page may bind it, otherwise it stays unbound.
        _ => None,
    }
}

/// Turn the stored `{name: accelerator}` object into one accelerator per known shortcut name.
///
/// Anything that fails validation (unknown modifier, no `+`, blacklisted key, duplicate) falls back to the
/// default, so a bad object can never leave the menu without a working shortcut set.
fn resolve(shortcuts: &Value) -> Accels {
    let mut used: HashSet<String> = HashSet::new();
    let mut out: Accels = Vec::with_capacity(SHORTCUT_NAMES.len());
    for name in SHORTCUT_NAMES {
        let mut accel = shortcuts.get(name).and_then(Value::as_str).and_then(normalize);
        // Accelerators must be globally unique; a clash falls back to the item's default rather than
        // silently unbinding it (`set_shortcuts` is supposed to reject duplicates upstream).
        if accel.as_ref().is_some_and(|a| used.contains(&a.to_ascii_lowercase())) {
            accel = None;
        }
        if accel.is_none() {
            accel = default_accel(name)
                .map(str::to_string)
                .filter(|d| !used.contains(&d.to_ascii_lowercase()));
        }
        if let Some(a) = accel.as_ref() {
            used.insert(a.to_ascii_lowercase());
        }
        out.push((name, accel));
    }
    out
}

/// Normalise one accelerator into muda's dialect, or `None` if it is not usable.
fn normalize(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw.split('+').map(str::trim).collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    let (mods, key) = parts.split_at(parts.len() - 1);
    let mut out: Vec<String> = Vec::new();
    for m in mods {
        // muda accepts Control/Command/Super spellings; we emit its canonical ones.
        out.push(
            match m.to_ascii_lowercase().as_str() {
                "mod" | "commandorcontrol" | "commandorctrl" | "cmdorctrl" | "cmdorcontrol" => "CmdOrCtrl",
                "ctrl" | "control" => "Ctrl",
                "alt" | "option" => "Alt",
                "shift" => "Shift",
                "cmd" | "command" | "super" | "meta" => "Super",
                _ => return None,
            }
            .to_string(),
        );
    }
    let key = key[0];
    let is_single = key.chars().count() == 1;
    let is_function =
        key.len() > 1 && (key.starts_with('F') || key.starts_with('f')) && key[1..].chars().all(|c| c.is_ascii_digit());
    let is_named = [
        "Space",
        "Tab",
        "Enter",
        "Escape",
        "Backspace",
        "Delete",
        "Home",
        "End",
        "PageUp",
        "PageDown",
        "Up",
        "Down",
        "Left",
        "Right",
    ]
    .iter()
    .any(|n| n.eq_ignore_ascii_case(key));
    if !is_single && !is_function && !is_named {
        return None;
    }
    // Keys the system or the webview already owns cannot be rebound (upstream blacklist).
    let blacklisted = ["Q", "W", "R", "L", "T", "C", "V", "X", "Z", "A"];
    let command_mod = out.iter().any(|m| m == "CmdOrCtrl" || m == "Super");
    if command_mod && is_single && blacklisted.iter().any(|b| b.eq_ignore_ascii_case(key)) {
        return None;
    }
    out.push(key.to_string());
    Some(out.join("+"))
}

/// Poll the state file because `set_shortcuts` (in `main.rs`) only records the keys; it does not notify us.
fn watch_shortcuts(app: AppHandle, mut applied: Accels) {
    std::thread::spawn(move || loop {
        std::thread::sleep(SHORTCUT_POLL);
        let next = resolve(&shortcuts_in_state());
        if next == applied {
            continue;
        }
        let target = next.clone();
        let handle = app.clone();
        // Menu construction must touch the main thread; dispatch and keep going.
        if app
            .run_on_main_thread(move || {
                if let Err(e) = rebuild(&handle, &target) {
                    eprintln!("[menu] could not rebuild accelerators: {e}");
                } else {
                    // A menu rebuild takes focus from the page; seeing this line repeatedly explains a window that
                    // looks like it is blinking, so the count matters as much as the fact.
                    crate::shell_log("menu rebuilt (accelerators changed)");
                }
            })
            .is_ok()
        {
            applied = next;
        }
    });
}

// ---- menu ----------------------------------------------------------------------------------------------------- //

fn accel<'a>(keys: &'a Accels, name: &str) -> Option<&'a str> {
    keys.iter().find(|(n, _)| *n == name).and_then(|(_, a)| a.as_deref())
}

fn command_item(app: &AppHandle, id: &str, label: &str, name: &str, keys: &Accels) -> tauri::Result<MenuItem<Wry>> {
    MenuItem::with_id(app, id, label, true, accel(keys, name).map(str::to_string))
}

fn fixed_item(app: &AppHandle, id: &str, label: &str, accelerator: &str) -> tauri::Result<MenuItem<Wry>> {
    MenuItem::with_id(app, id, label, true, Some(accelerator))
}

fn build(app: &AppHandle, keys: &Accels) -> tauri::Result<Menu<Wry>> {
    let lang = ui_lang();
    let file = SubmenuBuilder::new(app, tr(&lang, "File", "文件"))
        .item(&command_item(
            app,
            "new",
            tr(&lang, "New Session", "新建会话"),
            "new",
            keys,
        )?)
        .item(&fixed_item(
            app,
            "open-folder",
            tr(&lang, "Open Folder…", "打开文件夹…"),
            "CmdOrCtrl+O",
        )?)
        .item(&command_item(
            app,
            "settings",
            tr(&lang, "Settings…", "设置…"),
            "settings",
            keys,
        )?)
        .separator()
        .quit()
        .build()?;

    // Native clipboard/undo roles: they act on the focused webview, so they never round-trip through the page.
    let edit = SubmenuBuilder::new(app, tr(&lang, "Edit", "编辑"))
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .separator()
        .item(&fixed_item(
            app,
            "findtext",
            tr(&lang, "Find…", "查找…"),
            "CmdOrCtrl+F",
        )?)
        .item(&fixed_item(
            app,
            "findnext",
            tr(&lang, "Find Next", "查找下一个"),
            "F3",
        )?)
        .item(&fixed_item(
            app,
            "findprev",
            tr(&lang, "Find Previous", "查找上一个"),
            "Shift+F3",
        )?)
        .item(&fixed_item(
            app,
            "find",
            tr(&lang, "Go to Anything…", "跳转到…"),
            "CmdOrCtrl+K",
        )?)
        .build()?;

    let view = SubmenuBuilder::new(app, tr(&lang, "View", "视图"))
        .item(&fixed_item(
            app,
            "reload",
            tr(&lang, "Reload", "重新加载"),
            "CmdOrCtrl+R",
        )?)
        .item(&fixed_item(
            app,
            "devtools",
            tr(&lang, "Toggle DevTools", "开发者工具"),
            "CmdOrCtrl+Shift+I",
        )?)
        .separator()
        .item(&command_item(
            app,
            "sidebar",
            tr(&lang, "Toggle Sidebar", "切换侧栏"),
            "sidebar",
            keys,
        )?)
        .separator()
        .item(&command_item(
            app,
            "wb-files",
            tr(&lang, "Files", "文件面板"),
            "files",
            keys,
        )?)
        .item(&command_item(app, "wb-git", tr(&lang, "Git", "Git 面板"), "git", keys)?)
        .item(&command_item(
            app,
            "wb-terminal",
            tr(&lang, "Terminal", "终端"),
            "terminal",
            keys,
        )?)
        .item(&command_item(
            app,
            "wb-tasks",
            tr(&lang, "Inbox", "收件箱"),
            "tasks",
            keys,
        )?)
        .item(&command_item(
            app,
            "wb-health",
            tr(&lang, "Service Health", "服务状态"),
            "health",
            keys,
        )?)
        .build()?;

    let window = SubmenuBuilder::new(app, tr(&lang, "Window", "窗口"))
        .item(&fixed_item(
            app,
            "win-minimize",
            tr(&lang, "Minimize", "最小化"),
            "CmdOrCtrl+M",
        )?)
        .item(&fixed_item(
            app,
            "win-fullscreen",
            tr(&lang, "Full Screen", "全屏"),
            "F11",
        )?)
        .separator()
        .item(&fixed_item(
            app,
            "win-close",
            tr(&lang, "Close Window", "关闭窗口"),
            "CmdOrCtrl+W",
        )?)
        .build()?;

    let help = SubmenuBuilder::new(app, tr(&lang, "Help", "帮助"))
        .item(&MenuItem::with_id(
            app,
            "about",
            tr(&lang, "About FreeHand", "关于 FreeHand"),
            true,
            None::<&str>,
        )?)
        .item(&MenuItem::with_id(
            app,
            "check-updates",
            tr(&lang, "Check for Updates…", "检查更新…"),
            true,
            None::<&str>,
        )?)
        .build()?;

    MenuBuilder::new(app)
        .item(&file)
        .item(&edit)
        .item(&view)
        .item(&window)
        .item(&help)
        .build()
}

fn emit(app: &AppHandle, name: &str, value: Value) {
    if let Err(e) = app.emit("command", json!({ "name": name, "value": value })) {
        eprintln!("[menu] could not emit command `{name}`: {e}");
    }
}

/// Menu activation → `command` event. Predefined items (quit, undo, copy, …) are handled by the platform.
fn install_menu_events(app: &AppHandle) {
    app.on_menu_event(|app, event| {
        let window = || app.get_webview_window("main");
        match event.id().0.as_str() {
            "new" => emit(app, "new", Value::Null),
            "settings" => emit(app, "settings", Value::Null),
            "findtext" | "findnext" | "findprev" | "find" => emit(app, event.id().0.as_str(), Value::Null),
            "open-folder" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(path) = crate::pick_folder_for_menu(app.clone()).await {
                        emit(&app, "folder", json!(path));
                    }
                });
            }
            "win-minimize" => {
                if let Some(w) = window() {
                    let _ = w.minimize();
                }
            }
            "win-fullscreen" => {
                if let Some(w) = window() {
                    let full = w.is_fullscreen().unwrap_or(false);
                    let _ = w.set_fullscreen(!full);
                }
            }
            "win-close" => {
                if let Some(w) = window() {
                    let _ = w.close();
                }
            }
            "check-updates" => {
                // The network check runs off the UI thread (X F2): an offline or slow GitHub used to freeze the window.
                let app = app.clone();
                std::thread::spawn(move || {
                use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
                let lang = ui_lang();
                let zh = lang == "zh";
                let title = tr(&lang, "Check for Updates", "检查更新");
                let result = crate::check_updates_for_menu();
                let message = result
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or(if zh { "无法检查更新。" } else { "Could not check for updates." })
                    .to_string();
                let available = result.get("available").and_then(Value::as_bool).unwrap_or(false);
                let url = result.get("url").and_then(Value::as_str).unwrap_or_default().to_string();
                let latest = result.get("latest").and_then(Value::as_str).unwrap_or_default().to_string();
                if available && !url.is_empty() {
                    // The update is a release asset: `install_update_impl` verifies its SHA-256 (the signed manifest
                    // when present, else the release feed's digest) before running it (docs/26 §5).
                    let handle = app.clone();
                    app.dialog()
                        .message(if zh {
                            format!("{message}\n\n现在安装 {latest} 吗？下载后会先按发布页的 SHA-256 校验，再运行安装器。")
                        } else {
                            format!("{message}\n\nInstall {latest} now? The download is verified against the release's SHA-256 before it runs.")
                        })
                        .title(title)
                        .kind(MessageDialogKind::Info)
                        .buttons(MessageDialogButtons::OkCancelCustom(
                            tr(&lang, "Install update", "安装更新").to_string(),
                            tr(&lang, "Later", "稍后").to_string(),
                        ))
                        .show(move |accepted| {
                            if !accepted {
                                return;
                            }
                            let handle = handle.clone();
                            std::thread::spawn(move || {
                                let outcome = crate::install_update_impl(url.clone());
                                if outcome.get("ok").and_then(Value::as_bool) != Some(true) {
                                    let error = outcome
                                        .get("error")
                                        .and_then(Value::as_str)
                                        .unwrap_or(if zh { "无法安装该更新。" } else { "The update could not be installed." })
                                        .to_string();
                                    handle
                                        .dialog()
                                        .message(error)
                                        .title(title)
                                        .kind(MessageDialogKind::Error)
                                        .show(|_| {});
                                }
                            });
                        });
                } else {
                    app.dialog().message(message).title(title).show(|_| {});
                }
                });
            }
            "about" => emit(app, "about", Value::Null),
            "sidebar" => emit(app, "sidebar", Value::Null),
            "wb-files" => emit(app, "workbench", json!("files")),
            "wb-git" => emit(app, "workbench", json!("git")),
            "wb-terminal" => emit(app, "workbench", json!("terminal")),
            "wb-tasks" => emit(app, "workbench", json!("tasks")),
            "wb-health" => emit(app, "workbench", json!("health")),
            "reload" => {
                if let Some(w) = window() {
                    let _ = w.eval("window.location.reload()");
                }
                emit(app, "reload", Value::Null);
            }
            "devtools" => {
                #[cfg(debug_assertions)]
                if let Some(w) = window() {
                    w.open_devtools();
                }
                emit(app, "devtools", Value::Null);
            }
            _ => {}
        }
    });
}

// ---- window state --------------------------------------------------------------------------------------------- //

fn num(map: &serde_json::Map<String, Value>, key: &str) -> Option<f64> {
    map.get(key).and_then(Value::as_f64)
}

/// Apply the saved geometry to the window `main.rs` already created.
fn restore_window(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let state = crate::read_state();
    let Some(saved) = state.get("window").and_then(Value::as_object) else {
        return;
    };

    if let (Some(width), Some(height)) = (num(saved, "width"), num(saved, "height")) {
        if width >= 200.0 && height >= 200.0 {
            let mut w = width as u32;
            let mut h = height as u32;
            // A saved size larger than the current monitor (monitor swapped, DPI change) would strand the window.
            if let Ok(Some(monitor)) = app.primary_monitor() {
                let frame = monitor.size();
                w = w.min(frame.width);
                h = h.min(frame.height);
            }
            let _ = win.set_size(Size::Physical(PhysicalSize::new(w, h)));
        }
    }

    if let (Some(x), Some(y)) = (num(saved, "x"), num(saved, "y")) {
        let (x, y) = (x as i32, y as i32);
        if on_a_monitor(app, x, y) {
            let _ = win.set_position(Position::Physical(PhysicalPosition::new(x, y)));
        }
    }

    if saved.get("maximized").and_then(Value::as_bool).unwrap_or(false) {
        let _ = win.maximize();
    }
}

/// Reject saved positions on a monitor that no longer exists.
fn on_a_monitor(app: &AppHandle, x: i32, y: i32) -> bool {
    let point = (x + 40, y + 40);
    app.available_monitors()
        .map(|monitors| {
            monitors.iter().any(|m| {
                let p = m.position();
                let s = m.size();
                point.0 >= p.x && point.1 >= p.y && point.0 < p.x + s.width as i32 && point.1 < p.y + s.height as i32
            })
        })
        .unwrap_or(true)
}

fn watch_window(app: AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let w = win.clone();
    win.on_window_event(move |event| match event {
        // Saved before the close goes through, so the geometry is still readable.
        WindowEvent::CloseRequested { .. } => save_window(&w),
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            let now = millis();
            if now.saturating_sub(LAST_GEOMETRY_SAVE.load(Ordering::Relaxed)) >= GEOMETRY_THROTTLE_MS {
                LAST_GEOMETRY_SAVE.store(now, Ordering::Relaxed);
                save_window(&w);
            }
        }
        _ => {}
    });
}

fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Persist `{x, y, width, height, maximized}` into `desktop-state.json:window`.
///
/// The file is shared with `main.rs` (`folder`, `shortcuts`, UI state), so the whole object is read back and
/// only the `window` key is replaced.
fn save_window(win: &WebviewWindow) {
    let maximized = win.is_maximized().unwrap_or(false);
    // A maximized window reports the maximized frame; keep the last normal geometry as the restore point.
    let geometry = if maximized {
        None
    } else {
        let position = win.outer_position().ok().map(|pos| (pos.x, pos.y));
        let size = win.inner_size().ok().map(|size| (size.width, size.height));
        Some((position, size))
    };
    // Same lock as every IPC state writer (X F3): the window geometry and the page's UI state no longer overwrite
    // each other with stale snapshots.
    crate::update_state(|state| {
        let mut next = state
            .get("window")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if let Some((position, size)) = geometry {
            if let Some((x, y)) = position {
                next.insert("x".into(), json!(x));
                next.insert("y".into(), json!(y));
            }
            if let Some((width, height)) = size {
                next.insert("width".into(), json!(width));
                next.insert("height".into(), json!(height));
            }
        }
        next.insert("maximized".into(), json!(maximized));
        state["window"] = Value::Object(next);
    });
}

// ---- tests ---------------------------------------------------------------------------------------------------- //

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn electron_mod_prefix_is_normalised() {
        // Electron writes `Mod`, muda does not know it.
        assert_eq!(normalize("Mod+N").as_deref(), Some("CmdOrCtrl+N"));
        assert_eq!(normalize("mod+,").as_deref(), Some("CmdOrCtrl+,"));
    }

    #[test]
    fn plain_accelerators_pass_through() {
        assert_eq!(normalize("Ctrl+Shift+P").as_deref(), Some("Ctrl+Shift+P"));
        assert_eq!(normalize("Alt+1").as_deref(), Some("Alt+1"));
        assert_eq!(normalize("Ctrl+F12").as_deref(), Some("Ctrl+F12"));
    }

    #[test]
    fn unusable_accelerators_are_rejected() {
        assert!(normalize("P").is_none()); // no modifier
        assert!(normalize("Hyper+P").is_none()); // unknown modifier
        assert!(normalize("Ctrl+Shift+").is_none()); // empty key
        assert!(normalize("Mod+Q").is_none()); // reserved by the system
        assert!(normalize("Mod+W").is_none());
    }

    #[test]
    fn empty_keys_fall_back_to_defaults() {
        let keys = resolve(&json!({}));
        assert_eq!(accel(&keys, "new"), Some("CmdOrCtrl+N"));
        assert_eq!(accel(&keys, "files"), Some("Alt+1"));
        assert_eq!(accel(&keys, "panel"), None); // no upstream default
    }

    #[test]
    fn page_keys_override_defaults_and_stay_unique() {
        let keys = resolve(&json!({ "new": "Ctrl+Shift+P", "settings": "Ctrl+Shift+P" }));
        assert_eq!(accel(&keys, "new"), Some("Ctrl+Shift+P"));
        // A duplicate cannot be bound twice; the later name keeps its default.
        assert_eq!(accel(&keys, "settings"), Some("CmdOrCtrl+,"));
    }

    #[test]
    fn invalid_values_do_not_disable_the_menu() {
        let keys = resolve(&json!({ "new": "Mod+Q", "sidebar": 42 }));
        assert_eq!(accel(&keys, "new"), Some("CmdOrCtrl+N"));
        assert_eq!(accel(&keys, "sidebar"), Some("CmdOrCtrl+B"));
    }
}

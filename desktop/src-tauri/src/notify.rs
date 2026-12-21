//! The notice window: the page asks the shell to raise a small, non-focusable card.
//!
//! Owned by the notifications workstream. `main.rs` calls `show` from the `notify` command.
//!
//! FreeHand draws its own notice instead of using the system's (`desktop/notice.js:1-4`): macOS gives an app without
//! an Apple team signature no notifications at all, and the system's banner is the system's look, not the app's.
//! What used to be an Electron `BrowserWindow` is now the second Tauri window: `decorations(false)`,
//! `always_on_top(true)`, never focused, whose page reads what to draw from its own query string
//! (`notice.html?title=…&body=…&id=…&ok=…&dark=…&lang=…`).
//!
//! Two facts worth keeping in mind while reading this file:
//!   * a window that cannot take focus does not come forward when it is clicked, so the page has to ask the shell to
//!     focus the main window (`R-P0-31`) — see the `notice` click handler in `notice.html`;
//!   * WKWebView has no `autoplayPolicy` equivalent, so the first chime after a cold start can be refused without a
//!     word (`R-P0-32`). That is why the sound is synthesized in the page's Web Audio context and why a refusal is
//!     swallowed there rather than reported here.

use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Listener, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

/// The card is 344 wide; the rest is room for its shadow, exactly as upstream sizes it (`notice.js:7-8`).
const WIDTH: f64 = 384.0;
const HEIGHT: f64 = 320.0;
/// From the work area's corner, as upstream (`notice.js:9`).
const GAP: f64 = 6.0;
/// A card lives 7s and takes ~0.4s to leave (`notice.html`); the window outlives it so the last frame is never cut
/// off mid-animation. The page asks for an earlier hide through `notice-empty`; this is only the backstop.
const LINGER_MS: u64 = 8500;
/// Ids are remembered so the same finished reply cannot raise the same card twice. A few hundred is plenty for one
/// run of the app; clearing rather than growing keeps a long-lived shell from leaking.
const SEEN_CAP: usize = 512;

static SEEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Bumped by every `show`; a pending hide only fires while its own generation is still the newest.
static GENERATION: AtomicU64 = AtomicU64::new(0);
static LISTENING: AtomicBool = AtomicBool::new(false);

/// Show (or replace) the notice window. Returns the payload the command replies with.
///
/// There is only ever one window labelled `notice`: a second call either re-feeds the living page (through
/// `__noticeShow`) or creates the window for the first time. Nothing stacks.
pub fn show(app: &AppHandle, title: &str, body: &str, id: &str, look: &Value) -> Value {
    let ok = look.get("ok").and_then(Value::as_bool).unwrap_or(true);
    let dark = look.get("dark").and_then(Value::as_bool).unwrap_or(false);
    let lang = look
        .get("lang")
        .and_then(Value::as_str)
        .unwrap_or("en")
        .trim()
        .to_string();
    let lang = if lang.is_empty() { "en".to_string() } else { lang };

    if is_duplicate(id) {
        return json!({"ok": true, "shown": false, "deduped": true, "id": id});
    }

    let note = json!({
        "title": title,
        "body": body,
        "id": id,
        "ok": ok,
        "dark": dark,
        "lang": lang,
        "sound": true,
    });

    // Replace: the window is already there, so only its page has to hear the new note. Feeding it beats reloading,
    // because a reload re-runs the page and can lose a note that arrived while the previous one was still loading.
    if let Some(win) = app.get_webview_window("notice") {
        let _ = win.set_always_on_top(true);
        let _ = win.show();
        if win.eval(feed_script(&note)).is_ok() {
            remember(id);
            schedule_hide(app.clone(), bump());
            return json!({"ok": true, "shown": true, "replaced": true, "id": id});
        }
        // The page is gone or has not run yet: rebuild it below rather than leave the card undrawn.
    }

    let query = format!(
        "notice.html?title={}&body={}&id={}&ok={}&dark={}&lang={}",
        encode(title),
        encode(body),
        encode(id),
        ok,
        dark,
        encode(&lang)
    );

    let built = WebviewWindowBuilder::new(app, "notice", WebviewUrl::App(query.into()))
        .title("FreeHand notice")
        .inner_size(WIDTH, HEIGHT)
        // The WebView2 profile lives with the service home (F59): the old compile-time project_root() does not exist
        // on an installed machine, so creating the card failed there.
        .data_directory({
            let dir = crate::service_home().join(".webview-data");
            let _ = std::fs::create_dir_all(&dir);
            dir
        })
        // The card draws its own rounded surface and shadow; a frame or a window shadow would put a box around it.
        .decorations(false)
        .transparent(true)
        .shadow(false)
        // A notice is news, not a task: it sits over the app, it is not in the task list, and it never takes the
        // person's caret away from what they were doing.
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .resizable(false)
        .visible(false)
        .build();

    let win = match built {
        Ok(win) => win,
        Err(error) => {
            return json!({"ok": false, "shown": false, "error": error.to_string()});
        }
    };

    // `focused(false)` only keeps the first frame from stealing focus; this keeps every later click from doing it.
    // The page makes up for it by calling `focus` itself when the card is clicked (R-P0-31).
    let _ = win.set_focusable(false);
    let _ = win.set_always_on_top(true);
    place(&win);
    if win.show().is_err() {
        return json!({"ok": false, "shown": false, "error": "notice window did not show"});
    }

    install_empty_listener(app);
    remember(id);
    schedule_hide(app.clone(), bump());
    json!({"ok": true, "shown": true, "replaced": false, "id": id})
}

/// The page-side entry point, fed as one expression so a note that arrives before the page's script has run is
/// queued rather than dropped.
fn feed_script(note: &Value) -> String {
    let payload = serde_json::to_string(note).unwrap_or_else(|_| "null".to_string());
    format!(
        "(function(p){{if(!p)return;if(typeof window.__noticeShow==='function'){{window.__noticeShow(p);return;}}\
(window.__noticeQueue=window.__noticeQueue||[]).push(p);}})({payload})"
    )
}

/// The top-right corner of the screen the main window is on, in physical pixels: the same corner upstream uses.
fn place(win: &tauri::WebviewWindow) {
    let monitor = win
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| win.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return;
    };
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let width = (WIDTH * scale).round() as i32;
    let gap = (GAP * scale).round() as i32;
    let x = area.position.x + area.size.width as i32 - width - gap;
    let y = area.position.y + gap;
    let _ = win.set_position(PhysicalPosition::new(x, y));
}

fn bump() -> u64 {
    GENERATION.fetch_add(1, Ordering::SeqCst) + 1
}

/// Hide the notice once it has had its time on screen — unless another note has replaced this one meanwhile.
fn schedule_hide(app: AppHandle, generation: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(LINGER_MS));
        if GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }
        if let Some(win) = app.get_webview_window("notice") {
            let _ = win.hide();
        }
    });
}

/// `core:window:allow-hide` is not in the default permission set, so the page cannot hide its own window when the
/// last card leaves; it emits an event instead and the shell hides, rather than leave an empty window over the app
/// intercepting clicks for nine seconds.
fn install_empty_listener(app: &AppHandle) {
    if LISTENING.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    let _ = app.listen("notice-empty", move |_| {
        if let Some(win) = handle.get_webview_window("notice") {
            // Supersede any pending hide so it does not touch a window that is later shown again.
            GENERATION.fetch_add(1, Ordering::SeqCst);
            let _ = win.hide();
        }
    });
}

fn is_duplicate(id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    let guard = SEEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match &*guard {
        Some(set) => set.contains(id),
        None => false,
    }
}

fn remember(id: &str) {
    if id.is_empty() {
        return;
    }
    let mut guard = SEEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let set = guard.get_or_insert_with(HashSet::new);
    if set.len() >= SEEN_CAP && !set.contains(id) {
        // Evict one old id instead of clearing the table (X F14): clearing let a long session re-notify every
        // recent id, and a currently-shown notification was lost from the set.
        if let Some(victim) = set.iter().next().cloned() {
            set.remove(&victim);
        }
    }
    set.insert(id.to_string());
}

/// Percent-encode everything but RFC 3986's unreserved set, so a title with spaces, `&` or `#` survives the query.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

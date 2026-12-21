//! Fake MCP stdio server for `tests/mcp.rs` (a `harness = false` test target).
//!
//! Rust replacement for the inline Python script the test used to write to `fake_mcp.py` (the Python tools are
//! archived outside the repository, `docs/18` L-87). `FH_FAKE_MODE` picks the behaviour, `FH_FAKE_LOG` receives one
//! JSON line per message, `FH_FAKE_GRANDCHILD` starts a long-sleeping child that records its pid.

use std::io::{BufRead, Write};
use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};

fn send(stdout: &mut impl Write, message: &Value) {
    let _ = writeln!(stdout, "{message}");
    let _ = stdout.flush();
}

fn log(log_path: &Option<String>, entry: &Value) {
    if let Some(path) = log_path {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{entry}");
            let _ = file.flush();
        }
    }
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Number(number)) => number.as_f64().map(|n| n != 0.0).unwrap_or(true),
        Some(Value::Array(rows)) => !rows.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

fn close_stdout() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetStdHandle(kind: u32) -> *mut core::ffi::c_void;
            fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
        }
        const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
        // SAFETY: both functions are plain Win32 calls on the process pseudo-handle; the returned handle is owned
        // by the process (not closed here unless non-null, and closing stdout is exactly this test helper's goal).
        unsafe {
            let handle = GetStdHandle(STD_OUTPUT_HANDLE);
            if !handle.is_null() {
                CloseHandle(handle);
            }
        }
    }
    #[cfg(unix)]
    {
        extern "C" {
            fn close(fd: i32) -> i32;
        }
        // SAFETY: `close(1)` only closes this process's own stdout descriptor, which is the test helper's purpose.
        unsafe {
            close(1);
        }
    }
}

fn tools_list(mode: &str, params: &Value, pages: &mut u64) -> Value {
    match mode {
        "pagination" => {
            if truthy(params.get("cursor")) {
                json!({"tools": [{"name": "fail", "description": "Always fails."}]})
            } else {
                json!({"nextCursor": "page-2", "tools": [
                    {"name": "echo", "description": "Say it back.\nSecond line."},
                    {"description": "no name, so the client drops it"}
                ]})
            }
        }
        "tools-routes" => {
            let long = "x".repeat(500);
            json!({"tools": [
                {"name": "echo", "description": "  Say it back.  "},
                {"name": "long", "description": long},
                {"description": "no name, so the route drops it"}
            ]})
        }
        "endless" | "repeated" => json!({"nextCursor": "again", "tools": [{"name": "t"}]}),
        "invalid-cursor" => json!({"nextCursor": 5, "tools": [{"name": "t"}]}),
        "fifty-pages-closed" | "fifty-pages-open" => {
            *pages += 1;
            if mode == "fifty-pages-open" || *pages < 50 {
                json!({"nextCursor": format!("page-{}", *pages), "tools": [{"name": format!("t{}", *pages)}]})
            } else {
                json!({"tools": [{"name": format!("t{}", *pages)}]})
            }
        }
        _ => json!({"tools": [{"name": "echo", "description": "Say it back."}]}),
    }
}

fn main() {
    if std::env::args().any(|arg| arg == "--sleep") {
        std::thread::sleep(Duration::from_secs(3600));
        return;
    }
    if std::env::args().len() <= 1
        && std::env::var_os("FH_FAKE_MODE").is_none()
        && std::env::var_os("FH_FAKE_LOG").is_none()
    {
        // `cargo test` runs the harness-less target with no arguments: it is not being driven as a server.
        return;
    }
    let mut mode = std::env::var("FH_FAKE_MODE").unwrap_or_else(|_| "basic".to_string());
    let arguments: Vec<String> = std::env::args().collect();
    if let Some(position) = arguments.iter().position(|argument| argument == "--mode") {
        if let Some(value) = arguments.get(position + 1) {
            mode = value.clone();
        }
    }
    let log_path = std::env::var("FH_FAKE_LOG").ok();
    let mut pages: u64 = 0;
    eprintln!("starting up");
    if std::env::var("FH_FAKE_GRANDCHILD").is_ok() {
        if let Ok(exe) = std::env::current_exe() {
            if let Ok(child) = Command::new(exe).arg("--sleep").spawn() {
                log(&log_path, &json!({"grandchild": child.id()}));
            }
        }
    }
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut line = String::new();
    loop {
        line.clear();
        let Ok(read) = reader.read_line(&mut line) else { break };
        if read == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        log(&log_path, &message);
        let method = message.get("method").cloned().unwrap_or(Value::Null);
        let params = message.get("params").cloned().unwrap_or(json!({}));
        let mid = message.get("id").cloned().unwrap_or(Value::Null);
        if mode == "die" {
            eprintln!("missing API key");
            std::process::exit(3);
        }
        if mode == "timeout" {
            continue;
        }
        if mode == "nonobject-timeout" {
            let _ = writeln!(out, "42");
            let _ = writeln!(out, "{:?}", "text");
            let _ = out.flush();
            continue;
        }
        if mode == "close-stdout" {
            close_stdout();
            std::thread::sleep(Duration::from_secs(3600));
            return;
        }
        match method.as_str() {
            Some("initialize") => send(
                &mut out,
                &json!({"jsonrpc": "2.0", "id": mid, "result": {
                    "protocolVersion": params.get("protocolVersion").cloned().unwrap_or(Value::Null),
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "fake", "version": "1"}
                }}),
            ),
            Some("notifications/initialized") => {
                if mode == "sleep" {
                    std::thread::sleep(Duration::from_secs(3600));
                }
            }
            Some("tools/list") => {
                let result = tools_list(&mode, &params, &mut pages);
                send(&mut out, &json!({"jsonrpc": "2.0", "id": mid, "result": result}));
            }
            Some("tools/call") => {
                if mode == "serverrequest" {
                    send(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {"level": "info", "data": "working"}}),
                    );
                    send(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "id": "srv-1", "method": "roots/list"}),
                    );
                    let mut answer_line = String::new();
                    let _ = reader.read_line(&mut answer_line);
                    let answer = serde_json::from_str::<Value>(answer_line.trim()).unwrap_or(Value::Null);
                    log(&log_path, &json!({"answer": answer}));
                }
                let text = match params.get("arguments").and_then(|arguments| arguments.get("text")) {
                    Some(Value::String(text)) => text.clone(),
                    Some(Value::Null) => "None".to_string(),
                    Some(other) => other.to_string(),
                    None => String::new(),
                };
                send(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": text}]}}),
                );
            }
            _ => send(
                &mut out,
                &json!({"jsonrpc": "2.0", "id": mid, "error": {
                    "code": -32601,
                    "message": format!("Method not found: {}", method.as_str().unwrap_or("None"))
                }}),
            ),
        }
    }
}

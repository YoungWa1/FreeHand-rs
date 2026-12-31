//! `--serve [PORT]`: a read-only local status page (loopback only, default port 8787).
//!
//! \`GET /\` renders a self-contained HTML dashboard (no scripts, 5 s meta refresh) and \`GET /api/status\` returns the
//! same data as JSON. Only GET/HEAD are answered; the \`Host\` header must name the bound loopback address so a
//! browser cannot be tricked into reading the page through DNS rebinding. Nothing here reads \`auth.json\`, key
//! values, prompts or transcripts: only route names/URLs/model/budgets/counters, approval mode and session totals.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::report;

pub const DEFAULT_PORT: u16 = 8787;

struct Response {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    body: Vec<u8>,
}

impl Response {
    fn text(status: u16, reason: &'static str, content_type: &'static str, body: String) -> Self {
        Self {
            status,
            reason,
            content_type,
            body: body.into_bytes(),
        }
    }
}

pub fn run(home: &Path, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|error| format!("cannot listen on 127.0.0.1:{port}: {error}"))?;
    let bound = listener
        .local_addr()
        .map_err(|error| format!("cannot read the listening address: {error}"))?;
    println!(
        "freehand-rs 状态页: http://127.0.0.1:{}/  （只读，Ctrl+C 结束；JSON: /api/status）",
        bound.port()
    );
    let _ = std::io::stdout().flush();
    // One thread per connection with a hard cap (X F9): the previous serial loop let any local client that sent a
    // partial request stall the status page for five seconds. Up to 32 connections run concurrently; beyond that new
    // connections are closed.
    struct ActiveGuard(std::sync::Arc<std::sync::atomic::AtomicUsize>);
    impl Drop for ActiveGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let active = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else {
            continue;
        };
        // Reserve a slot atomically (0.2.2.5): the old load-then-fetch_add let concurrent connections overshoot
        // the limit of 32.
        if active
            .try_update(
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
                |current| (current < 32).then_some(current + 1),
            )
            .is_err()
        {
            continue;
        }
        let guard = ActiveGuard(std::sync::Arc::clone(&active));
        let home = home.to_path_buf();
        std::thread::spawn(move || {
            let _guard = guard;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
            let _ = handle_connection(&mut stream, &home, bound.port());
        });
    }
    Ok(())
}

fn read_request(stream: &mut TcpStream) -> Option<String> {
    let mut raw = Vec::new();
    let mut buffer = [0u8; 2048];
    while raw.len() < 16 * 1024 {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..read]);
        if raw.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    String::from_utf8(raw).ok()
}

fn handle_connection(stream: &mut TcpStream, home: &Path, port: u16) -> std::io::Result<()> {
    let Some(request) = read_request(stream) else {
        return Ok(());
    };
    let response = respond(&request, home, port);
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        response.status,
        response.reason,
        response.content_type,
        response.body.len()
    )
    .into_bytes();
    let is_head = request.starts_with("HEAD ");
    if !is_head {
        head.extend_from_slice(&response.body);
    }
    stream.write_all(&head)?;
    stream.flush()
}

/// Pure request handling, so the tests can exercise every route without opening a socket.
fn respond(request: &str, home: &Path, port: u16) -> Response {
    let mut lines = request.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    if method != "GET" && method != "HEAD" {
        return Response::text(
            405,
            "Method Not Allowed",
            "text/plain; charset=utf-8",
            "read-only: GET/HEAD only\n".into(),
        );
    }
    let host = lines
        .take_while(|line| !line.is_empty())
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("host"))
                .map(|(_, value)| value.trim())
        })
        .unwrap_or("");
    let allowed = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !allowed.iter().any(|expected| host.eq_ignore_ascii_case(expected)) {
        return Response::text(
            403,
            "Forbidden",
            "text/plain; charset=utf-8",
            "host not allowed\n".into(),
        );
    }
    let path = target.split(['?', '#']).next().unwrap_or("/");
    match path {
        "/" => Response::text(
            200,
            "OK",
            "text/html; charset=utf-8",
            dashboard_html(&report::status_json(home)),
        ),
        "/api/status" => {
            let json = serde_json::to_string_pretty(&report::status_json(home)).unwrap_or_else(|_| "{}".into());
            Response::text(200, "OK", "application/json; charset=utf-8", format!("{json}\n"))
        }
        "/healthz" => Response::text(200, "OK", "text/plain; charset=utf-8", "ok\n".into()),
        _ => Response::text(
            404,
            "Not Found",
            "text/plain; charset=utf-8",
            "not found: try / or /api/status\n".into(),
        ),
    }
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn dashboard_html(status: &Value) -> String {
    let text = |value: &Value, key: &str| {
        value
            .get(key)
            .map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))
            .unwrap_or_default()
    };
    let mut html = String::from(
        "<!doctype html><html lang=\"zh\"><head><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"5\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>FreeHand-rs 状态</title>\
         <style>body{font:14px/1.5 system-ui,sans-serif;margin:24px;color:#1c2330;background:#f6f8fb}h1{font-size:20px}\
         h2{font-size:15px;margin-top:24px}table{border-collapse:collapse;width:100%;background:#fff}\
         th,td{border:1px solid #d9e0ea;padding:6px 9px;text-align:left;vertical-align:top}th{background:#eef2f7}\
         code{font:12px ui-monospace,monospace}.muted{color:#667085}</style></head><body>",
    );
    html.push_str(&format!(
        "<h1>FreeHand-rs <small class=\"muted\">{}</small></h1><p class=\"muted\">只读本地状态页 · 每 5 秒刷新 · \
         <code>/api/status</code> · {} · home <code>{}</code></p>",
        escape_html(&text(status, "version")),
        escape_html(&text(status, "time_unix")),
        escape_html(&text(status, "home"))
    ));
    let approval = status.get("approval").cloned().unwrap_or(Value::Null);
    let subtasks = status.get("subtasks").cloned().unwrap_or(Value::Null);
    html.push_str(&format!(
        "<p>审批门：<b>{}</b>（mode <code>{}</code>） · 子任务：<b>{}</b>（max_depth <code>{}</code>）</p>",
        if approval["enabled"].as_bool().unwrap_or(false) {
            "开启"
        } else {
            "关闭"
        },
        escape_html(&text(&approval, "mode")),
        if subtasks["enabled"].as_bool().unwrap_or(false) {
            "开启（FREEHAND_SUBTASKS）"
        } else {
            "关闭"
        },
        escape_html(&text(&subtasks, "max_depth"))
    ));
    html.push_str("<h2>路由池</h2>");
    let routes = status["routes"].as_array().cloned().unwrap_or_default();
    if routes.is_empty() {
        html.push_str("<p class=\"muted\">还没有配置路由（仅透传核心 freehand）。</p>");
    } else {
        html.push_str("<table><tr><th>名称</th><th>provider / model</th><th>API base</th><th>今日 / 预算</th><th>成功 / 失败</th><th>冷却</th><th>最近错误</th></tr>");
        for route in routes {
            let budget = route
                .get("daily_budget")
                .and_then(Value::as_u64)
                .map(|value| value.to_string())
                .unwrap_or_else(|| "∞".into());
            let cooldown = route.get("cooldown_s").and_then(Value::as_u64).unwrap_or(0);
            let provider_model = format!("{} / {}", text(&route, "provider"), text(&route, "model"));
            html.push_str(&format!(
                "<tr><td>{}</td><td><code>{}</code></td><td><code>{}</code></td><td>{} / {}</td><td>{} / {}</td><td>{}</td><td><code>{}</code></td></tr>",
                escape_html(&text(&route, "name")),
                escape_html(&provider_model),
                escape_html(&text(&route, "api_base")),
                text(&route, "calls_today"),
                budget,
                text(&route, "ok"),
                text(&route, "fail"),
                if cooldown > 0 { format!("{cooldown}s") } else { "—".into() },
                escape_html(&text(&route, "last_error"))
            ));
        }
        html.push_str("</table>");
    }
    let sessions = status.get("sessions").cloned().unwrap_or(Value::Null);
    html.push_str("<h2>会话统计</h2><table>");
    for (label, key) in [
        ("会话", "sessions"),
        ("有 meta", "with_meta"),
        ("模型调用", "model_calls"),
        ("工具调用", "tool_calls"),
        ("输入 tokens", "input_tokens"),
        ("缓存命中 tokens", "cached_tokens"),
        ("缓存写入 tokens", "cache_write_tokens"),
        ("输出 tokens", "output_tokens"),
    ] {
        html.push_str(&format!(
            "<tr><th>{label}</th><td>{}</td></tr>",
            escape_html(&text(&sessions, key))
        ));
    }
    html.push_str(&format!(
        "<tr><th>缓存命中率</th><td>{:.1}%</td></tr><tr><th>成本 (USD)</th><td>{}</td></tr><tr><th>状态分布</th><td><code>{}</code></td></tr>",
        sessions.get("cache_hit_pct").and_then(Value::as_f64).unwrap_or(0.0),
        escape_html(&text(&sessions, "cost_usd")),
        escape_html(&sessions.get("statuses").map(Value::to_string).unwrap_or_default())
    ));
    html.push_str("</table></body></html>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-extras-serve-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn status_json_lists_routes_and_session_totals_without_secrets() {
        let dir = home("status");
        std::fs::write(
            dir.join("extras.json"),
            r#"{"routes":[{"name":"main","provider":"openai-chat","api_base":"http://127.0.0.1:9/v1","api_key_env":"MY_KEY","model":"m"}],"approval":{"enabled":true,"mode":"deny"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("extras-state.json"),
            r#"{"routes":{"main":{"calls_today":2,"ok":3,"fail":1,"last_error":"<boom>"}}}"#,
        )
        .unwrap();
        let session = dir.join("sessions").join("s1").join(".state");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(
            session.join("meta.json"),
            r#"{"model_calls":4,"tool_calls":2,"input_tokens":100,"cached_tokens":50,"cost_usd":0.25,"status":"done"}"#,
        )
        .unwrap();
        std::fs::write(dir.join("auth.json"), r#"{"api_keys":{"MY_KEY":"sk-super-secret"}}"#).unwrap();

        let status = report::status_json(&dir);
        assert_eq!(status["routes"][0]["name"], "main");
        assert_eq!(status["routes"][0]["api_key_env"], "MY_KEY");
        assert_eq!(status["sessions"]["model_calls"], 4);
        assert_eq!(status["sessions"]["cache_hit_pct"], 50.0);
        assert_eq!(status["approval"]["enabled"], true);
        let text = status.to_string();
        assert!(
            !text.contains("sk-super-secret"),
            "status must never include key values"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn html_escapes_router_text_and_routes_answer_correctly() {
        let dir = home("html");
        std::fs::write(
            dir.join("extras.json"),
            r#"{"routes":[{"name":"<script>alert(1)</script>","provider":"openai-chat","model":"m"}]}"#,
        )
        .unwrap();
        let get = |target: &str| format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:8787\r\n\r\n");
        let html = respond(&get("/"), &dir, 8787);
        assert_eq!(html.status, 200);
        assert!(html.content_type.starts_with("text/html"));
        let body = String::from_utf8(html.body).unwrap();
        assert!(body.contains("<!doctype html>") && body.contains("/api/status"));
        assert!(body.contains("&lt;script&gt;alert(1)&lt;/script&gt;") && !body.contains("<script>alert(1)"));

        let api = respond(&get("/api/status?x=1"), &dir, 8787);
        assert_eq!(api.status, 200);
        assert!(api.content_type.starts_with("application/json"));
        let json: Value = serde_json::from_slice(&api.body).unwrap();
        assert_eq!(json["routes"][0]["name"], "<script>alert(1)</script>");

        assert_eq!(
            respond("POST / HTTP/1.1\r\nHost: 127.0.0.1:8787\r\n\r\n", &dir, 8787).status,
            405
        );
        assert_eq!(respond(&get("/"), &dir, 9999).status, 403, "wrong Host port is refused");
        assert_eq!(
            respond("GET / HTTP/1.1\r\nHost: evil.example\r\n\r\n", &dir, 8787).status,
            403
        );
        assert_eq!(respond(&get("/nope"), &dir, 8787).status, 404);
        assert_eq!(respond(&get("/healthz"), &dir, 8787).status, 200);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

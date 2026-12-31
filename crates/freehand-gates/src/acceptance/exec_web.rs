//! 实判：真实 web 服务 + SSE（`A-M6-02`、`A-M6-04`、`A-M7-03`、`P0-SH-05`）。
//!
//! 一次实测（同 build 复用、异 build 替换、在活着的服务上建会话 + 连 SSE）留下 [`WebFacts`]，四个判据共用。
//! 沙箱、回环请求与分派在 `checks_exec.rs`。

use super::runner::{run_command_timeout, DEFAULT_COMMAND_TIMEOUT};
use super::*;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::Output;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// 一次 web 实测留下的全部事实（四个判据共用，只跑一次）。
struct WebFacts {
    first_build: String,
    first_port: u16,
    first_pid: u64,
    first_url: String,
    reused: bool,
    reused_same_url: bool,
    replaced_port: u16,
    replaced_build: String,
    replaced_pid: u64,
    old_pid_gone: bool,
    post_status: u16,
    session_id: String,
    sse_status: u16,
    sse_content_type: String,
    hello: Value,
    fresh: (bool, u64),
    resume_zero: (bool, u64),
    resume_beyond: (bool, u64),
}

static WEB_FACTS: OnceLock<Mutex<Option<(PathBuf, Arc<Result<WebFacts, String>>)>>> = OnceLock::new();

fn port_of(url: &str) -> Option<u16> {
    url.split_once("://")?
        .1
        .split('/')
        .next()?
        .rsplit_once(':')?
        .1
        .parse()
        .ok()
}

fn printed_json(output: &Output) -> Result<Value, String> {
    let text = stdout_of(output);
    let line = text
        .lines()
        .find(|line| line.trim_start().starts_with('{'))
        .unwrap_or("")
        .trim()
        .to_string();
    serde_json::from_str(&line).map_err(|error| format!("`web --background` 的首行不是 JSON（{error}）：{text:?}"))
}

fn web_state(sandbox: &Sandbox) -> Result<Value, String> {
    let text =
        std::fs::read_to_string(sandbox.home.join("web.json")).map_err(|error| format!("读不到 web.json：{error}"))?;
    serde_json::from_str(&text).map_err(|error| format!("web.json 不是 JSON：{error}"))
}

/// 一次 HTTP/1.1 请求（回环）。
fn http_call(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> Option<(u16, String, String)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nConnection: close\r\n"
    );
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if let Some(body) = body {
        request.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    for (name, value) in extra_headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => raw.extend_from_slice(&chunk[..read]),
            Err(_) => break,
        }
        if raw.len() > 1 << 20 {
            break;
        }
    }
    let (head, body_bytes) = split_head(&raw)?;
    let status: u16 = head.split_whitespace().nth(1)?.parse().ok()?;
    let text = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        decode_chunked(body_bytes)
    } else {
        body_bytes.to_vec()
    };
    let content_type = header_of(&head, "content-type");
    Some((status, content_type, String::from_utf8_lossy(&text).into_owned()))
}

fn split_head(raw: &[u8]) -> Option<(String, &[u8])> {
    let end = raw.windows(4).position(|window| window == b"\r\n\r\n")?;
    Some((String::from_utf8_lossy(&raw[..end]).to_string(), &raw[end + 4..]))
}

fn header_of(head: &str, name: &str) -> String {
    head.lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim().to_string())
        })
        .unwrap_or_default()
}

/// 连一条 SSE 流，读到第一个 `data:` 帧就断开；返回 `(status, content_type, hello JSON)`。
fn sse_hello(port: u16, path: &str, token: &str, last_event_id: Option<&str>) -> Option<(u16, String, Value)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(4)));
    let mut request = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nAccept: text/event-stream\r\nConnection: close\r\n"
    );
    if let Some(id) = last_event_id {
        request.push_str(&format!("Last-Event-ID: {id}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => raw.extend_from_slice(&chunk[..read]),
            Err(_) => {}
        }
        if let Some((head, body)) = split_head(&raw) {
            let text = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
                decode_chunked(body)
            } else {
                body.to_vec()
            };
            let decoded = String::from_utf8_lossy(&text);
            if let Some(data) = decoded
                .lines()
                .find_map(|line| line.strip_prefix("data: ").map(str::to_string))
            {
                let status: u16 = head
                    .split_whitespace()
                    .nth(1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0);
                let hello: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                return Some((status, header_of(&head, "content-type"), hello));
            }
        }
        if std::time::Instant::now() > deadline {
            break;
        }
    }
    Some((
        split_head(&raw)
            .and_then(|(head, _)| head.split_whitespace().nth(1).and_then(|value| value.parse().ok()))
            .unwrap_or(0),
        String::new(),
        Value::Null,
    ))
}

fn resume_pair(hello: &Value) -> (bool, u64) {
    (
        hello.get("resumed").and_then(Value::as_bool).unwrap_or(false),
        hello.get("seq").and_then(Value::as_u64).unwrap_or(u64::MAX),
    )
}

/// 一次 web 实测：同 build 复用、异 build 替换、并在活着的服务上建会话 + 连 SSE。
fn web_facts(root: &Path, bin: &Path) -> Arc<Result<WebFacts, String>> {
    cached(&WEB_FACTS, root, || {
        let sandbox = Sandbox::new("web");
        // 1) 第一次启动（build=accept-a）。
        let mut first_cmd = sandbox.command(bin);
        first_cmd
            .env("FREEHAND_WEB_BUILD", "accept-a")
            .args(["web", "--background"]);
        let first_out = run_command_timeout(&mut first_cmd, DEFAULT_COMMAND_TIMEOUT)
            .map_err(|error| format!("无法启动 `freehand web --background`：{error}"))?;
        if first_out.status.code() != Some(0) {
            return Err(format!(
                "`freehand web --background` 退出码 {:?}：{}",
                first_out.status.code(),
                stderr_of(&first_out).trim()
            ));
        }
        let first_printed = printed_json(&first_out)?;
        if first_printed.get("reused").and_then(Value::as_bool) != Some(false) {
            return Err(format!("首次 `web --background` 应 reused=false：{first_printed}"));
        }
        let first_state = web_state(&sandbox)?;
        let first_url = first_state.get("url").and_then(Value::as_str).unwrap_or("").to_string();
        let first_token = first_state
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let first_pid = first_state.get("pid").and_then(Value::as_u64).unwrap_or(0);
        let first_port = port_of(&first_url).ok_or_else(|| format!("web.json 的 url 没有端口：{first_url:?}"))?;
        let first_build = first_state
            .get("build")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        // 2) 同 build 再启动一次：必须复用（reused=true、url/token/pid 不变）。
        let mut second_cmd = sandbox.command(bin);
        second_cmd
            .env("FREEHAND_WEB_BUILD", "accept-a")
            .args(["web", "--background"]);
        let second_out = run_command_timeout(&mut second_cmd, DEFAULT_COMMAND_TIMEOUT)
            .map_err(|error| format!("第二次 `freehand web --background` 起不来：{error}"))?;
        let second_printed = printed_json(&second_out).unwrap_or(Value::Null);
        let reused = second_printed.get("reused").and_then(Value::as_bool).unwrap_or(false);
        let second_state = web_state(&sandbox)?;
        let reused_same_url = second_state.get("url").and_then(Value::as_str) == Some(first_url.as_str())
            && second_state.get("pid").and_then(Value::as_u64) == Some(first_pid)
            && second_state.get("token").and_then(Value::as_str) == Some(first_token.as_str());

        // 3) 换 build：必须替换（新端口、旧进程退场）。
        let mut third_cmd = sandbox.command(bin);
        third_cmd
            .env("FREEHAND_WEB_BUILD", "accept-b")
            .args(["web", "--background"]);
        let third_out = run_command_timeout(&mut third_cmd, DEFAULT_COMMAND_TIMEOUT)
            .map_err(|error| format!("第三次 `freehand web --background` 起不来：{error}"))?;
        let third_printed = printed_json(&third_out)?;
        if third_printed.get("reused").and_then(Value::as_bool) != Some(false) {
            return Err(format!("换 build 后应 reused=false：{third_printed}"));
        }
        let third_state = web_state(&sandbox)?;
        let replaced_url = third_state.get("url").and_then(Value::as_str).unwrap_or("").to_string();
        let replaced_token = third_state
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let replaced_pid = third_state.get("pid").and_then(Value::as_u64).unwrap_or(0);
        let replaced_build = third_state
            .get("build")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let replaced_port = port_of(&replaced_url).unwrap_or(0);
        let old_pid_gone = first_pid != 0 && first_pid != replaced_pid && wait_until_gone(first_pid as u32);

        // 4) 在活着的服务上建一个会话，再连真实 SSE。
        let body = serde_json::json!({
            "folder": sandbox.work.display().to_string(),
            "no_project": true,
        })
        .to_string();
        let (post_status, _, post_body) = http_call(
            replaced_port,
            "POST",
            "/api/sessions",
            Some(&replaced_token),
            Some(&body),
            &[],
        )
        .ok_or_else(|| "POST /api/sessions 无法完成（连接失败）".to_string())?;
        let session_id = serde_json::from_str::<Value>(&post_body)
            .ok()
            .and_then(|value| value.get("id").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default();
        let mut sse_status = 0;
        let mut sse_content_type = String::new();
        let mut hello = Value::Null;
        let mut fresh = (false, u64::MAX);
        let mut resume_zero = (false, u64::MAX);
        let mut resume_beyond = (false, u64::MAX);
        if !session_id.is_empty() {
            let path = format!("/api/sessions/{session_id}/events");
            if let Some((status, content_type, value)) = sse_hello(replaced_port, &path, &replaced_token, None) {
                sse_status = status;
                sse_content_type = content_type;
                hello = value;
                fresh = resume_pair(&hello);
            }
            if let Some((_, _, value)) = sse_hello(replaced_port, &path, &replaced_token, Some("0")) {
                resume_zero = resume_pair(&value);
            }
            if let Some((_, _, value)) = sse_hello(replaced_port, &path, &replaced_token, Some("7")) {
                resume_beyond = resume_pair(&value);
            }
        }
        if replaced_pid != 0 {
            stop_daemon(replaced_pid);
        }
        if first_pid != 0 && first_pid != replaced_pid && pid_alive(first_pid as u32) {
            stop_daemon(first_pid);
        }
        Ok(WebFacts {
            first_build,
            first_port,
            first_pid,
            first_url,
            reused,
            reused_same_url,
            replaced_port,
            replaced_build,
            replaced_pid,
            old_pid_gone,
            post_status,
            session_id,
            sse_status,
            sse_content_type,
            hello,
            fresh,
            resume_zero,
            resume_beyond,
        })
    })
}

pub(super) fn check_exec_web(root: &Path, cid: &str) -> Outcome {
    let bin = match bin_or_manual(root) {
        Ok(bin) => bin,
        Err(outcome) => return outcome,
    };
    let facts = web_facts(root, &bin);
    let facts = match &*facts {
        Ok(facts) => facts,
        Err(error) => return bad(format!("真实 web 实测失败：{error}"), "runtime"),
    };
    match cid {
        "A-M6-02" => {
            let mut problems = Vec::new();
            if facts.post_status != 200 {
                problems.push(format!(
                    "POST /api/sessions 应为 200，实际 {}（会话 id={:?}）",
                    facts.post_status, facts.session_id
                ));
            }
            if facts.sse_status != 200 {
                problems.push(format!(
                    "GET /api/sessions/<sid>/events 应为 200，实际 {}",
                    facts.sse_status
                ));
            }
            if !facts.sse_content_type.starts_with("text/event-stream") {
                problems.push(format!(
                    "SSE 的 Content-Type 应为 text/event-stream，实际 {:?}",
                    facts.sse_content_type
                ));
            }
            let hello = &facts.hello;
            if hello.get("type").and_then(Value::as_str) != Some("hello") {
                problems.push(format!("首帧不是 hello：{hello}"));
            }
            let want = key_set(&["type", "state", "resumed", "seq"]);
            if json_keys(hello) != want {
                problems.push(format!(
                    "hello 帧的字段集应为 type/state/resumed/seq，实际 {:?}",
                    json_keys(hello)
                ));
            }
            if !hello.get("state").map(|state| state.is_object()).unwrap_or(false) {
                problems.push(format!("hello.state 不是对象：{hello}"));
            }
            if facts.fresh != (false, 0) {
                problems.push(format!(
                    "全新连接的 hello 应为 resumed=false / seq=0，实际 resumed={} seq={}",
                    facts.fresh.0, facts.fresh.1
                ));
            }
            let state_id = hello
                .get("state")
                .and_then(|state| state.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if state_id != facts.session_id {
                problems.push(format!(
                    "hello.state.id 应为刚建的会话 {}，实际 {state_id:?}",
                    facts.session_id
                ));
            }
            let evidence = format!(
                "真实 SSE：POST /api/sessions 200（id={}），GET /api/sessions/<id>/events 200 + `{}`；首帧解析出 hello{{state,resumed,seq}} 四键，resumed=false、seq=0、state.id 与刚建的会话一致",
                facts.session_id, facts.sse_content_type
            );
            problems_verdict("A-M6-02", problems, evidence, "runtime")
        }
        "A-M6-04" => {
            let mut problems = Vec::new();
            if facts.session_id.is_empty() {
                problems.push("没能在真实服务上建会话，SSE 续传无法判定".to_string());
            }
            // 无 Last-Event-ID：全新订阅；Last-Event-ID: 0（== 当前 seq）：续传；越界（7 > seq）：不能续。
            if facts.fresh != (false, 0) {
                problems.push(format!(
                    "无 Last-Event-ID 时应 resumed=false / seq=0，实际 {:?}",
                    facts.fresh
                ));
            }
            if facts.resume_zero != (true, 0) {
                problems.push(format!(
                    "Last-Event-ID: 0 应 resumed=true 且从 seq=0 续，实际 {:?}",
                    facts.resume_zero
                ));
            }
            if facts.resume_beyond.0 {
                problems.push(format!(
                    "Last-Event-ID: 7（超出已发事件）不该判为 resumed，实际 {:?}",
                    facts.resume_beyond
                ));
            }
            let evidence = "真实 SSE 三次订阅：无 Last-Event-ID → resumed=false/seq=0；Last-Event-ID: 0 → resumed=true 且 seq=0（从上次位置续）；Last-Event-ID: 7（越界）→ resumed=false。事件窗口内无缺口/无重复的补发由 freehand-server/tests/sse_timing.rs 与 sse.rs 的 replay_after 单测覆盖（本判据的续传判定已实跑）".to_string();
            problems_verdict("A-M6-04", problems, evidence, "runtime")
        }
        "A-M7-03" | "P0-SH-05" => {
            let mut problems = Vec::new();
            if !facts.reused {
                problems.push(format!(
                    "同 build（{}）第二次启动应 reused=true，实际 false",
                    facts.first_build
                ));
            }
            if !facts.reused_same_url {
                problems.push(format!(
                    "同 build 复用时 url/token/pid 应不变（首次 {}）",
                    facts.first_url
                ));
            }
            if facts.replaced_build != "accept-b" {
                problems.push(format!(
                    "换 build 后 web.json 的 build 应为 accept-b，实际 {:?}",
                    facts.replaced_build
                ));
            }
            if facts.replaced_port == facts.first_port || facts.replaced_port == 0 {
                problems.push(format!(
                    "换 build 后应换端口（首次 {}，替换后 {}）",
                    facts.first_port, facts.replaced_port
                ));
            }
            if !facts.old_pid_gone {
                problems.push(format!("换 build 后旧服务进程 {} 仍在", facts.first_pid));
            }
            let evidence = format!(
                "真实 `web --background`：build=accept-a 起服务（pid {}，端口 {}）→ 同 build 再启动 reused=true 且 url/token/pid 不变 → 换 build=accept-b 后 reused=false、端口换成 {}、新 pid {}、旧 pid {} 已不在（web.json build={}）",
                facts.first_pid,
                facts.first_port,
                facts.replaced_port,
                facts.replaced_pid,
                facts.first_pid,
                facts.replaced_build
            );
            problems_verdict(cid, problems, evidence, "runtime")
        }
        other => bad(format!("未知实跑判据：{other}"), "runtime"),
    }
}

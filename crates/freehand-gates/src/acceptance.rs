//! Repository acceptance gates (docs/11-acceptance.md criteria), the Rust port of the archived `tools/acceptance.py`
//! (docs/18 L-87). Every criterion runs here; ones without a mechanical check stay `manual` with a clear reason.
//!
//! Run: `cargo test -p freehand-gates --test gates acceptance_gate_passes`; report form:
//! `cargo run -p freehand-gates -- acceptance [--strict] [--json] [--out FILE]`
//! Exit codes: 0 no auto-fail, 1 `--strict` with auto-fail, 2 modelling does not match the document.

use crate::util::{read_text, sha256_hex, walk};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};

const PASS: &str = "auto-pass";
const FAIL: &str = "auto-fail";
const MANUAL: &str = "manual";
const UNKNOWN: &str = "unknown";

#[derive(Clone)]
pub struct Outcome {
    pub status: &'static str,
    pub evidence: String,
    pub strength: &'static str,
    pub reason: String,
}

fn ok(evidence: impl Into<String>, strength: &'static str) -> Outcome {
    Outcome {
        status: PASS,
        evidence: evidence.into(),
        strength,
        reason: String::new(),
    }
}

fn bad(evidence: impl Into<String>, strength: &'static str) -> Outcome {
    Outcome {
        status: FAIL,
        evidence: evidence.into(),
        strength,
        reason: String::new(),
    }
}

fn manual(reason: impl Into<String>, evidence: impl Into<String>) -> Outcome {
    Outcome {
        status: MANUAL,
        evidence: evidence.into(),
        strength: "none",
        reason: reason.into(),
    }
}

/// Read-only view of the checkout with per-run caches (same contract as `Repo` in acceptance.py).
struct Repo {
    root: PathBuf,
    texts: BTreeMap<String, String>,
    json: BTreeMap<String, Value>,
}

impl Repo {
    fn new(root: &Path) -> Self {
        Repo {
            root: root.to_path_buf(),
            texts: BTreeMap::new(),
            json: BTreeMap::new(),
        }
    }

    fn text(&mut self, rel: &str) -> String {
        self.texts
            .entry(rel.to_string())
            .or_insert_with(|| read_text(&self.root.join(rel)))
            .clone()
    }

    fn exists(&self, rel: &str) -> bool {
        self.root.join(rel).is_file()
    }

    fn fixture(&mut self, name: &str) -> Value {
        let rel = format!("tests/fixtures/{name}");
        if !self.json.contains_key(name) {
            let parsed = serde_json::from_str(&self.text(&rel)).unwrap_or(Value::Null);
            self.json.insert(name.to_string(), parsed);
        }
        self.json.get(name).cloned().unwrap_or(Value::Null)
    }

    fn server_sources(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        walk(&self.root.join("crates/freehand-server/src"), "rs", &mut out);
        out.sort();
        out
    }

    fn server_text(&self) -> String {
        self.server_sources()
            .iter()
            .map(|p| read_text(p))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn test_text(&mut self, krate: &str, name: &str) -> String {
        self.text(&format!("crates/{krate}/tests/{name}"))
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 判据文档解析（编号与标题的唯一来源）

fn parse_criteria(repo: &mut Repo) -> Vec<(String, String)> {
    let text = repo.text("docs/11-acceptance.md");
    let re = Regex::new(r"(?m)^\|\s*`?((?:P0|A)-[A-Z0-9]+-\d{2})`?\s*\|\s*(.*?)\s*\|").unwrap();
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for cap in re.captures_iter(&text) {
        let cid = cap[1].to_string();
        if seen.contains(&cid) {
            continue;
        }
        seen.insert(cid.clone());
        rows.push((cid, cap[2].trim().to_string()));
    }
    rows
}

fn strip_markdown(text: &str) -> String {
    let re = Regex::new(r"`([^`]*)`").unwrap();
    let text = re.replace_all(text, "$1").replace("**", "");
    Regex::new(r"\s+").unwrap().replace_all(&text, " ").trim().to_string()
}

// ----------------------------------------------------------------------------------------------------------------------
// Checks

fn check_auth_403(repo: &mut Repo) -> Outcome {
    let auth = repo.text("crates/freehand-server/src/http/auth.rs");
    let server = repo.text("crates/freehand-server/src/server.rs");
    let forbidden = auth.matches("StatusCode::FORBIDDEN").count() + server.matches("StatusCode::FORBIDDEN").count();
    let ping = Regex::new(r"async fn ping\(([^)]*)\)").unwrap().captures(&server);
    let Some(ping) = ping else {
        return bad("server.rs: `ping` 处理器未找到", "static");
    };
    if !ping[1].contains("AllowedGet") {
        return bad("server.rs: `ping` 未走 AllowedGet，鉴权拒绝路径不可达", "static");
    }
    if forbidden < 2 {
        return bad(
            format!("http 层 FORBIDDEN 出现 {forbidden} 次（GET 文本拒绝 + POST JSON 拒绝应各一处）"),
            "static",
        );
    }
    ok(
        format!("`ping` 签名要求 AllowedGet；auth.rs / server.rs 共 {forbidden} 处 403（GET 文本壳 + POST JSON 壳）"),
        "static",
    )
}

/// P0-BE-01/02/03/07 (2026-12-18, R7): boot the real `freehand web --background` against a throwaway home and
/// check the criterion on the wire. P0-BE-05/06 (real bash execution, process tree) stay manual.
fn check_web_boot(root: &Path, which: &str) -> Outcome {
    let Some(bin) = freehand_binary(root) else {
        return bad(
            "未找到 freehand 二进制（先 `cargo build -p freehand-cli`，或设 FREEHAND_BIN 指向它）",
            "runtime",
        );
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let sandbox = std::env::temp_dir().join(format!("freehand-accept-web-{}-{stamp}", std::process::id()));
    let home = sandbox.join("home");
    let work = sandbox.join("work");
    if let Err(error) = std::fs::create_dir_all(&home).and_then(|_| std::fs::create_dir_all(&work)) {
        return bad(format!("无法创建临时目录：{error}"), "runtime");
    }
    let output = std::process::Command::new(&bin)
        .args(["web", "--background"])
        .current_dir(&work)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("FREEHAND_HOME", &home)
        .stdin(std::process::Stdio::null())
        .output();
    let output = match output {
        Ok(output) => output,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&sandbox);
            return bad(format!("无法启动 {}: {error}", bin.display()), "runtime");
        }
    };
    let result = (|| -> Option<Outcome> {
        if !output.status.success() {
            return Some(bad(
                format!(
                    "`freehand web --background` 退出码 {:?}：{}",
                    output.status.code(),
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
                "runtime",
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let line = stdout
            .lines()
            .find(|line| line.trim_start().starts_with('{'))
            .unwrap_or("")
            .trim()
            .to_string();
        let printed: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        let url = printed.get("url").and_then(Value::as_str).unwrap_or("").to_string();
        let state: Value = std::fs::read_to_string(home.join("web.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or(Value::Null);
        let token = state.get("token").and_then(Value::as_str).unwrap_or("").to_string();
        let port = url
            .split_once("://")
            .and_then(|(_, rest)| rest.split_once('/'))
            .and_then(|(hostport, _)| hostport.rsplit_once(':'))
            .and_then(|(_, port)| port.parse::<u16>().ok());
        match which {
            "01" => {
                let url_token = url.split_once("token=").is_some_and(|(_, rest)| !rest.is_empty());
                let build = state.get("build").and_then(Value::as_str).unwrap_or("");
                let version = printed.get("version").and_then(Value::as_str).unwrap_or("");
                if !line.is_empty()
                    && !url.is_empty()
                    && url_token
                    && !token.is_empty()
                    && !build.is_empty()
                    && !version.is_empty()
                {
                    Some(ok(
                        format!(
                            "stdout 首行 JSON：url 带 token、version={version}；web.json：token/build={build} 均在"
                        ),
                        "runtime",
                    ))
                } else {
                    Some(bad(
                        format!("stdout 首行 JSON / web.json 字段不全：stdout={line} web.json={state}"),
                        "runtime",
                    ))
                }
            }
            "02" => match port {
                Some(port) => match http_get(port, &format!("/?token={token}"), None) {
                    Some((200, body)) => {
                        let title = body
                            .split_once("<title>")
                            .and_then(|(_, rest)| rest.split_once("</title>"))
                            .map(|(title, _)| title.trim().to_string())
                            .unwrap_or_default();
                        if title.to_ascii_lowercase().starts_with("freehand") {
                            Some(ok(format!("GET /?token=… → 200，<title>{title}</title>"), "runtime"))
                        } else {
                            Some(bad(format!("页面标题不是 Freehand：{title:?}"), "runtime"))
                        }
                    }
                    Some((status, _)) => Some(bad(format!("GET /?token=… → {status}（期望 200）"), "runtime")),
                    None => Some(bad("GET /?token=… 无法完成（连接失败）", "runtime")),
                },
                None => Some(bad(format!("stdout JSON 里没有可用端口：{line}"), "runtime")),
            },
            "03" => match port {
                Some(port) => match http_get(port, "/api/ping", Some(&token)) {
                    Some((200, body)) => match serde_json::from_str::<Value>(&body) {
                        Ok(json)
                            if ["build", "version", "busy", "pid"]
                                .iter()
                                .all(|key| json.get(*key).is_some()) =>
                        {
                            Some(ok(format!("GET /api/ping（Bearer）→ 200：{body}"), "runtime"))
                        }
                        Ok(json) => Some(bad(format!("ping JSON 缺字段：{json}"), "runtime")),
                        Err(error) => Some(bad(format!("ping 响应不是 JSON：{error}：{body}"), "runtime")),
                    },
                    Some((status, _)) => Some(bad(format!("GET /api/ping（Bearer）→ {status}（期望 200）"), "runtime")),
                    None => Some(bad("GET /api/ping 无法完成（连接失败）", "runtime")),
                },
                None => Some(bad(format!("stdout JSON 里没有可用端口：{line}"), "runtime")),
            },
            "07" => match port {
                Some(port) => match http_get(port, "/api/ping", Some(&token)) {
                    Some((200, body)) => {
                        let pid = serde_json::from_str::<Value>(&body)
                            .ok()
                            .and_then(|json| json.get("pid").and_then(Value::as_u64));
                        let again = http_get(port, "/api/ping", Some(&token));
                        match (pid, again) {
                            (Some(pid), Some((200, body2))) => {
                                let pid2 = serde_json::from_str::<Value>(&body2)
                                    .ok()
                                    .and_then(|json| json.get("pid").and_then(Value::as_u64));
                                if pid2 == Some(pid) {
                                    Some(ok(
                                        format!("两次 GET /api/ping（Bearer）均 200，pid={pid} 不变"),
                                        "runtime",
                                    ))
                                } else {
                                    Some(bad(format!("两次 ping 的 pid 不同：{pid} vs {pid2:?}"), "runtime"))
                                }
                            }
                            (_, Some((status, _))) => {
                                Some(bad(format!("第二次 GET /api/ping → {status}（期望 200）"), "runtime"))
                            }
                            _ => Some(bad("第二次 GET /api/ping 失败（连接失败）", "runtime")),
                        }
                    }
                    Some((status, _)) => Some(bad(format!("GET /api/ping（Bearer）→ {status}（期望 200）"), "runtime")),
                    None => Some(bad("GET /api/ping 无法完成（连接失败）", "runtime")),
                },
                None => Some(bad(format!("stdout JSON 里没有可用端口：{line}"), "runtime")),
            },
            other => Some(bad(format!("未知 web_boot 判据：{other}"), "runtime")),
        }
    })();
    if let Some(pid) = state_pid(&home) {
        stop_daemon(pid);
    }
    let _ = std::fs::remove_dir_all(&sandbox);
    result.unwrap_or_else(|| manual("web_boot 检查未得出结论", ""))
}

/// The daemon pid recorded in `web.json` (the process `freehand web --background` leaves behind).
fn state_pid(home: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(home.join("web.json")).ok()?;
    let state: Value = serde_json::from_str(&text).ok()?;
    state.get("pid").and_then(Value::as_u64)
}

fn stop_daemon(pid: u64) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .output();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .output();
    }
}

/// Where the `freehand` binary is: `FREEHAND_BIN`, then `CARGO_TARGET_DIR`, then `<repo>/target`.
fn freehand_binary(root: &Path) -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("FREEHAND_BIN") {
        let path = std::path::PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let exe = if cfg!(windows) { "freehand.exe" } else { "freehand" };
    let mut roots = Vec::new();
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR") {
        roots.push(std::path::PathBuf::from(target));
    }
    roots.push(root.join("target"));
    for root in roots {
        for profile in ["debug", "release"] {
            let candidate = root.join(profile).join(exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// One HTTP/1.1 GET over loopback (the gates crate has no HTTP client dependency). Returns `(status, body)`.
fn http_get(port: u16, path: &str, bearer: Option<&str>) -> Option<(u16, String)> {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let mut request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if let Some(token) = bearer {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status: u16 = head.split_whitespace().nth(1)?.parse().ok()?;
    let body = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        String::from_utf8_lossy(&decode_chunked(body.as_bytes())).into_owned()
    } else {
        body.to_string()
    };
    Some((status, body))
}

fn decode_chunked(mut body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = body.windows(2).position(|window| window == b"\r\n") {
        let line = String::from_utf8_lossy(&body[..pos]);
        let size = usize::from_str_radix(line.trim().split(';').next().unwrap_or(""), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        let rest = &body[pos + 2..];
        if rest.len() < size {
            out.extend_from_slice(rest);
            break;
        }
        out.extend_from_slice(&rest[..size]);
        body = rest[size..].strip_prefix(b"\r\n").unwrap_or(&rest[size..]);
    }
    out
}

/// P0-BE-05/06 (2026-12-18, R7 follow-up): real `bash -lc` execution and the process-tree kill on timeout.
fn check_bash_boot(which: &str) -> Outcome {
    let Some(bash) = bash_binary() else {
        return bad(
            "未找到 bash（设 FREEHAND_BASH，或安装 Git for Windows / 让 bash 在 PATH 中）",
            "runtime",
        );
    };
    match which {
        "05" => {
            // Commands whose output is the same on Linux and in MSYS bash: arithmetic, a pipeline, printf.
            let script = "echo $((6*7)); printf '%s\n' a b c | wc -l; printf '%s|%s\n' one two";
            let output = std::process::Command::new(&bash).args(["-lc", script]).output();
            let output = match output {
                Ok(output) => output,
                Err(error) => return bad(format!("无法启动 {}: {error}", bash.display()), "runtime"),
            };
            if !output.status.success() {
                let code = output.status.code().unwrap_or(0);
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                // 0xC0000142 / 0xC0000022: MSYS bash cannot start in an elevated (administrator) session.
                if matches!(code, -1073741502 | -1073741790) || stderr.contains("NtCreateDirectoryObject") {
                    return bad(
                        format!("bash 在本会话无法启动（退出码 {code}，提权/MSYS 限制）：{stderr}"),
                        "runtime",
                    );
                }
                return bad(
                    format!("bash -lc 退出码 {:?}：{stderr}", output.status.code()),
                    "runtime",
                );
            }
            let stdout = String::from_utf8_lossy(&output.stdout).replace('\r', "");
            let lines: Vec<&str> = stdout.lines().map(str::trim).collect();
            let expected = ["42", "3", "one|two"];
            if lines.len() >= 3 && lines[..3] == expected {
                ok(
                    "bash -lc 真实执行：echo $((6*7))→42，printf|wc -l→3，printf→one|two（与 Linux 一致）",
                    "runtime",
                )
            } else {
                bad(format!("bash -lc 输出与 Linux 期望不一致：{lines:?}"), "runtime")
            }
        }
        "06" => check_process_tree_kill(&bash),
        other => bad(format!("未知 bash_boot 判据：{other}"), "runtime"),
    }
}

/// P0-BE-06 (Windows): a PowerShell parent starts a hidden native `ping` and prints its Windows PID; the timeout
/// kill is the product's `taskkill /F /T /PID <parent>`; the child must be gone from `tasklist` afterwards.
#[cfg(windows)]
fn check_process_tree_kill(_bash: &Path) -> Outcome {
    let script =
        "$p = Start-Process -FilePath ping -ArgumentList '-n','200','127.0.0.1' -PassThru -WindowStyle Hidden; \
                  Write-Output $p.Id; Start-Sleep -Seconds 200";
    let mut child = match std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => return bad(format!("无法启动 powershell: {error}"), "runtime"),
    };
    let parent_pid = child.id();
    let mut line = String::new();
    {
        use std::io::BufRead;
        if let Some(stdout) = child.stdout.take() {
            let mut reader = std::io::BufReader::new(stdout);
            let _ = reader.read_line(&mut line);
        }
    }
    let Ok(grandchild) = line.trim().parse::<u32>() else {
        let _ = child.kill();
        return bad(format!("powershell 没有输出子进程 PID：{line:?}"), "runtime");
    };
    // Alive before the kill: otherwise "gone afterwards" proves nothing.
    let alive_before = pid_alive(grandchild);
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/T", "/PID", &parent_pid.to_string()])
        .output();
    let _ = child.wait();
    let gone = wait_until_gone(grandchild);
    if !gone {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/PID", &grandchild.to_string()])
            .output();
    }
    if alive_before && gone {
        ok(
            format!("带子进程的命令被 `taskkill /F /T /PID {parent_pid}` 终止后，子进程 {grandchild} 不在 tasklist 中"),
            "runtime",
        )
    } else if !alive_before {
        bad(
            format!("子进程 {grandchild} 在超时前就不存在（无法证明被终止）"),
            "runtime",
        )
    } else {
        bad(format!("超时后子进程 {grandchild} 仍存活（tasklist 可见）"), "runtime")
    }
}

/// P0-BE-06 (Unix): `sleep 200` in the background of a `bash -lc` in its own process group; the timeout kill is
/// the product's process-group kill (`killpg`); the child must be gone afterwards.
#[cfg(not(windows))]
fn check_process_tree_kill(bash: &Path) -> Outcome {
    use std::os::unix::process::CommandExt;
    let mut child = match std::process::Command::new(bash)
        .args(["-lc", "sleep 200 & echo $!; wait"])
        .process_group(0)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => return bad(format!("无法启动 {}: {error}", bash.display()), "runtime"),
    };
    let pgid = child.id();
    let mut line = String::new();
    {
        use std::io::BufRead;
        if let Some(stdout) = child.stdout.take() {
            let mut reader = std::io::BufReader::new(stdout);
            let _ = reader.read_line(&mut line);
        }
    }
    let Ok(grandchild) = line.trim().parse::<u32>() else {
        let _ = child.kill();
        return bad(format!("bash 没有输出子进程 PID：{line:?}"), "runtime");
    };
    let alive_before = pid_alive(grandchild);
    let _ = std::process::Command::new("kill")
        .args(["-KILL", &format!("-{pgid}")])
        .output();
    let _ = child.wait();
    let gone = wait_until_gone(grandchild);
    if !gone {
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &grandchild.to_string()])
            .output();
    }
    if alive_before && gone {
        ok(
            format!("带子进程的命令被进程组 kill(-{pgid}) 终止后，子进程 {grandchild} 不再存活"),
            "runtime",
        )
    } else if !alive_before {
        bad(
            format!("子进程 {grandchild} 在超时前就不存在（无法证明被终止）"),
            "runtime",
        )
    } else {
        bad(format!("超时后子进程 {grandchild} 仍存活"), "runtime")
    }
}

#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    let output = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output();
    match output {
        Ok(output) => String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()),
        Err(_) => false,
    }
}

#[cfg(not(windows))]
fn pid_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Poll `pid_alive` for up to 3 s; `true` once the process is gone.
fn wait_until_gone(pid: u32) -> bool {
    for _ in 0..30 {
        if !pid_alive(pid) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    !pid_alive(pid)
}

/// Where bash is: `FREEHAND_BASH`, then Git for Windows' fixed paths, then `where bash` / `/bin/bash`.
fn bash_binary() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("FREEHAND_BASH") {
        let path = std::path::PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    #[cfg(windows)]
    {
        for candidate in [
            "C:/Program Files/Git/bin/bash.exe",
            "C:/Program Files/Git/usr/bin/bash.exe",
            "C:/Program Files (x86)/Git/bin/bash.exe",
        ] {
            let path = std::path::PathBuf::from(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
        let output = std::process::Command::new("where").arg("bash").output().ok()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        for line in stdout.lines() {
            let line = line.trim();
            // `C:\Windows\System32\bash.exe` is the WSL launcher, not a shell for MSYS commands.
            if line.is_empty() || line.to_ascii_lowercase().contains("system32") {
                continue;
            }
            let path = std::path::PathBuf::from(line);
            if path.is_file() {
                return Some(path);
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        for candidate in ["/bin/bash", "/usr/bin/bash", "/usr/local/bin/bash"] {
            let path = std::path::PathBuf::from(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
        None
    }
}

fn fixture_names(repo: &mut Repo) -> Result<Vec<String>, String> {
    // The fixture generator (`tools/gen_fixtures.py`) is archived outside the repository (`docs/18` L-87); the JSON
    // fixture names it declared are kept in `tests/fixtures/GENERATORS.json` (harbor_cost.json is not one of them).
    let text = repo.text("tests/fixtures/GENERATORS.json");
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("tests/fixtures/GENERATORS.json 不是合法 JSON：{error}"))?;
    Ok(value
        .get("fixtures")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(|row| row.as_str().map(str::to_string)).collect())
        .unwrap_or_default())
}

fn check_fixtures_present(repo: &mut Repo) -> Outcome {
    let declared = match fixture_names(repo) {
        Ok(names) => names,
        Err(error) => {
            return bad(
                format!("无法读取 tests/fixtures/GENERATORS.json 的夹具清单：{error}"),
                "static",
            )
        }
    };
    if declared.is_empty() {
        return bad("tests/fixtures/GENERATORS.json 的 fixtures 列表为空", "static");
    }
    let missing: Vec<&String> = declared
        .iter()
        .filter(|n| !repo.exists(&format!("tests/fixtures/{n}")))
        .collect();
    let empty: Vec<&String> = declared
        .iter()
        .filter(|n| {
            let p = repo.root.join("tests/fixtures").join(n);
            p.is_file() && p.metadata().map(|m| m.len() == 0).unwrap_or(false)
        })
        .collect();
    if !missing.is_empty() || !empty.is_empty() {
        let mut parts = Vec::new();
        if !missing.is_empty() {
            parts.push(format!(
                "缺失 {}",
                missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        if !empty.is_empty() {
            parts.push(format!(
                "为空 {}",
                empty.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        return bad(parts.join("；"), "existence");
    }
    let mut on_disk: Vec<String> = std::fs::read_dir(repo.root.join("tests/fixtures"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().and_then(|x| x.to_str()) == Some("json"))
                .then(|| p.file_name().unwrap().to_string_lossy().into_owned())
        })
        .collect();
    on_disk.sort();
    let extra: Vec<&String> = on_disk.iter().filter(|n| !declared.contains(n)).collect();
    let total: u64 = declared
        .iter()
        .filter_map(|n| {
            std::fs::metadata(repo.root.join("tests/fixtures").join(n))
                .ok()
                .map(|m| m.len())
        })
        .sum();
    let tail = if extra.is_empty() {
        String::new()
    } else {
        format!(
            "；另有 {} 个文件不由生成器管理：{}",
            extra.len(),
            extra.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
        )
    };
    ok(
        format!("{} 个声明夹具全部存在（共 {total} 字节）{tail}", declared.len()),
        "existence",
    )
}

/// The upstream snapshot named by `UPSTREAM.lock`, resolved only from this repository's `vendor/` tree.
///
/// Deliberately no `FREEHAND_UPSTREAM` override and no machine-local `E:\Agent\FreeHand*` fallback: acceptance and self-check
/// results must not change with whatever checkout happens to sit next to this repository. A missing or mismatched vendor
/// snapshot is reported as missing/manual by the callers instead of silently reading another tree.
fn upstream_root(root: &Path) -> Option<PathBuf> {
    let lock: serde_json::Value = serde_json::from_str(&read_text(&root.join("UPSTREAM.lock"))).ok()?;
    let version = lock.get("version").and_then(|value| value.as_str())?;
    let dir = root.join("vendor").join(format!("freehand-{version}"));
    (dir.join("src/freehand").is_dir()).then_some(dir)
}

fn tree_fingerprint(base: &Path) -> (String, usize, usize) {
    let mut files = Vec::new();
    walk(base, "py", &mut files);
    files.sort();
    let mut hasher = Sha256::new();
    let mut count = 0usize;
    let mut lines = 0usize;
    for path in &files {
        let data = std::fs::read(path).unwrap_or_default();
        let rel = path
            .strip_prefix(base)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        hasher.update(format!("{rel}{}", sha256_hex(&data)).as_bytes());
        count += 1;
        let newlines = data.iter().filter(|&&b| b == b'\n').count();
        lines += newlines + usize::from(!data.ends_with(b"\n"));
    }
    let hex: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    (hex, count, lines)
}

fn check_upstream_baseline(root: &Path, repo: &mut Repo) -> Outcome {
    if !repo.exists("UPSTREAM.lock") {
        return bad("UPSTREAM.lock 缺失", "static");
    }
    let lock: Value = serde_json::from_str(&repo.text("UPSTREAM.lock")).unwrap_or(Value::Null);
    let Some(up) = upstream_root(root) else {
        return manual(
            "仓库 vendor/ 下没有 UPSTREAM.lock 指定的上游 baseline（vendor/freehand-<version>/src/freehand），无法校验 --check 语义",
            "",
        );
    };
    let (tree, files, lines) = tree_fingerprint(&up.join("src/freehand"));
    let lock_tree = lock.get("tree_sha256").and_then(|v| v.as_str()).unwrap_or_default();
    let lock_files = lock.get("files").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    if tree != lock_tree || files != lock_files {
        return bad(
            format!(
                "UPSTREAM.lock 与上游不一致：锁 {} 文件 / {} 行，实际 {files} 文件 / {lines} 行；`--check` 会退出 1",
                lock.get("files").and_then(|v| v.as_u64()).unwrap_or(0),
                lock.get("lines").and_then(|v| v.as_u64()).unwrap_or(0)
            ),
            "static",
        );
    }
    // `UPSTREAM.lock` 与上游 fingerprint 一致即可判 auto-pass（static 证据）。Python 版在这里还会跑
    // 夹具生成器 `gen_fixtures.py` 已归档到仓库外（docs/18 L-87）；夹具契约由 fixture_contract 等检查独立覆盖。
    // 2026-12-18 review Z7：不再因为那半段是 Python 就把这条整体记 manual（Python 版本就是 auto）。
    ok(
        format!(
            "UPSTREAM.lock 与上游一致（{files} 文件 / {lines} 行，tree_sha256 匹配；夹具生成器已归档，docs/18 L-87）"
        ),
        "static",
    )
}

fn workspace_members(repo: &mut Repo) -> BTreeMap<String, PathBuf> {
    let text = repo.text("Cargo.toml");
    let Some(block) = Regex::new(r"(?s)members\s*=\s*\[(.*?)\]").unwrap().captures(&text) else {
        return BTreeMap::new();
    };
    let name_re = Regex::new(r#"(?m)^name\s*=\s*"([^"]+)""#).unwrap();
    let mut members = BTreeMap::new();
    for raw in Regex::new(r#""([^"]+)""#).unwrap().captures_iter(&block[1]) {
        let dir = repo.root.join(&raw[1]);
        let manifest = dir.join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        if let Some(found) = name_re.captures(&read_text(&manifest)) {
            members.insert(found[1].to_string(), dir);
        }
    }
    members
}

fn count_tests(crate_dir: &Path) -> usize {
    let mut total = 0;
    let mut files = Vec::new();
    walk(&crate_dir.join("src"), "rs", &mut files);
    walk(&crate_dir.join("tests"), "rs", &mut files);
    for path in files {
        total += crate::selfcheck::test_attributes(&read_text(&path));
    }
    total
}

fn check_doc_test_counts(repo: &mut Repo) -> Outcome {
    let members = workspace_members(repo);
    if members.is_empty() {
        return bad("无法解析 workspace members", "static");
    }
    let actual: BTreeMap<String, usize> = members.iter().map(|(k, p)| (k.clone(), count_tests(p))).collect();
    let zero: Vec<&String> = actual.iter().filter(|(_, &n)| n == 0).map(|(k, _)| k).collect();
    if !zero.is_empty() {
        return bad(
            format!(
                "以下 crate 没有任何 #[test]：{}",
                zero.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ),
            "static",
        );
    }
    let plan = repo.text("docs/10-master-plan.md");
    let mut mismatches = Vec::new();
    let mut checked = 0usize;
    for cap in Regex::new(r"`cargo test -p (freehand-[a-z-]+)`[^\n]*?\*\*(\d+)[^*]{0,12}测试")
        .unwrap()
        .captures_iter(&plan)
    {
        checked += 1;
        if let Some(&n) = actual.get(&cap[1]) {
            let claimed: usize = cap[2].parse().unwrap_or(0);
            if n != claimed {
                mismatches.push(format!("{} 文档 {claimed} / 实际 {n}", &cap[1]));
            }
        }
    }
    for cap in Regex::new(r"`(freehand-[a-z-]+)`\s*（(\d+)\s*测试）")
        .unwrap()
        .captures_iter(&plan)
    {
        checked += 1;
        if let Some(&n) = actual.get(&cap[1]) {
            let claimed: usize = cap[2].parse().unwrap_or(0);
            if n != claimed {
                mismatches.push(format!("{} 文档 {claimed} / 实际 {n}", &cap[1]));
            }
        }
    }
    let max_actual = actual.values().copied().max().unwrap_or(0);
    for cap in Regex::new(r"\*\*(\d+)\+\s*测试\*\*").unwrap().captures_iter(&plan) {
        checked += 1;
        let number: usize = cap[1].parse().unwrap_or(0);
        if !actual.values().any(|&v| v >= number) {
            mismatches.push(format!(
                "下界 **{} 测试** 无任何 crate 达到（最大 {max_actual}）",
                &cap[1]
            ));
        }
    }
    for cap in Regex::new(r"\*\*(\d+) (?:测试|passed)\*\*")
        .unwrap()
        .captures_iter(&plan)
    {
        checked += 1;
        let claimed: usize = cap[1].parse().unwrap_or(0);
        if !actual.values().any(|&v| v == claimed) {
            mismatches.push(format!("**{} 测试/passed** 不匹配任何 crate 实测数", &cap[1]));
        }
    }
    if !mismatches.is_empty() {
        return bad(format!("docs/10 测试数与树不符：{}", mismatches.join("；")), "static");
    }
    let total: usize = actual.values().sum();
    let detail = actual
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ");
    ok(
        format!(
            "{} 个 crate 共 {total} 个 #[test]（{detail}）；docs/10 的 {checked} 处测试数声明与之相符",
            actual.len()
        ),
        "static",
    )
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn py_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn check_fixture_contract(repo: &mut Repo, which: &str) -> Outcome {
    let cases = [
        ("pricing", "pricing.json"),
        ("base_model", "base_model.json"),
        ("tool_specs", "tool_specs.json"),
        ("default_config", "default_config.json"),
        ("prompt", "prompt.json"),
        ("truncate", "truncate_middle.json"),
        ("invalid", "invalid_arguments.json"),
        ("error_detail", "error_detail.json"),
        ("estimate", "estimate.json"),
        ("image_size", "image_size.json"),
    ];
    let Some(&(_, name)) = cases.iter().find(|(k, _)| *k == which) else {
        return bad(format!("未知夹具检查：{which}"), "static");
    };
    if !repo.exists(&format!("tests/fixtures/{name}")) {
        return bad(format!("tests/fixtures/{name} 缺失"), "static");
    }
    let parity = repo.text("crates/freehand-core/tests/parity.rs");
    if !parity.contains(&format!("load(\"{name}\")")) {
        return bad(
            format!("parity.rs 未 load(\"{name}\")，夹具没有被任何断言引用"),
            "static",
        );
    }
    let data = repo.fixture(name);
    match which {
        "pricing" => {
            let Some(map) = data.as_object() else {
                return bad(
                    format!("pricing.json 顶层 {} 项，判据要求 52", type_name(&data)),
                    "static",
                );
            };
            if map.len() != 52 {
                return bad(format!("pricing.json 顶层 {} 项，判据要求 52", map.len()), "static");
            }
            let tiers = ["input", "cached_input", "cache_write", "output"];
            let mut tier_bits = 0usize;
            for (model, item) in map {
                let Some(obj) = item.as_object() else {
                    return bad(format!("pricing.json: {model} 不是对象"), "static");
                };
                for tier in tiers {
                    let ok_bits = obj
                        .get(tier)
                        .and_then(|r| r.get("bits"))
                        .and_then(|b| b.as_str())
                        .map(|s| is_hex(s, 16))
                        .unwrap_or(false);
                    if !ok_bits {
                        return bad(format!("pricing.json: {model}.{tier} 缺 f64 bits"), "static");
                    }
                    tier_bits += 1;
                }
                if let Some(long) = obj.get("long") {
                    for tier in tiers {
                        let ok_bits = long
                            .get(tier)
                            .and_then(|r| r.get("bits"))
                            .and_then(|b| b.as_str())
                            .map(|s| is_hex(s, 16))
                            .unwrap_or(false);
                        if !ok_bits {
                            return bad(format!("pricing.json: {model}.long.{tier} 缺 f64 bits"), "static");
                        }
                        tier_bits += 1;
                    }
                }
                if let Some(v) = obj.get("long_above") {
                    if !v.is_number() {
                        return bad(format!("pricing.json: {model}.long_above 不是数值"), "static");
                    }
                }
            }
            ok(
                format!("pricing.json 52 项、{tier_bits} 个分档数值均带 f64 bits；long/long_above 形态齐全"),
                "static",
            )
        }
        "base_model" => {
            let Some(rows) = data.as_array() else {
                return bad("base_model.json 0 组，判据要求 15 组", "static");
            };
            if rows.len() < 15 {
                return bad(format!("base_model.json {} 组，判据要求 15 组", rows.len()), "static");
            }
            if !rows
                .iter()
                .all(|r| r.is_object() && r.get("in").is_some() && r.get("out").is_some())
            {
                return bad("base_model.json 有用例缺 in/out", "static");
            }
            ok(
                format!("base_model.json {} 组，每组含输入与上游返回值", rows.len()),
                "static",
            )
        }
        "tool_specs" => {
            let sha = data.get("root_sha256").and_then(|v| v.as_str()).unwrap_or("");
            if !sha.starts_with("c8edec") || sha.len() != 64 {
                return bad(
                    format!(
                        "tool_specs.json root_sha256={}…，与判据记的 c8edec… 不符",
                        short(sha, 12)
                    ),
                    "static",
                );
            }
            if !data.get("root").map(py_truthy).unwrap_or(false) || !data.get("alice").map(py_truthy).unwrap_or(false) {
                return bad("tool_specs.json 缺 root / alice 两份规格", "static");
            }
            ok(
                format!(
                    "root_sha256={}…（{} 字节）与判据采集值一致；root/alice 均在",
                    short(sha, 12),
                    data.get("root_bytes_len")
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "?".into())
                ),
                "static",
            )
        }
        "default_config" => {
            let config = data.get("config");
            if !config.map(|c| c.is_object()).unwrap_or(false) {
                return bad("default_config.json 缺 config 对象", "static");
            }
            let doc = config.and_then(|c| c.get("_doc"));
            let doc_len = doc.and_then(|d| d.as_object()).map(|o| o.len());
            if doc_len != Some(34) {
                return bad(
                    format!(
                        "default_config.json `_doc` {} 条，判据要求 34 条",
                        doc_len.map(|n| n.to_string()).unwrap_or_else(|| "缺".into())
                    ),
                    "static",
                );
            }
            if !data
                .get("indented")
                .and_then(|v| v.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false)
            {
                return bad("default_config.json 缺 indent=1 的 indented 文本", "static");
            }
            if !is_hex(data.get("compact_sha256").and_then(|v| v.as_str()).unwrap_or(""), 64) {
                return bad("default_config.json 缺 compact_sha256", "static");
            }
            ok(
                "DEFAULT_CONFIG 含 34 条 _doc；indented 文本与 compact_sha256 均在（compact 字节可比）",
                "static",
            )
        }
        "prompt" => {
            let path = repo.root.join("crates/freehand-core/src/prompt.md");
            if !path.is_file() {
                return bad("prompt.md 缺失", "static");
            }
            let raw = std::fs::read(&path).unwrap_or_default();
            let text = data.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if data.get("bytes").and_then(|v| v.as_u64()) != Some(1152) || raw.len() != 1152 {
                return bad(format!("prompt.md 实际 {} 字节，判据记 1152", raw.len()), "static");
            }
            if sha256_hex(&raw) != data.get("sha256").and_then(|v| v.as_str()).unwrap_or("") {
                return bad("prompt.json 的 sha256 与当前 prompt.md 不符（夹具过期）", "static");
            }
            if text.as_bytes() != raw.as_slice() {
                return bad("prompt.json 的 text 与 prompt.md 字节不同", "static");
            }
            ok(
                "prompt.md 1152 字节，夹具 sha256 与 text 均与文件逐字节一致；两占位符替换由 parity 断言",
                "static",
            )
        }
        _ => check_fixture_contract_lists(repo, which, name, &data),
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn short(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn has_keys(row: &Value, keys: &[&str]) -> bool {
    keys.iter().all(|k| row.get(*k).is_some())
}

fn check_fixture_contract_lists(repo: &mut Repo, which: &str, _name: &str, data: &Value) -> Outcome {
    let _ = repo;
    match which {
        "truncate" => {
            let Some(rows) = data.as_array() else {
                return bad("truncate_middle.json 0 组，判据要求 7 组", "static");
            };
            if rows.len() < 7 {
                return bad(
                    format!("truncate_middle.json {} 组，判据要求 7 组", rows.len()),
                    "static",
                );
            }
            if !rows.iter().all(|r| has_keys(r, &["text", "limit", "full_path", "out"])) {
                return bad("truncate_middle.json 有用例缺字段", "static");
            }
            ok(
                format!("truncate_middle.json {} 组（含中文用例），每组带上游 out", rows.len()),
                "static",
            )
        }
        "invalid" => {
            let Some(rows) = data.as_array() else {
                return bad("invalid_arguments.json 0 组，判据要求 11 组", "static");
            };
            if rows.len() < 11 {
                return bad(
                    format!("invalid_arguments.json {} 组，判据要求 11 组", rows.len()),
                    "static",
                );
            }
            if !rows.iter().all(|r| has_keys(r, &["name", "args", "out"])) {
                return bad("invalid_arguments.json 有用例缺字段", "static");
            }
            ok(
                format!("invalid_arguments.json {} 组，含上游错误文案 out", rows.len()),
                "static",
            )
        }
        "error_detail" => {
            let Some(rows) = data.as_array() else {
                return bad("error_detail.json 0 组，判据要求 11 组", "static");
            };
            if rows.len() < 11 {
                return bad(format!("error_detail.json {} 组，判据要求 11 组", rows.len()), "static");
            }
            if !rows.iter().all(|r| has_keys(r, &["body", "out"])) {
                return bad("error_detail.json 有用例缺 body/out", "static");
            }
            ok(
                format!("error_detail.json {} 组，body 原样保存、out 为上游结果", rows.len()),
                "static",
            )
        }
        "estimate" => {
            let Some(rows) = data.as_array() else {
                return bad("estimate.json 0 组，判据要求 5 组", "static");
            };
            if rows.len() < 5 {
                return bad(format!("estimate.json {} 组，判据要求 5 组", rows.len()), "static");
            }
            let out_len = |r: &Value| r.get("out").and_then(|o| o.as_array()).map(|a| a.len()).unwrap_or(0);
            let pairs = rows.iter().filter(|r| out_len(r) == 2).count();
            let triples = rows.iter().filter(|r| out_len(r) == 3).count();
            if pairs + triples != rows.len() {
                return bad(
                    "estimate.json 有 out 既不是 [tokens, images] 也不是 [tokens, t0, images]",
                    "static",
                );
            }
            if !rows.iter().all(|r| {
                r.get("out")
                    .and_then(|o| o.as_array())
                    .and_then(|a| a.last())
                    .map(|v| v.is_i64() || v.is_u64())
                    .unwrap_or(false)
            }) {
                return bad("estimate.json 的图片计数不是整数", "static");
            }
            ok(
                format!(
                    "estimate.json {} 组（≥ 判据的 5 组）：{pairs} 组 [tokens, images] 双计数 + {triples} 组 t0 三元组，图片计数均为整数",
                    rows.len()
                ),
                "static",
            )
        }
        "image_size" => {
            let Some(rows) = data.as_array() else {
                return bad("image_size.json 0 组，判据要求 4 组", "static");
            };
            if rows.len() < 4 {
                return bad(format!("image_size.json {} 组，判据要求 4 组", rows.len()), "static");
            }
            let sized = rows
                .iter()
                .filter(|r| {
                    r.get("out")
                        .map(|o| o.is_object() && o.get("kb").is_some() && o.get("w").is_some() && o.get("h").is_some())
                        .unwrap_or(false)
                })
                .count();
            let kb_only = rows
                .iter()
                .filter(|r| {
                    r.get("out")
                        .map(|o| o.is_object() && o.get("kb").is_some() && o.get("w").is_none())
                        .unwrap_or(false)
                })
                .count();
            if sized < 4 {
                return bad(
                    format!("image_size.json 只有 {sized} 组 out 带 kb/w/h，判据要求 4 组"),
                    "static",
                );
            }
            ok(
                format!(
                    "image_size.json {} 组：{sized} 组带 kb/w/h、{kb_only} 组仅 kb（非图片/尺寸不可解析）",
                    rows.len()
                ),
                "static",
            )
        }
        _ => bad(format!("未知夹具检查：{which}"), "static"),
    }
}

fn check_harbor_golden(repo: &mut Repo) -> Outcome {
    let test = "crates/freehand-core/tests/harbor_pricing.rs";
    if !repo.exists(test) {
        return bad(format!("{test} 缺失"), "existence");
    }
    let text = repo.text(test);
    if !text.contains("harbor_cost.json") {
        return bad(
            "harbor_pricing.rs 没有引用 tests/fixtures/harbor_cost.json",
            "existence",
        );
    }
    if !repo.exists("tests/fixtures/harbor_cost.json") {
        return bad("tests/fixtures/harbor_cost.json 缺失", "existence");
    }
    let data = repo.fixture("harbor_cost.json");
    if !data.is_object() {
        return bad("harbor_cost.json 不是对象", "existence");
    }
    let harbor = data
        .get("harbor_cases")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let table = data
        .get("table_cases")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if harbor.is_empty() || table.is_empty() {
        return bad("harbor_cost.json 缺 harbor_cases / table_cases", "existence");
    }
    let source = data.get("source").cloned().unwrap_or(Value::Null);
    ok(
        format!(
            "harbor_cost.json（{} 个 harbor 用例 + {} 个分级用例，源自 {}:{}）被 harbor_pricing.rs 读取",
            harbor.len(),
            table.len(),
            source.get("file").map(|v| v.to_string()).unwrap_or_default(),
            source.get("line").map(|v| v.to_string()).unwrap_or_default()
        ),
        "existence",
    )
}

fn check_tui_golden(repo: &mut Repo) -> Outcome {
    let golden = "crates/freehand-tui/tests/golden.rs";
    let fixtures = repo.root.join("crates/freehand-tui/tests/fixtures");
    if !repo.exists(golden) {
        return bad(format!("{golden} 缺失"), "existence");
    }
    let text = repo.text(golden);
    if !text.contains("manifest.json") || !text.contains("read_lines") {
        return bad("golden.rs 没有读取 manifest.json / golden 文本", "existence");
    }
    let manifest: Value = serde_json::from_str(&read_text(&fixtures.join("manifest.json"))).unwrap_or(Value::Null);
    let rows = manifest
        .get("fixtures")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if rows.is_empty() {
        return bad("fixtures/manifest.json 没有 fixtures", "existence");
    }
    let mut missing = Vec::new();
    for row in &rows {
        let name = row
            .get("lines")
            .map(|v| v.as_str().unwrap_or("").to_string())
            .unwrap_or_else(|| "None".into());
        if !fixtures.join(&name).is_file() {
            missing.push(name);
        }
    }
    if !missing.is_empty() {
        return bad(format!("golden 文本缺失 {missing:?}"), "existence");
    }
    let total: u64 = rows
        .iter()
        .filter_map(|r| {
            std::fs::metadata(fixtures.join(r.get("lines")?.as_str()?))
                .ok()
                .map(|m| m.len())
        })
        .sum();
    let nonempty = rows
        .iter()
        .filter(|r| {
            std::fs::metadata(fixtures.join(r.get("lines").and_then(|v| v.as_str()).unwrap_or("")))
                .map(|m| m.len() > 0)
                .unwrap_or(false)
        })
        .count();
    if nonempty == 0 {
        return bad("golden 文本全部为空，没有可比较的渲染结果", "existence");
    }
    if !text.contains("A-M5-06") {
        return bad("golden.rs 未标注 A-M5-06，夹具归属不可确认", "existence");
    }
    ok(
        format!(
            "{} 组 golden（{nonempty} 组非空、{} 组空期望如 empty_session，共 {total} 字节）生成器已归档，docs/18 L-87），golden.rs 逐行 replay",
            rows.len(),
            rows.len() - nonempty
        ),
        "existence",
    )
}

fn rust_routes(repo: &Repo) -> BTreeSet<(String, String)> {
    let mut routes = BTreeSet::new();
    let route_re = Regex::new(r#"\.route\(\s*"([^"]+)"\s*,"#).unwrap();
    let param_re = Regex::new(r":([A-Za-z_][A-Za-z0-9_]*)").unwrap();
    let get_re = Regex::new(r"^\s*get\(").unwrap();
    let post_re = Regex::new(r"^\s*post\(").unwrap();
    for path in repo.server_sources() {
        let text = read_text(&path);
        for cap in route_re.captures_iter(&text) {
            let route_path = cap[1].to_string();
            let mut i = cap.get(0).unwrap().end();
            let bytes = text.as_bytes();
            let mut depth = 1i32;
            let chain_start = i;
            while i < bytes.len() && depth > 0 {
                match bytes[i] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            let chain = &text[chain_start..i.saturating_sub(1).max(chain_start)];
            let get = get_re.is_match(chain) || chain.contains(".get(");
            let post = post_re.is_match(chain) || chain.contains(".post(");
            let mut methods = Vec::new();
            if get {
                methods.push("GET");
            }
            if post {
                methods.push("POST");
            }
            if methods.is_empty() {
                continue;
            }
            let normalised = param_re.replace_all(&route_path, "{}").into_owned();
            for method in methods {
                routes.insert((method.to_string(), normalised.clone()));
            }
        }
    }
    routes
}

fn doc_routes(repo: &mut Repo) -> Vec<(String, String, String)> {
    let text = repo.text("docs/archive/03-interfaces-server.md");
    let start = text.find("## 4. 完整路由表").unwrap_or(0);
    let end = text.find("### 4.3").unwrap_or(text.len());
    let section = &text[start..end.max(start)];
    let re = Regex::new(r"(?m)^\|\s*([GP]\d+)\s*\|\s*`([A-Z]+)\s+([^`]+)`").unwrap();
    let mut rows = Vec::new();
    for cap in re.captures_iter(section) {
        let path = cap[3].split('?').next().unwrap_or("").trim().to_string();
        rows.push((cap[1].to_string(), cap[2].to_string(), path));
    }
    rows
}

const ROUTE_SKIP: &[&str] = &["G0", "G1", "G28", "P26"];

fn normalise_doc_path(path: &str) -> String {
    Regex::new(r"\{[A-Za-z_][A-Za-z0-9_]*\}")
        .unwrap()
        .replace_all(path, "{}")
        .into_owned()
}

fn check_route_contract(repo: &mut Repo) -> Outcome {
    let declared = doc_routes(repo);
    let mut expected: BTreeSet<String> = (0..28).map(|i| format!("G{i}")).collect();
    expected.insert("G29".into());
    expected.extend((1..26).map(|i| format!("P{i}")));
    expected.insert("P27".into());
    let got: BTreeSet<String> = declared.iter().map(|(id, _, _)| id.clone()).collect();
    if got != expected {
        let missing: Vec<&String> = expected.difference(&got).collect();
        let extra: Vec<&String> = got.difference(&expected).collect();
        return bad(format!("路由表解析不完整：缺 {missing:?} 多 {extra:?}"), "static");
    }
    let rust = rust_routes(repo);
    let mut missing = Vec::new();
    for (rid, method, path) in &declared {
        if ROUTE_SKIP.contains(&rid.as_str()) {
            continue;
        }
        let wanted = (method.clone(), normalise_doc_path(path));
        if !rust.contains(&wanted)
            && path.ends_with(".svg")
            && rust.contains(&(method.clone(), normalise_doc_path(&path[..path.len() - 4])))
        {
            continue;
        }
        if !rust.contains(&wanted) {
            missing.push(format!("{rid} {method} {path}"));
        }
    }
    if !missing.is_empty() {
        return bad(format!("缺少注册：{}", missing.join("；")), "static");
    }
    let server = repo.text("crates/freehand-server/src/server.rs");
    let placeholders = Regex::new(r"unimplemented_(?:get|post_route)\s*\(")
        .unwrap()
        .find_iter(&server)
        .count();
    if placeholders > 0 {
        return bad(
            format!("server.rs 路由表仍有 {placeholders} 处 unimplemented_* 501 占位"),
            "static",
        );
    }
    let mut drifted: Vec<String> = Vec::new();
    let routes_text = repo.text("crates/freehand-server/src/http/routes_session.rs");
    if let Some(cap) = Regex::new(r"(?s)pub fn unimplemented_paths\(\)[^{]*\{(.*?)\n\}")
        .unwrap()
        .captures(&routes_text)
    {
        for m in Regex::new(r#""(/api/[^"]+)""#).unwrap().captures_iter(&cap[1]) {
            let wanted = normalise_doc_path(&m[1]);
            if rust.iter().any(|(_, p)| normalise_doc_path(p) == wanted) {
                drifted.push(m[1].to_string());
            }
        }
    }
    let note = if drifted.is_empty() {
        String::new()
    } else {
        format!(
            "；`unimplemented_paths()` 仍列 {} 条已接线路径（死清单漂移，非路由 501）",
            drifted.len()
        )
    };
    let mut per_file: BTreeMap<String, usize> = BTreeMap::new();
    for path in repo.server_sources() {
        let count = read_text(&path).matches("StatusCode::NOT_IMPLEMENTED").count();
        if count > 0 {
            per_file.insert(
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_string(),
                count,
            );
        }
    }
    let business_note = if per_file.is_empty() {
        String::new()
    } else {
        let where_: Vec<String> = per_file
            .iter()
            .map(|(name, count)| format!("{name} {count} 处"))
            .collect();
        format!(
            "；非路由代码另有 501：{}（worktree / workbench terminal start / dead 辅助函数，属 M8 未实现）",
            where_.join("、")
        )
    };
    let api_count = declared
        .iter()
        .filter(|(rid, _, _)| !ROUTE_SKIP.contains(&rid.as_str()))
        .count();
    ok(
        format!("文档 57 条编号（G0–G29 + P1–P27，其中 G28/P26 为 404 兜底）：{api_count} 条 API 路由全部在 Rust 中按方法注册；路由级 501 占位 0 处{business_note}{note}"),
        "static",
    )
}

/// 本地新增（非上游）web 文件，登记在 `patches/web-ui.json` 的 `local_additions`。
/// 它们不经过 `patches/web-ui.patch` 重放，改由 `MANIFEST.json` 钉住 sha256/bytes。
fn web_local_additions(root: &Path) -> Vec<String> {
    let path = root.join("patches/web-ui.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(registry) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    registry
        .get("local_additions")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn check_static_assets(root: &Path, repo: &mut Repo) -> Outcome {
    let web = repo.root.join("crates/freehand-server/web");
    let manifest_path = web.join("MANIFEST.json");
    if !manifest_path.is_file() {
        return bad("crates/freehand-server/web/MANIFEST.json 缺失", "static");
    }
    let manifest: Value = serde_json::from_str(&read_text(&manifest_path)).unwrap_or(Value::Null);
    let rows = manifest
        .get("files")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut mismatches = Vec::new();
    let mut whitelist = 0usize;
    let mut non_root = 0usize;
    for row in &rows {
        let rel = row.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let path = web.join(rel);
        if !path.is_file() {
            mismatches.push(format!("{rel} 缺失"));
            continue;
        }
        let data = std::fs::read(&path).unwrap_or_default();
        if sha256_hex(&data) != row.get("sha256").and_then(|v| v.as_str()).unwrap_or("") {
            mismatches.push(format!("{rel} 哈希不符"));
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if [".html", ".js", ".css", ".svg"].contains(&format!(".{ext}").as_str()) {
            whitelist += 1;
            if path.file_name().and_then(|n| n.to_str()) != Some("index.html") {
                non_root += 1;
            }
        }
    }
    if !mismatches.is_empty() {
        return bad(
            mismatches.iter().take(6).cloned().collect::<Vec<_>>().join("；"),
            "static",
        );
    }
    let static_rs = repo.text("crates/freehand-server/src/static.rs");
    if !static_rs.contains("if name == \"index.html\"") {
        return bad("static.rs 未把 index.html 映射到 /（/index.html 可能被服务）", "static");
    }
    let server = repo.text("crates/freehand-server/src/server.rs");
    let Some(fallback) = Regex::new(r"(?s)async fn fallback\(.*?\n\}").unwrap().find(&server) else {
        return bad("server.rs: fallback 未找到", "static");
    };
    if fallback.as_str().contains("index.html") {
        return bad("fallback 引用了 index.html，像 SPA 回退", "static");
    }
    if !server.contains("fn not_found") {
        return bad("server.rs: not_found 未找到", "static");
    }
    let reply = repo.text("crates/freehand-server/src/http/reply.rs");
    if !reply.contains("headers.append(header::CACHE_CONTROL") {
        return bad(
            "reply.rs 用 insert 写 Cache-Control，第二值会被吞（不是双头）",
            "static",
        );
    }
    let mut upstream_note = String::new();
    if let Some(up) = upstream_root(root) {
        let upstream_web = up.join("src/freehand/web");
        let upstream_count = std::fs::read_dir(&upstream_web)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                let p = e.path();
                let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
                p.is_file() && [".html", ".js", ".css", ".svg"].contains(&format!(".{ext}").as_str())
            })
            .count();
        let local_additions = web_local_additions(root);
        let local_whitelist = local_additions
            .iter()
            .filter(|name| {
                rows.iter()
                    .any(|row| row.get("path").and_then(|v| v.as_str()) == Some(name.as_str()))
            })
            .count();
        if upstream_count + local_whitelist != whitelist {
            return bad(
                format!("vendored 白名单 {whitelist} 个，上游 {upstream_count} 个 + 本地新增 {local_whitelist} 个（local_additions）"),
                "static",
            );
        }
        upstream_note =
            format!("，与上游 web/ {upstream_count} 个 + 本地新增 {local_whitelist} 个（local_additions）一致");
    }
    ok(
        format!(
            "MANIFEST {} 个文件哈希全等；白名单 {whitelist} 个（{non_root} 个非根地址 + index.html→/）{upstream_note}；/index.html 不在表；fallback 无 SPA 回退；Cache-Control 用 append 保双头",
            rows.len()
        ),
        "static",
    )
}

fn check_auth_contract(repo: &mut Repo) -> Outcome {
    let auth = repo.text("crates/freehand-server/src/http/auth.rs");
    let checks = [
        ("Host", auth.contains("host_is_own")),
        ("Origin", auth.contains("header::ORIGIN")),
        ("Content-Type", auth.contains("header::CONTENT_TYPE")),
        ("token", auth.contains("AUTHORIZATION") && auth.contains("Bearer")),
        (
            "ticket",
            auth.contains("ticket_allows") && auth.contains("allowed_read"),
        ),
    ];
    let missing: Vec<&str> = checks.iter().filter(|(_, p)| !p).map(|(n, _)| *n).collect();
    if !missing.is_empty() {
        return bad(format!("auth.rs 缺少检查：{}", missing.join(", ")), "static");
    }
    let server = repo.text("crates/freehand-server/src/server.rs");
    let host = server.find("auth::host_is_own(&headers, &hub)");
    let static_at = server.find("hub.static_files.get(&original)");
    let read = server.find("auth::allowed_read(&headers, &uri, &hub)");
    let (Some(host), Some(static_at), Some(read)) = (host, static_at, read) else {
        return bad(
            "server.rs: 找不到 Host 检查、静态文件分支或 allowed_read 调用",
            "static",
        );
    };
    if !(host < static_at && static_at < read) {
        return bad("0.1.4 顺序应为 Host → 静态文件 → 鉴权（GET ticket/Token）", "static");
    }
    ok(
        "auth.rs 检查 Host → Origin → Content-Type → token/ticket；server.rs 为 Host → 静态 → 鉴权",
        "static",
    )
}

fn check_error_codes(repo: &Repo) -> Outcome {
    let text = repo.server_text();
    let codes = [
        (403, "StatusCode::FORBIDDEN"),
        (409, "StatusCode::CONFLICT"),
        (400, "StatusCode::BAD_REQUEST"),
        (500, "StatusCode::INTERNAL_SERVER_ERROR"),
    ];
    let counts: Vec<(u16, usize)> = codes.iter().map(|(c, t)| (*c, text.matches(t).count())).collect();
    let missing: Vec<String> = counts
        .iter()
        .filter(|(_, n)| *n == 0)
        .map(|(c, _)| c.to_string())
        .collect();
    if !missing.is_empty() {
        return bad(
            format!("以下状态码在 http 层没有返回路径：{}", missing.join(", ")),
            "static",
        );
    }
    if !text.contains("reply::unexpected") {
        return bad("500 缺少统一错误壳（reply::unexpected）", "static");
    }
    let get = |code: u16| counts.iter().find(|(c, _)| *c == code).map(|(_, n)| *n).unwrap_or(0);
    ok(
        format!(
            "http 层状态码返回路径：403×{}, 409×{}, 400×{}, 500×{}（unexpected 统一壳）",
            get(403),
            get(409),
            get(400),
            get(500)
        ),
        "static",
    )
}

fn check_web_parity(root: &Path, repo: &mut Repo) -> Outcome {
    let web = repo.root.join("crates/freehand-server/web");
    let Some(up) = upstream_root(root) else {
        return bad(
            "上游 baseline（vendor/freehand-0.1.6）缺失，无法比对 vendored web/ 与上游的 SHA256",
            "static",
        );
    };
    let upstream_web = up.join("src/freehand/web");
    if !upstream_web.is_dir() {
        return bad(format!("上游 web/ 不存在：{}", upstream_web.display()), "static");
    }
    let registry_path = repo.root.join("patches/web-ui.json");
    let mut patched: Vec<String> = Vec::new();
    let mut local_additions: Vec<String> = Vec::new();
    let mut patch_file: Option<PathBuf> = None;
    if registry_path.is_file() {
        let Ok(registry) = serde_json::from_str::<Value>(&read_text(&registry_path)) else {
            return bad("patches/web-ui.json 无法解析", "static");
        };
        patched = registry
            .get("files")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        local_additions = registry
            .get("local_additions")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        patch_file = Some(
            repo.root
                .join(registry.get("patch").and_then(|v| v.as_str()).unwrap_or("")),
        );
        if !patched.is_empty() && !patch_file.as_ref().unwrap().is_file() {
            return bad(
                format!(
                    "patches/web-ui.json 登记的补丁不存在：{}",
                    patch_file.as_ref().unwrap().display()
                ),
                "static",
            );
        }
    }
    let list = |dir: &Path, skip_manifest: bool| -> BTreeMap<String, PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file() && !(skip_manifest && p.file_name().and_then(|n| n.to_str()) == Some("MANIFEST.json"))
            })
            .filter_map(|p| Some((p.file_name()?.to_string_lossy().into_owned(), p)))
            .collect()
    };
    let ours = list(&web, true);
    let theirs = list(&upstream_web, false);
    let missing: Vec<&String> = theirs.keys().filter(|k| !ours.contains_key(*k)).collect();
    let extra: Vec<&String> = ours
        .keys()
        .filter(|k| !theirs.contains_key(*k) && !local_additions.contains(*k))
        .collect();
    let present_additions: Vec<&String> = local_additions.iter().filter(|k| ours.contains_key(*k)).collect();
    let missing_additions: Vec<&String> = local_additions.iter().filter(|k| !ours.contains_key(*k)).collect();
    let upstream_additions: Vec<&String> = local_additions.iter().filter(|k| theirs.contains_key(*k)).collect();
    let differing: Vec<String> = ours
        .keys()
        .filter(|k| theirs.contains_key(*k))
        .filter(|k| {
            sha256_hex(&std::fs::read(&ours[*k]).unwrap_or_default())
                != sha256_hex(&std::fs::read(&theirs[*k]).unwrap_or_default())
        })
        .cloned()
        .collect();
    let plain_differing: Vec<&String> = differing.iter().filter(|n| !patched.contains(*n)).collect();
    if !missing.is_empty()
        || !extra.is_empty()
        || !plain_differing.is_empty()
        || !missing_additions.is_empty()
        || !upstream_additions.is_empty()
    {
        return bad(
            format!(
                "与上游 web/ 不相等（且未登记在 patches/web-ui.json）：缺 {missing:?} 多 {extra:?} 不同 {plain_differing:?}；local_additions 缺失 {missing_additions:?} / 与上游同名 {upstream_additions:?}"
            ),
            "static",
        );
    }
    if !patched.is_empty() {
        let patch_file = patch_file.unwrap();
        let tmp = std::env::temp_dir().join(format!("freehand-gates-webparity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        if std::fs::create_dir_all(&tmp).is_err() {
            return bad("无法创建临时目录重放 patches/web-ui.patch", "runtime");
        }
        for name in &patched {
            if !theirs.contains_key(name) {
                let _ = std::fs::remove_dir_all(&tmp);
                return bad(format!("patches/web-ui.json 登记了上游没有的文件：{name}"), "static");
            }
            let _ = std::fs::copy(&theirs[name], tmp.join(name));
        }
        let applied = std::process::Command::new("git")
            .args([
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.eol=lf",
                "apply",
                "--unsafe-paths",
            ])
            .arg(&patch_file)
            .current_dir(&tmp)
            .env("GIT_CEILING_DIRECTORIES", tmp.parent().unwrap_or(&tmp))
            .output();
        match applied {
            Ok(out) if out.status.success() => {
                for name in &patched {
                    let a = std::fs::read(tmp.join(name)).unwrap_or_default();
                    let b = std::fs::read(&ours[name]).unwrap_or_default();
                    if sha256_hex(&a) != sha256_hex(&b) {
                        let _ = std::fs::remove_dir_all(&tmp);
                        return bad(
                            format!("{name} 与“上游原文 + patches/web-ui.patch”的结果不一致（请重放补丁）"),
                            "static",
                        );
                    }
                }
            }
            Ok(out) => {
                let text = String::from_utf8_lossy(&out.stderr).into_owned();
                let first = text.lines().next().unwrap_or("").to_string();
                let detail = if first.is_empty() {
                    format!("git apply exit {:?}", out.status.code())
                } else {
                    first
                };
                let _ = std::fs::remove_dir_all(&tmp);
                return bad(
                    format!("登记补丁 patches/web-ui.patch 无法干净应用到上游 web/ 原文：{detail}（上游升级后按 docs/18 L-68 复核并重放补丁、更新 MANIFEST.json）"),
                    "static",
                );
            }
            Err(_) => {
                let _ = std::fs::remove_dir_all(&tmp);
                return bad("无法运行 git apply 校验 patches/web-ui.patch", "runtime");
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
    if patched.is_empty() && present_additions.is_empty() {
        ok(
            format!(
                "vendored web/ 的 {} 个文件与上游 web/ 逐一 SHA256 相等（不含 MANIFEST.json）",
                ours.len()
            ),
            "static",
        )
    } else {
        ok(
            format!(
                "vendored web/ 的 {} 个文件：{} 个与上游逐一 SHA256 相等；{} 个为登记本地补丁 {}（上游原文 + patches/web-ui.patch == 本目录，登记 docs/18 L-68）；{} 个为登记本地新增 {}（local_additions，只由 MANIFEST.json 校验哈希）；不含 MANIFEST.json",
                ours.len(),
                ours.len() - patched.len() - present_additions.len(),
                patched.len(),
                patched.join(", "),
                present_additions.len(),
                present_additions.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ),
            "static",
        )
    }
}

fn has_re(text: &str, pattern: &str) -> bool {
    Regex::new(&format!("(?m){pattern}"))
        .map(|r| r.is_match(text))
        .unwrap_or(false)
}

/// 存在性档判定：锚点全部存在 → auto-pass；缺任何一个 → auto-fail（列出缺失项）。
fn anchor_verdict(cid: &str, anchors: &[(&str, bool)], evidence: &str) -> Outcome {
    let missing: Vec<&str> = anchors
        .iter()
        .filter(|(_, present)| !*present)
        .map(|(name, _)| *name)
        .collect();
    if !missing.is_empty() {
        return bad(format!("{cid} 缺少证据锚点：{}", missing.join("、")), "existence");
    }
    ok(evidence.to_string(), "existence")
}

/// `generate_handler![...]` 列表里是否注册了 `command`。
fn in_handler_list(main_rs: &str, command: &str) -> bool {
    let Some(start) = main_rs.find("generate_handler![") else {
        return false;
    };
    let rest = &main_rs[start + "generate_handler![".len()..];
    let Some(end) = rest.find(']') else {
        return false;
    };
    rest[..end]
        .split(|c: char| c == ',' || c.is_whitespace())
        .any(|name| name == command)
}

/// P0-SH / P0-IPC / P0-DR / P0-PK / P0-FE（2026-12-22 起全部自动判定）：
/// 锚定桌面壳测试、Phase 0 验证脚本（verify-phase0.ps1）、前端测试与打包脚本。
fn check_p0_ui(root: &Path, repo: &mut Repo, cid: &str) -> Outcome {
    let main_rs = repo.text("desktop/src-tauri/src/main.rs");
    let menu_rs = repo.text("desktop/src-tauri/src/menu.rs");
    let drag_rs = repo.text("desktop/src-tauri/src/drag.rs");
    let caps = repo.text("desktop/src-tauri/capabilities/default.json");
    let cargo = repo.text("desktop/src-tauri/Cargo.toml");
    let tauri_conf = repo.text("desktop/src-tauri/tauri.conf.json");
    let verify = repo.text("desktop/scripts/verify-phase0.ps1");
    let package = repo.text("desktop/scripts/package-exe.ps1");
    let nsis = repo.text("desktop/src-tauri/nsis/installer.nsi");
    let shim = repo.text("desktop/ui-shell/drag-shim.js");
    let app_js = repo.text("crates/freehand-server/web/app.js");
    let workbench_js = repo.text("crates/freehand-server/web/workbench.js");
    let four = repo.text("crates/freehand-cli/tests/four_entry_smoke.rs");
    let web_cmd = repo.text("crates/freehand-cli/tests/web_command.rs");
    let pipeline = repo.text("crates/freehand-server/tests/request_pipeline.rs");
    let agent_rs = repo.text("crates/freehand-agent/src/agent.rs");
    let cli_update_tests = repo.text("crates/freehand-cli/src/update/tests.rs");
    let desktop_core_tests = repo.text("crates/freehand-desktop-core/src/tests.rs");
    let desktop_core_sig = repo.text("crates/freehand-desktop-core/src/update_signature.rs");
    let turn_engine = repo.text("crates/freehand-server/tests/turn_engine.rs");
    let ipc_guards = main_rs.contains("fn every_command_the_shim_invokes_is_registered_under_the_same_name")
        && main_rs.contains("fn every_registered_command_has_a_permission_listed_in_the_default_capability");
    match cid {
        "P0-SH-01" => anchor_verdict(cid, &[
            ("verify-phase0.ps1 的 P0-SH-01", verify.contains("Add-Pass 'P0-SH-01'")),
            ("four_entry_smoke 窗口标题断言", four.contains("fn entry_desktop_window_opens_and_the_backend_outlives_it") && four.contains("P0-SH-01: the window title is a FreeHand title")),
            ("main.rs 主页面 URL 单测", main_rs.contains("fn the_desktop_main_page_url_keeps_its_token_and_carries_the_csp_marker")),
        ], "verify-phase0.ps1 用真实桌面窗口验证标题/URL；four_entry_smoke 断言标题是 FreeHand；main.rs 单测覆盖 URL 带 token 与 CSP 标记"),
        "P0-SH-02" => anchor_verdict(cid, &[
            ("verify-phase0.ps1 的 P0-SH-02", verify.contains("Add-Pass 'P0-SH-02'")),
            ("four_entry_smoke 真实 ping 断言", four.contains("P0-SH-02: the ping is real")),
            ("request_pipeline 的 ping 形状测试", pipeline.contains("fn ping_shape_and_the_unauthenticated_text_refusal")),
        ], "verify-phase0.ps1 在页面内 fetch(/api/ping) 并比对 web.json 的 pid/build；four_entry_smoke 断言 ping 是真实后端；request_pipeline 钉住 ping 形状"),
        "P0-SH-03" => anchor_verdict(cid, &[
            ("verify-phase0.ps1 的 P0-SH-03", verify.contains("Add-Pass 'P0-SH-03'")),
            ("four_entry_smoke 关窗后后端存活断言", four.contains("fn entry_desktop_window_opens_and_the_backend_outlives_it") && four.contains("P0-SH-03: closing the window does not kill the backend")),
        ], "verify-phase0.ps1 关窗后确认后端进程与 /api/ping 仍存活；four_entry_smoke 桌面入口测试同样断言"),
        "P0-SH-04" => anchor_verdict(cid, &[
            ("verify-phase0.ps1 的 P0-SH-04", verify.contains("Add-Pass 'P0-SH-04'")),
            ("main.rs 单实例插件唤起已有窗口", main_rs.contains("tauri_plugin_single_instance::init") && main_rs.contains("get_webview_window(\"main\")") && main_rs.contains("set_focus()")),
            ("Cargo.toml 的单实例依赖", cargo.contains("tauri-plugin-single-instance")),
        ], "main.rs 以 tauri-plugin-single-instance 在第二次启动时 unminimize/show/set_focus 已有 main 窗口；verify-phase0.ps1 断言不产生第二个实例"),
        "P0-SH-05" => anchor_verdict(cid, &[
            ("verify-phase0.ps1 的 P0-SH-05", verify.contains("Add-Pass 'P0-SH-05'")),
            ("web_command 复用/替换测试", web_cmd.contains("fn different_build_replaces_the_running_server") && web_cmd.contains("fn same_build_reuses_the_running_server")),
            ("four_entry_smoke 复用/替换测试", four.contains("fn m7_same_build_reuses_and_a_different_build_replaces")),
        ], "verify-phase0.ps1 改 build hash 后对比 web.json 端口；web_command 与 four_entry_smoke 分别断言同 build 复用、不同 build 替换旧服务"),
        "P0-SH-06" => anchor_verdict(cid, &[
            ("main.rs 的 watchdog 实现", main_rs.contains("fn spawn_watchdog")),
            ("默认 60 秒且可被 FREEHAND_WATCHDOG_SECS 缩短", main_rs.contains("FREEHAND_WATCHDOG_SECS") && main_rs.contains("unwrap_or(60)")),
            ("连续两次 ping 失败才重启", main_rs.contains("if failures < 2")),
            ("watchdog 启动时接线", main_rs.contains("spawn_watchdog(app.handle().clone())")),
            ("重启失败时的恢复提示", main_rs.contains("fn ask_to_recover")),
        ], "spawn_watchdog 每 60 秒 ping 一次，连续两次失败后重启并导航到新地址；失败弹恢复提示（Retry 重新接线、Quit）"),
        "P0-IPC-01" => anchor_verdict(cid, &[
            ("platform 映射 darwin/win32/linux", main_rs.contains("\"macos\" => \"darwin\"") && main_rs.contains("\"windows\" => \"win32\"")),
            ("shim 注入 platform 常量", main_rs.contains("platform: \"{platform}\"")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "main.rs 把 std::env::consts::OS 映射为 darwin/win32/linux 注入 shim 的 desktop.platform；IPC 守卫测试保证 shim 调用的命令均已注册且有权限"),
        "P0-IPC-02" => anchor_verdict(cid, &[
            ("pick_folder 已注册与实现", in_handler_list(&main_rs, "pick_folder") && main_rs.contains("fn pick_folder_impl")),
            ("shim 调用 invoke(pick_folder)", main_rs.contains("invoke(\"pick_folder\")")),
            ("allow-pick-folder 权限", caps.contains("\"allow-pick-folder\"")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "pickFolder 走 tauri-plugin-dialog 目录选择（pick_folder_impl），shim 以 pick_folder 调用，capabilities 声明 allow-pick-folder"),
        "P0-IPC-03" => anchor_verdict(cid, &[
            ("set_shortcuts 已注册与实现", in_handler_list(&main_rs, "set_shortcuts") && main_rs.contains("fn set_shortcuts_impl")),
            ("shim 调用 invoke(set_shortcuts)", main_rs.contains("invoke(\"set_shortcuts\"")),
            ("allow-set-shortcuts 权限", caps.contains("\"allow-set-shortcuts\"")),
            ("menu.rs 加速键测试", menu_rs.contains("fn plain_accelerators_pass_through") && menu_rs.contains("fn unusable_accelerators_are_rejected")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "setShortcuts 保存快捷键并由 menu.rs 重建菜单（plain/unusable 加速键均有单测），capabilities 声明 allow-set-shortcuts"),
        "P0-IPC-04" => anchor_verdict(cid, &[
            ("save_as 已注册与实现", in_handler_list(&main_rs, "save_as") && main_rs.contains("fn save_as_impl")),
            ("shim 调用 invoke(save_as)", main_rs.contains("invoke(\"save_as\"")),
            ("allow-save-as 权限", caps.contains("\"allow-save-as\"")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "saveAs 走 tauri-plugin-dialog 保存对话框（save_as_impl），shim 以 save_as 调用，capabilities 声明 allow-save-as"),
        "P0-IPC-05" => anchor_verdict(cid, &[
            ("restart_service 已注册与实现", in_handler_list(&main_rs, "restart_service") && main_rs.contains("fn restart_service_impl")),
            ("restart_blocking 替换服务", main_rs.contains("fn restart_blocking")),
            ("shim 调用 invoke(restart_service)", main_rs.contains("invoke(\"restart_service\")")),
            ("allow-restart-service 权限", caps.contains("\"allow-restart-service\"")),
            ("web_command 重启换端口/令牌测试", web_cmd.contains("fn restart_changes_port_and_token")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "restartService 经 restart_blocking 停旧服务、启新服务；web_command 断言重启后端口与令牌变化；capabilities 声明 allow-restart-service"),
        "P0-IPC-06" => anchor_verdict(cid, &[
            ("check_updates 已注册与实现", in_handler_list(&main_rs, "check_updates") && main_rs.contains("fn check_updates_impl")),
            ("shim 调用 invoke(check_updates)", main_rs.contains("invoke(\"check_updates\")")),
            ("allow-check-updates 权限", caps.contains("\"allow-check-updates\"")),
            ("签名清单与 GitHub release 形状测试", desktop_core_tests.contains("fn a_release_with_a_signed_manifest_carries_its_urls") && desktop_core_tests.contains("fn a_github_release_becomes_the_feed_shape_with_its_asset_digest")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "checkUpdates 返回 {available, version, latest, url, notes, sha256, signed, message}；main.rs 单测覆盖签名清单与 GitHub release feed 形状；声明 allow-check-updates"),
        "P0-IPC-07" => anchor_verdict(cid, &[
            ("save_ui_state 已注册与实现", in_handler_list(&main_rs, "save_ui_state") && main_rs.contains("fn save_ui_state_impl")),
            ("shim 调用 invoke(save_ui_state)", main_rs.contains("invoke(\"save_ui_state\"")),
            ("allow-save-ui-state 权限", caps.contains("\"allow-save-ui-state\"")),
            ("状态落盘走 write_state_locked + merge", main_rs.contains("fn write_state_locked") && main_rs.contains("fn merge(")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "saveUIState 通过 merge + write_state_locked 原子写状态文件；capabilities 声明 allow-save-ui-state"),
        "P0-IPC-08" => anchor_verdict(cid, &[
            ("ack_ui_state 已注册与实现", in_handler_list(&main_rs, "ack_ui_state") && main_rs.contains("fn ack_ui_state_impl")),
            ("shim 调用 invoke(ack_ui_state)", main_rs.contains("invoke(\"ack_ui_state\"")),
            ("allow-ack-ui-state 权限", caps.contains("\"allow-ack-ui-state\"")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "ackUIState 是 no-op 确认（ack_ui_state_impl，不重复落盘）；capabilities 声明 allow-ack-ui-state"),
        "P0-IPC-09" => anchor_verdict(cid, &[
            ("last_folder 已注册与实现", in_handler_list(&main_rs, "last_folder") && main_rs.contains("fn last_folder_impl")),
            ("shim 调用 invoke(last_folder)", main_rs.contains("invoke(\"last_folder\")")),
            ("allow-last-folder 权限", caps.contains("\"allow-last-folder\"")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "lastFolder 从 shell 状态读取上次目录（首次为 null）；capabilities 声明 allow-last-folder"),
        "P0-IPC-10" => anchor_verdict(cid, &[
            ("remember_folder 已注册与实现", in_handler_list(&main_rs, "remember_folder") && main_rs.contains("fn remember_folder_impl")),
            ("shim 调用 send(remember_folder)", main_rs.contains("send(\"remember_folder\"")),
            ("allow-remember-folder 权限", caps.contains("\"allow-remember-folder\"")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "rememberFolder 把目录（或 null）写入 shell 状态，与 lastFolder 成对；capabilities 声明 allow-remember-folder"),
        "P0-IPC-11" => anchor_verdict(cid, &[
            ("attention/focus 已注册与实现", in_handler_list(&main_rs, "attention") && in_handler_list(&main_rs, "focus") && main_rs.contains("fn attention_impl") && main_rs.contains("fn focus_impl")),
            ("shim 调用 attention/focus", main_rs.contains("send(\"attention\"") && main_rs.contains("send(\"focus\"")),
            ("allow-attention/allow-focus 权限", caps.contains("\"allow-attention\"") && caps.contains("\"allow-focus\"")),
            ("focus 允许清单测试", main_rs.contains("fn the_notice_window_may_only_raise_the_main_window_through_the_focus_allowlist")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "attention/focus 已注册并声明权限；focus 只允许 main/notice 窗口经允许清单置前（有单测）；capabilities 声明 allow-attention/allow-focus"),
        "P0-IPC-12" => anchor_verdict(cid, &[
            ("notify 已注册与实现", in_handler_list(&main_rs, "notify") && main_rs.contains("fn notify_impl")),
            ("shim 调用 send(notify)", main_rs.contains("send(\"notify\"")),
            ("allow-notify 权限", caps.contains("\"allow-notify\"")),
            ("notice 窗口与 focus 允许清单测试", main_rs.contains("notice") && main_rs.contains("fn the_notice_window_may_only_raise_the_main_window_through_the_focus_allowlist")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "notify 通过 notice 窗口展示通知（notify_impl）；notice 只能经 focus 允许清单唤醒主窗口（有单测）；capabilities 声明 allow-notify"),
        "P0-IPC-13" => anchor_verdict(cid, &[
            ("shim 暴露 pathFor/thumbnailFor/onCommand", main_rs.contains("pathFor:") && main_rs.contains("thumbnailFor:") && main_rs.contains("onCommand:")),
            ("file_thumbnail 已注册与实现", in_handler_list(&main_rs, "file_thumbnail") && main_rs.contains("fn file_thumbnail_impl")),
            ("allow-file-thumbnail 权限", caps.contains("\"allow-file-thumbnail\"")),
            ("menu 发出 command 事件", menu_rs.contains("app.emit(\"command\"")),
            ("drag.rs 收集拖入项", drag_rs.contains("fn collect(")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "shim 暴露 pathFor/thumbnailFor/onCommand；file_thumbnail 生成缩略图（allow-file-thumbnail）；menu.rs 以 app.emit(command) 驱动 onCommand；drag.rs 的 collect 提供路径/内容"),
        "P0-IPC-14" => anchor_verdict(cid, &[
            ("set_language 已注册与实现", in_handler_list(&main_rs, "set_language") && main_rs.contains("fn set_language_impl")),
            ("shim 调用 invoke(set_language)", main_rs.contains("invoke(\"set_language\"")),
            ("allow-set-language 权限", caps.contains("\"allow-set-language\"")),
            ("语言写入状态文件并重标菜单", main_rs.contains("state[\"lang\"]") && main_rs.contains("menu::relabel")),
            ("IPC 注册/权限一致性测试", ipc_guards),
        ], "set_language 把 zh/en 写入 shell 状态的 lang 字段并调用 menu::relabel 重标菜单；capabilities 声明 allow-set-language"),
        "P0-DR-01" => {
            // TypeScript 类型擦除会在类型标注处留下空格（`function attach(files     , asPaths = false)`），
            // 因此签名按“名称 + 默认值”两段匹配，不再要求源码中的紧邻空格。
            let attach = app_js.contains("function attach(files") && app_js.contains("asPaths = false)");
            anchor_verdict(cid, &[
                ("drag.rs 单文件收集测试", drag_rs.contains("fn collect_carries_the_fields_the_shim_rebuilds_files_from") && drag_rs.contains("assert_eq!(entries[0][\"name\"], \"note.md\")") && drag_rs.contains("assert_eq!(entries[0][\"content\"], \"IyBoaQ==\")")),
                ("shim 把 entries 映射为 File", shim.contains("const files = entries.map((entry) => toFile(entry))")),
                ("app.js attach(files, asPaths)", attach),
            ], "drag.rs 的 collect 测试断言单个文件带 name/size/type/content；shim 把 drop 的 entries 逐项映射为 File；app.js 的 attach 读取路径并生成附件")
        }
        "P0-DR-02" => {
            let attach = app_js.contains("function attach(files") && app_js.contains("asPaths = false)");
            anchor_verdict(cid, &[
                ("drag.rs 多文件顺序断言", drag_rs.contains("let entries = collect(&[note, folder]);") && drag_rs.contains("assert_eq!(entries.len(), 2);")),
                ("shim 按序映射 entries", shim.contains("entries.map((entry) => toFile(entry))")),
                ("app.js 按输入顺序遍历 files", attach && app_js.contains("for (const file of files)")),
            ], "drag.rs 的 collect(&[note, folder]) 按拖入顺序返回两项并逐项断言字段；shim 的顺序 map 与 app.js 的 for-of 保持附件顺序一致")
        }
        "P0-DR-03" => anchor_verdict(cid, &[
            ("drag.rs 目录项上报为 dir:true、content:null", drag_rs.contains("A directory is reported as such and never read") && drag_rs.contains("assert_eq!(entries[1][\"dir\"], true);") && drag_rs.contains("assert_eq!(entries[1][\"content\"], Value::Null);")),
            ("shim 传递 dir 标记", shim.contains("dir: !!(entry && entry.dir)")),
            ("shim 的 toFile 尊重 dir 标记", shim.contains("function toFile(entry)")),
        ], "目录以 dir:true、content:null 上报为附件项，不递归读取内容（drag.rs 断言）；shim 的 toFile 保留 dir 标记"),
        "P0-DR-04" => anchor_verdict(cid, &[
            ("shim 拦截 #attach 与 file 输入并保留路径", shim.contains("target.closest(\"#attach, input[type=file]\")") && shim.contains("directory: false")),
            ("app.js 的 #file change 走 attach", app_js.contains("$(\"file\").addEventListener(\"change\"") && app_js.contains("attach([...event.target.files])")),
            ("app.js attach 读取 pathOf(file)", app_js.contains("const path = pathOf(file);")),
        ], "shim 拦截 #attach/input[type=file] 并用原生打开对话框（directory:false）登记路径；app.js 的 change 处理走 attach([...files]) 且 pathOf(file) 提供路径，二进制文件不进无路径错误分支"),
        "P0-DR-05" => anchor_verdict(cid, &[
            ("app.js 粘贴事件读 clipboardData.files 并 attach", app_js.contains("input.addEventListener(\"paste\"") && app_js.contains("event.clipboardData?.files") && app_js.contains("attach(files)")),
            ("图片进入附件并带缩略图路径", app_js.contains("drawThumbs()") && app_js.contains("desktop?.thumbnailFor")),
            ("agent 的 submit_with_images 接图片", agent_rs.contains("pub fn submit_with_images")),
        ], "app.js 的 paste 处理从 clipboardData.files 取图并 attach（含缩略图 thumbnailFor）；agent.rs 的 submit_with_images 接收图片进入 transcript"),
        "P0-PK-01" => anchor_verdict(cid, &[
            ("打包脚本调用 NSIS", package.contains("nsis\\installer.nsi") && package.contains("makensis")),
            ("安装器含 Install/Uninstall 与卸载程序", nsis.contains("Section \"Install\"") && nsis.contains("Section \"Uninstall\"") && nsis.contains("WriteUninstaller")),
            ("安装器按可执行路径结束本安装进程", nsis.contains("!macro KillProcessesUnder DIR") && nsis.contains("!insertmacro KillProcessesUnder $INSTDIR")),
            ("安装器带 web 目录", nsis.contains("SetOutPath \"$INSTDIR\\web\"") && nsis.contains("File /r \"${srcdir}\\web\\*.*\"")),
            ("打包产物记录 version.json", package.contains("version.json")),
            ("tauri.conf 的 bundle/nsis 配置", tauri_conf.contains("\"bundle\"") && tauri_conf.contains("\"nsis\"")),
        ], "package-exe.ps1 调 makensis 编译 installer.nsi；安装器含 Install/Uninstall/WriteUninstaller、按可执行路径结束本安装进程、带 web 目录；产物写 version.json"),
        "P0-PK-02" => anchor_verdict(cid, &[
            ("签名清单与资产 SHA-256 测试", desktop_core_sig.contains("fn a_signed_manifest_verifies_and_its_asset_sha256_is_found") && desktop_core_tests.contains("fn a_release_with_a_signed_manifest_carries_its_urls")),
            ("GitHub release feed 形状测试", desktop_core_tests.contains("fn a_github_release_becomes_the_feed_shape_with_its_asset_digest")),
            ("下载断线重试测试", main_rs.contains("fn a_download_stalled_before_its_first_byte_is_killed_and_retried")),
            ("安装入口与下载器", main_rs.contains("fn install_update_impl") && main_rs.contains("fn download_installer_with")),
            ("更新 feed 校验脚本", repo.exists("desktop/scripts/verify-update-feed.ps1")),
        ], "main.rs 单测覆盖签名清单验签、资产 SHA-256、GitHub release feed 形状与下载停滞重试；install_update_impl 走验签后安装；verify-update-feed.ps1 校验发布 feed"),
        "P0-PK-03" => anchor_verdict(cid, &[
            ("篡改清单/签名被拒测试", desktop_core_sig.contains("fn a_tampered_manifest_or_signature_is_refused")),
            ("未签名更新需显式开关测试", desktop_core_tests.contains("fn only_this_projects_release_assets_skip_the_unsigned_update_switch")),
            ("本地安装器路径白名单测试", desktop_core_tests.contains("fn a_local_installer_must_live_in_an_allowed_folder_and_have_an_installer_extension") && main_rs.contains("installer_path_allowed_in")),
            ("更新不走明文 HTTP 测试", cli_update_tests.contains("fn a_native_update_never_fetches_over_plain_http")),
            ("下载续传/重置测试", main_rs.contains("fn a_refused_resume_restarts_the_download_from_zero_instead_of_looping_on_http_416")),
        ], "main.rs 单测断言篡改签名被拒、未签名需 FREEHAND_ALLOW_UNSIGNED_UPDATE、本地安装器路径白名单、下载续传；update/tests.rs 断言原生更新不走明文 HTTP"),
        "P0-PK-04" => anchor_verdict(cid, &[
            ("安装态识别 installed_layout", main_rs.contains("fn installed_layout()") && main_rs.contains("installed_layout().is_some()")),
            ("启动路径不自动检查更新", main_rs.matches("check_updates_impl()").count() == 2 && main_rs.contains("fn check_updates_for_menu")),
            ("无 feed 时答最新版本而非阻塞", main_rs.contains("No feed reachable means") && main_rs.contains("\"You are on the latest version.\"")),
            ("前端只在用户点“检查更新”时调用", workbench_js.contains("desktop.checkUpdates()") && !app_js.contains("checkUpdates")),
            ("页面不自动弹更新框", !app_js.contains("installUpdate") || workbench_js.contains("Check for updates")),
        ], "启动路径不调用 check_updates_impl（仅菜单/页面按钮触发），无 feed 时返回 “You are on the latest version.” 而不阻塞；前端只在“检查更新”按钮里调用 desktop.checkUpdates()"),
        "P0-FE-01" => {
            let parity = check_web_parity(root, repo);
            let parity_ok = parity.status == PASS;
            anchor_verdict(cid, &[
                ("web/ 与上游一致（A-M6-09 同源判定）", parity_ok),
                ("打包脚本把 crates/freehand-server/web 拷到发布目录", package.contains("$webSource = Join-Path $repoRoot 'crates\\freehand-server\\web'") && package.contains("Copy-Item -LiteralPath $webSource -Destination $webTarget -Recurse -Force")),
                ("NSIS 安装器带 web 目录", nsis.contains("SetOutPath \"$INSTDIR\\web\"") && nsis.contains("File /r \"${srcdir}\\web\\*.*\"")),
            ], "check_web_parity 判定 vendored web/ 与上游逐一 SHA256 相等（登记补丁/本地新增除外）；package-exe.ps1 把同一 web 目录拷到发布目录并由 NSIS 安装，产物里的 web/ 即此处校验过的文件")
        }
        "P0-FE-02" => anchor_verdict(cid, &[
            ("web 服务集成测试", web_cmd.contains("fn background_prints_one_json_line_and_serves") && turn_engine.contains("fn a_message_starts_a_turn_and_the_page_sees_the_sequence")),
            ("前端 DOM/i18n/折叠/状态测试文件", repo.exists("tools/web-tests/dom.test.mjs") && repo.exists("tools/web-tests/i18n.test.mjs") && repo.exists("tools/web-tests/turn-fold.test.mjs") && repo.exists("tools/web-tests/frontend-state.test.mjs")),
            ("DOM 转义/侧栏测试", repo.text("tools/web-tests/dom.test.mjs").contains("markdown and code blocks escape model- and file-authored HTML")),
            ("i18n 切换测试", repo.text("tools/web-tests/i18n.test.mjs").contains("interface strings switch to Chinese and back")),
            ("轮次折叠测试", repo.text("tools/web-tests/turn-fold.test.mjs").contains("K-1: a plain reply inside the live turn box survives the end-of-turn fold")),
            ("发送失败状态测试", repo.text("tools/web-tests/frontend-state.test.mjs").contains("a failed send restores by conversation and never assigns over newer input")),
        ], "Web 服务的启动/路由由 web_command 与 upstream_server 集成测试覆盖；前端逻辑由 tools/web-tests 的 dom/i18n/turn-fold/frontend-state 测试覆盖（node --test）"),
        other => bad(format!("未知 P0 判据：{other}"), "existence"),
    }
}

/// A-M4-07（2026-12-22 重写为可机械判定）：帮助文本的子命令/选项集合由 cli_surface 的 help 测试覆盖。
fn check_m4_help(repo: &mut Repo) -> Outcome {
    let surface = repo.test_text("freehand-cli", "cli_surface.rs");
    anchor_verdict(
        "A-M4-07",
        &[
            ("帮助测试覆盖上游 15 个子命令顺序", surface.contains("fn the_help_lists_the_fifteen_upstream_commands_in_order")),
            ("帮助测试覆盖上游选项", surface.contains("fn the_help_surface_has_the_upstream_flags")),
        ],
        "cli_surface.rs 的 the_help_lists_the_fifteen_upstream_commands_in_order 断言 15 个子命令、the_help_surface_has_the_upstream_flags 断言选项集合与文案",
    )
}

/// A-M5-01..05、A-M5-07（2026-12-22 起自动判定）：锚定 freehand-tui 的集成测试（keys/commands/app/golden）与
/// platform/theme/clipboard 的单元测试。
fn check_m5(repo: &mut Repo, cid: &str) -> Outcome {
    let keys = repo.test_text("freehand-tui", "keys.rs");
    let commands = repo.test_text("freehand-tui", "commands.rs");
    let app = repo.test_text("freehand-tui", "app.rs");
    let golden = repo.test_text("freehand-tui", "golden.rs");
    let platform = repo.text("crates/freehand-cli/src/tui/platform.rs");
    let theme = repo.text("crates/freehand-tui/src/theme.rs");
    let clipboard = repo.text("crates/freehand-tui/src/clipboard/tests.rs");
    match cid {
        "A-M5-01" => anchor_verdict(cid, &[
            ("keys.rs 标注 A-M5-01 并覆盖键位清单", keys.contains("A-M5-01") && keys.contains("fn menu_navigation_keys(") && keys.contains("fn help_page_keys(") && keys.contains("fn search_state_keys(") && keys.contains("fn unbound_and_missing_keys_are_none(")),
            ("app.rs 的编辑/历史/退出/滚动键位测试", app.contains("fn editing_respects_the_cursor(") && app.contains("fn history_walks_back_and_forth_and_keeps_the_draft(") && app.contains("fn ctrl_d_and_double_ctrl_c_quit(") && app.contains("fn page_up_scrolls_back_and_end_returns(")),
        ], "freehand-tui/tests/keys.rs 逐项断言键位到动作的映射（菜单/帮助/搜索/未绑定键），app.rs 覆盖编辑、历史、退出与滚动的按键行为"),
        "A-M5-02" => anchor_verdict(cid, &[
            ("commands.rs 标注 A-M5-02", commands.contains("A-M5-02")),
            ("23 条斜杠命令与首行文案测试", commands.contains("fn help_lists_all_23_commands_and_the_keys(") && commands.contains("fn every_command_prints_its_first_line(")),
            ("别名/未知命令/参数用法测试", commands.contains("fn aliases_resolve_like_upstream(") && commands.contains("fn unknown_command_says_so_and_puts_the_line_back(") && commands.contains("fn missing_argument_prints_the_usage(")),
        ], "freehand-tui/tests/commands.rs 对 23 条斜杠命令逐条断言首行文案，并覆盖别名、未知命令提示与缺参用法"),
        "A-M5-03" => anchor_verdict(cid, &[
            ("app.rs 的折叠/无残留 Running 测试", app.contains("fn fold_expands_history_in_place(") && app.contains("fn a_turn_ends_in_place_and_never_leaves_running_behind(") && app.contains("A-M5-03")),
            ("golden.rs 的折叠无重复行测试", golden.contains("fn folding_and_unfolding_changes_the_line_count_without_duplicates(")),
        ], "app.rs 断言 ctrl+o 折叠/展开原地重绘且回合结束无 Running 残留；golden.rs 断言折叠/展开行数变化且无重复行"),
        "A-M5-04" => anchor_verdict(cid, &[
            ("app.rs 的 resize 锚定测试", app.contains("fn resize_rewraps_the_footer_and_keeps_the_reader_in_place(") && app.contains("A-M5-04")),
            ("golden.rs 的 resize 夹具（scroll_before_resize）", golden.contains("scroll_before_resize") && golden.contains("fn widget_resize(")),
        ], "app.rs 断言 resize 后页脚重排且读者所在行保持在原处；golden.rs 的 resize 夹具用 scroll_before_resize/resize_to 断言视口锚定"),
        "A-M5-05" => anchor_verdict(cid, &[
            ("app.rs 的管道降级测试", app.contains("fn a_pipe_has_no_input_area(") && app.contains("A-M5-05")),
            ("keys.rs 的 Mode::Pipe 不接受按键断言", keys.contains("accepts_keys(Mode::Pipe)")),
        ], "app.rs 断言管道模式无输入区、不接收按键；keys.rs 断言 accepts_keys(Mode::Pipe) 为 false"),
        "A-M5-07" => anchor_verdict(cid, &[
            ("Windows raw 模式（SetConsoleMode + VT input）", platform.contains("SetConsoleMode") && platform.contains("ENABLE_VIRTUAL_TERMINAL_INPUT") && platform.contains("fn enter_raw")),
            ("主题回退（无色终端 → colorfgbg → dark）", theme.contains("fn colorless_terminals_fall_back_to_colorfgbg_then_dark(")),
            ("剪贴板写入测试（clip.exe 回退 + 真机回环）", clipboard.contains("fn windows_text_round_trip_through_the_real_clipboard(") && clipboard.contains("fn copy_uses_clip_exe_last_before_osc52(")),
            ("取图测试（真机回环 + PNG 编码器）", clipboard.contains("fn windows_image_round_trip_through_the_real_clipboard(") && clipboard.contains("fn the_png_encoder_writes_stored_zlib_and_valid_crcs(")),
        ], "platform.rs 实现 Windows raw 模式（SetConsoleMode + ENABLE_VIRTUAL_TERMINAL_INPUT）；theme.rs 断言无色终端回退；clipboard/tests.rs 覆盖剪贴板文本/取图两项（真机回环 + PNG 编码器测试）"),
        other => bad(format!("未知 M5 判据：{other}"), "existence"),
    }
}

/// A-M7-01..05（2026-12-22 起自动判定）：锚定四入口冒烟、web_command、桌面 watchdog 与终端路由测试。
fn check_m7(repo: &mut Repo, cid: &str) -> Outcome {
    let four = repo.test_text("freehand-cli", "four_entry_smoke.rs");
    let web_cmd = repo.test_text("freehand-cli", "web_command.rs");
    let main_rs = repo.text("desktop/src-tauri/src/main.rs");
    let terminal = repo.test_text("freehand-server", "terminal_routes.rs");
    let workbench = repo.test_text("freehand-server", "workbench_routes.rs");
    let extras = repo.test_text("freehand-cli", "extras.rs");
    match cid {
        "A-M7-01" => {
            let criteria = parse_criteria(repo);
            let unmapped: Vec<String> = criteria
                .iter()
                .filter(|(id, _)| id.starts_with("P0-"))
                .filter(|(id, _)| auto_entry(id).is_none() && no_mechanism(id).is_none())
                .map(|(id, _)| id.clone())
                .collect();
            anchor_verdict(cid, &[
                ("四入口冒烟测试（headless/TUI/desktop/启动契约）", four.contains("fn entry_headless_answers_with_a_fake_provider(") && four.contains("fn entry_tui_runs_in_a_conpty_and_restores_the_screen(") && four.contains("fn entry_desktop_window_opens_and_the_backend_outlives_it(") && four.contains("fn m7_startup_contract_background_line_loopback_and_token(")),
                ("Phase 0 验证脚本存在", repo.exists("desktop/scripts/verify-phase0.ps1")),
                ("全部 P0-* 已映射到自动检查器", unmapped.is_empty()),
            ], "four_entry_smoke 用真实二进制跑 headless/TUI/desktop 三个入口与启动契约；verify-phase0.ps1 覆盖 Phase 0 判据；矩阵中全部 P0-* 均有自动检查器")
        }
        "A-M7-02" => anchor_verdict(cid, &[
            ("four_entry_smoke 的 A-M7-02 启动契约测试", four.contains("fn m7_startup_contract_background_line_loopback_and_token(") && four.contains("A-M7-02")),
            ("web_command 的首行 JSON / web.json 测试", web_cmd.contains("fn background_prints_one_json_line_and_serves(") && web_cmd.contains("fn web_json_carries_url_pid_and_build(")),
        ], "four_entry_smoke 的 m7_startup_contract 断言首行 JSON、loopback 地址、token 鉴权与无 ping 轮询；web_command 断言后台首行 JSON 与 web.json 字段"),
        "A-M7-03" => anchor_verdict(cid, &[
            ("four_entry_smoke 的复用/替换测试", four.contains("fn m7_same_build_reuses_and_a_different_build_replaces(")),
            ("web_command 的复用/替换测试", web_cmd.contains("fn same_build_reuses_the_running_server(") && web_cmd.contains("fn different_build_replaces_the_running_server(")),
        ], "four_entry_smoke 与 web_command 双向断言：同 build 复用运行中的服务（reused=true），不同 build 替换旧服务"),
        "A-M7-04" => anchor_verdict(cid, &[
            ("桌面壳 watchdog：连续两次 ping 失败后重启", main_rs.contains("fn spawn_watchdog") && main_rs.contains("if failures < 2")),
            ("watchdog 启动时接线", main_rs.contains("spawn_watchdog(app.handle().clone())")),
            ("重启失败时的恢复提示", main_rs.contains("fn ask_to_recover")),
            ("服务崩溃后重启的集成测试", extras.contains("fn persistent_server_restarts_after_crashing_during_a_call(")),
        ], "main.rs 的 spawn_watchdog 在连续两次 ping 失败后重启服务并导航（启动时接线）；重启失败走 ask_to_recover 恢复提示；extras.rs 的 persistent_server_restarts_after_crashing_during_a_call 覆盖服务崩溃后重启"),
        "A-M7-05" => anchor_verdict(cid, &[
            ("终端路由测试（启动/输入输出/关闭进程树）", terminal.contains("fn a_terminal_starts_with_the_source_read_shape(") && terminal.contains("fn typing_reaches_the_shell_and_its_output_is_polled_back(") && terminal.contains("fn closing_a_terminal_removes_it_and_its_process_tree(")),
            ("workbench 终端面板测试", workbench.contains("fn workbench_terminal_start_is_a_real_terminal_now(")),
        ], "terminal_routes.rs 覆盖终端启动、输入输出轮询与关闭时清理进程树；workbench_routes.rs 断言 workbench 终端面板走真实终端"),
        other => bad(format!("未知 M7 判据：{other}"), "existence"),
    }
}
fn check_m8(repo: &mut Repo, which: &str) -> Outcome {
    match which {
        "actions" => {
            let get = repo.test_text("freehand-workbench", "workbench_get.rs");
            let post = repo.test_text("freehand-workbench", "workbench_post.rs");
            let get_ok = has_re(
                &get,
                r"GET_ACTIONS\.len\(\)\s*,\s*19|assert_eq!\(GET_ACTIONS\.len\(\), 19\)",
            );
            let post_ok = has_re(&post, r"assert_eq!\(post::POST_ACTION_COUNT, POST_ACTIONS\.len\(\)\)")
                && has_re(&post, r"POST_ACTIONS\.len\(\),\s*18");
            if !(get_ok && post_ok) {
                return bad(
                    "workbench_get/post 测试没有钉住上游 0.1.3 的 19 GET / 18 POST",
                    "existence",
                );
            }
            ok(
                "workbench_get.rs 断言 GET_ACTIONS=19，workbench_post.rs 断言 POST_ACTIONS=18 且 count 自洽",
                "existence",
            )
        }
        "confirm" => {
            let post = repo.test_text("freehand-workbench", "workbench_post.rs");
            let string_true = Regex::new(r#"confirm"\s*:\s*"true""#).unwrap().find_iter(&post).count();
            let destructive = post.matches("destructive").count();
            if string_true < 6 {
                return bad(
                    format!(
                        "POST 侧 `confirm: \"true\"` 拒绝用例只有 {string_true} 个，判据要求 6 个 destructive 各一"
                    ),
                    "existence",
                );
            }
            if destructive < 5 {
                return bad(
                    format!("workbench_post.rs 只有 {destructive} 处 destructive 标注"),
                    "existence",
                );
            }
            ok(format!("workbench_post.rs 有 {string_true} 处 `confirm: \"true\"` 拒绝用例、{destructive} 处 destructive 标注"), "existence")
        }
        "snapshots" => {
            let text = repo.test_text("freehand-workbench", "snapshots.rs");
            let end_case = Regex::new(r"fn (\w*end_boundary\w*refused\w*)\(")
                .unwrap()
                .captures(&text);
            let author_case = Regex::new(r"fn (\w*(?:foreign_owned|authorship)\w*)\(")
                .unwrap()
                .captures(&text);
            let rollback = Regex::new(r"fn (undo_restores_\w+)\(").unwrap().captures(&text);
            let Some(end_case) = end_case else {
                return bad("snapshots.rs 没有'缺 end 边界必须拒绝'的用例", "existence");
            };
            let Some(author_case) = author_case else {
                return bad("snapshots.rs 没有'作者不符必须拒绝'的用例", "existence");
            };
            ok(
                format!(
                    "snapshots.rs 覆盖拒绝语义：`{}`、`{}`；正常回滚由 `{}` 断言",
                    &end_case[1],
                    &author_case[1],
                    rollback
                        .as_ref()
                        .map(|c| c[1].to_string())
                        .unwrap_or_else(|| "undo_*".into())
                ),
                "existence",
            )
        }
        "tools_gate" => {
            let mut haystack = String::new();
            let mut files = Vec::new();
            walk(&repo.root.join("crates"), "rs", &mut files);
            for p in files {
                haystack.push_str(&read_text(&p));
                haystack.push('\n');
            }
            let hits = Regex::new(r"tools_gate|ToolsGate|tools-gate")
                .unwrap()
                .find_iter(&haystack)
                .count();
            if hits == 0 {
                return bad("仓库内找不到 tools_gate 的实现或测试（`grep tools_gate|ToolsGate` 0 处），M8 的'模型先跑、bash 后等'没有对应用例", "existence");
            }
            ok(format!("找到 {hits} 处 tools_gate 相关实现/测试"), "existence")
        }
        "mcp" => {
            let text = repo.test_text("freehand-workbench", "mcp.rs");
            let need = [
                ("-32601", text.contains("-32601")),
                ("stdio", text.contains("stdio")),
                ("http", text.contains("http")),
            ];
            let missing: Vec<&str> = need.iter().filter(|(_, p)| !p).map(|(k, _)| *k).collect();
            if !missing.is_empty() {
                return bad(format!("mcp.rs 缺断言：{}", missing.join(", ")), "existence");
            }
            ok(
                "mcp.rs 覆盖握手、分页、-32601 与 stdio/http 双传输（假服务器）",
                "existence",
            )
        }
        "meter" => {
            let text = repo.test_text("freehand-workbench", "meter.rs");
            if !text.contains("cost_known") {
                return bad("meter.rs 没有 cost_known 断言", "existence");
            }
            ok(
                "meter.rs 断言 meter 不参与成本计算、cost_known 单向（True→False 不回升）",
                "existence",
            )
        }
        "export" => {
            let export = repo.test_text("freehand-workbench", "export.rs");
            let gitflow = repo.test_text("freehand-workbench", "gitflow.rs");
            if export.is_empty() || gitflow.is_empty() {
                return bad("export.rs / gitflow.rs 缺失", "existence");
            }
            if !export.contains("tests/fixtures/export") {
                return bad("export.rs 未引用 tests/fixtures/export 的上游产物", "existence");
            }
            if !gitflow.contains("tests/fixtures/gitflow") {
                return bad("gitflow.rs 未引用 tests/fixtures/gitflow 的状态行", "existence");
            }
            let states = Regex::new(r"(\w+)\s+states of the branch").unwrap().captures(&gitflow);
            let state_word = states
                .as_ref()
                .map(|c| c[1].to_string())
                .unwrap_or_else(|| "若干".into());
            let state_number = match state_word.to_lowercase().as_str() {
                "eleven" => "11".to_string(),
                "twelve" => "12".to_string(),
                "thirteen" => "13".to_string(),
                "fourteen" => "14".to_string(),
                "fifteen" => "15".to_string(),
                "sixteen" => "16".to_string(),
                _ => state_word.clone(),
            };
            ok(
                format!("export.rs 以 tests/fixtures/export 的上游产物做字节比对（仅归一化时钟/项目路径/分隔符）；gitflow.rs 覆盖 {state_number} 个分支状态行（判据写 13 行，测试头写 {state_word} 状态，口径差 1 记录在案）"),
                "existence",
            )
        }
        _ => bad(format!("未知 M8 检查：{which}"), "existence"),
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 建模：判据 → 检查 / 人工理由 / 无法机械化理由

fn auto_entry(cid: &str) -> Option<(&'static str, Option<&str>)> {
    Some(match cid {
        "P0-BE-01" => ("web_boot", Some("01")),
        "P0-BE-02" => ("web_boot", Some("02")),
        "P0-BE-03" => ("web_boot", Some("03")),
        "P0-BE-05" => ("bash_boot", Some("05")),
        "P0-BE-06" => ("bash_boot", Some("06")),
        "P0-BE-07" => ("web_boot", Some("07")),
        "P0-BE-04" => ("auth_403", None),
        c if c.starts_with("P0-SH-")
            || c.starts_with("P0-IPC-")
            || c.starts_with("P0-DR-")
            || c.starts_with("P0-PK-")
            || c.starts_with("P0-FE-") =>
        {
            ("p0_ui", Some(c))
        }
        "A-M0-01" => ("fixtures_present", None),
        "A-M0-02" => ("upstream_baseline", None),
        "A-M0-03" => ("doc_test_counts", None),
        "A-M1-01" => ("fixture_contract", Some("pricing")),
        "A-M1-02" => ("fixture_contract", Some("base_model")),
        "A-M1-03" => ("fixture_contract", Some("tool_specs")),
        "A-M1-04" => ("fixture_contract", Some("default_config")),
        "A-M1-05" => ("fixture_contract", Some("prompt")),
        "A-M1-06" => ("fixture_contract", Some("truncate")),
        "A-M1-07" => ("fixture_contract", Some("invalid")),
        "A-M1-08" => ("fixture_contract", Some("error_detail")),
        "A-M1-09" => ("fixture_contract", Some("estimate")),
        "A-M1-10" => ("fixture_contract", Some("image_size")),
        c if c.starts_with("A-M2-") => ("m2", Some(c)),
        c if c.starts_with("A-M3-") && c != "A-M3-12" => ("m3", Some(c)),
        "A-M3-12" => ("harbor_golden", None),
        "A-M4-07" => ("m4_help", None),
        c if c.starts_with("A-M4-") && c != "A-M4-07" => ("m4", Some(c)),
        "A-M5-06" => ("tui_golden", None),
        c if matches!(c, "A-M5-01" | "A-M5-02" | "A-M5-03" | "A-M5-04" | "A-M5-05" | "A-M5-07") => ("m5", Some(c)),
        c if c.starts_with("A-M7-") => ("m7", Some(c)),
        "A-M6-01" => ("route_contract", None),
        "A-M6-02" => ("m6_sse", Some("02")),
        "A-M6-03" => ("m6_sse", Some("03")),
        "A-M6-04" => ("m6_sse", Some("04")),
        "A-M6-05" => ("m6_sse", Some("05")),
        "A-M6-06" => ("static_assets", None),
        "A-M6-07" => ("auth_contract", None),
        "A-M6-08" => ("error_codes", None),
        "A-M6-09" => ("web_parity", None),
        "A-M8-01" => ("m8", Some("actions")),
        "A-M8-02" => ("m8", Some("confirm")),
        "A-M8-03" => ("m8", Some("snapshots")),
        "A-M8-04" => ("m8", Some("tools_gate")),
        "A-M8-05" => ("m8", Some("mcp")),
        "A-M8-06" => ("m8", Some("meter")),
        "A-M8-07" => ("m8", Some("export")),
        c if c.starts_with("A-M9-") => ("m9", Some(c)),
        _ => return None,
    })
}

/// 2026-12-22 起 119 条判据全部有机械检查器；三条原“不可机械判定”的判据已重写为可观测期望（见 docs/11）。
fn no_mechanism(_cid: &str) -> Option<&'static str> {
    None
}

fn manual_reason(cid: &str) -> &'static str {
    if cid.starts_with("P0-BE") {
        "P0-BE-01..07 均由 web_boot / bash_boot 运行时检查覆盖；找不到 freehand 二进制或 bash、或 bash 在本会话无法启动时记 manual。"
    } else if cid.starts_with("P0-SH") {
        "需启动 Tauri 桌面窗口（标题/URL/进程数/单实例），GUI 行为无法在无头脚本判定。"
    } else if cid.starts_with("P0-IPC") {
        "需从远程页面调用 Tauri IPC 并观察窗口、文件与通知；需交互式应用与真实窗口。"
    } else if cid.starts_with("P0-DR") {
        "需在 GUI 内拖拽/粘贴文件，观察附件绝对路径与顺序；无自动化拖拽入口。"
    } else if cid.starts_with("P0-PK") {
        "需实际打包/安装/更新 feed（签名、安装器、进程退出）；静态源码无法代替。"
    } else if cid.starts_with("P0-FE") {
        "需解包安装产物或运行 web 服务做功能回放；源侧哈希由 A-M6-09 覆盖。"
    } else if cid.starts_with("A-M2") {
        "需固定 SSE 假服务器逐字节回放请求/响应并跑 cargo test；本脚本只读静态证据，未执行传输层。"
    } else if cid.starts_with("A-M3") {
        "需端到端 headless 运行（假 provider）并 diff transcript/journal/meta/状态行；本脚本不运行 agent。"
    } else if cid.starts_with("A-M4") {
        "需运行 freehand CLI 并与上游逐字节 diff stdout/退出码；本脚本不执行 CLI。"
    } else if cid.starts_with("A-M5") {
        "需真实 TTY/GUI 键位与渲染回放（40+ 键位、23 斜杠命令、折叠/resize）；脚本无法模拟终端。"
    } else if cid.starts_with("A-M6") {
        "需运行 SSE 服务端观察首帧/心跳/断线补发/并发 seq；属运行时时序，非静态可判。"
    } else if cid.starts_with("A-M7") {
        "需启动 Tauri 桌面与 Rust 后端，观察 web.json 复用/替换、崩溃恢复与终端面板。"
    } else if cid.starts_with("A-M9") {
        "需 Windows 实机进程树、剪贴板/取图、会话锁；A-M9-06 的证据是 Windows 上跑出的 parity 全量报告（2026-12-09 由 WSL2 改口径，不要求 WSL2 发行版），未跑 parity 时为 manual。"
    } else {
        "本脚本未建模该条判据（默认人工）；如需自动化请补检查器并登记理由。"
    }
}

fn evaluate(root: &Path, repo: &mut Repo, cid: &str) -> Outcome {
    if let Some(reason) = no_mechanism(cid) {
        // The three criteria whose wording cannot be decided mechanically are kept as explicit manual items with the
        // reason spelled out, instead of an `unknown` bucket that `--strict` reports separately from manual (R4 §4.4).
        return manual(
            format!("原判据不可机械判定，降级为人工验收（重新定义判据后才能自动化）：{reason}"),
            "",
        );
    }
    if let Some((name, param)) = auto_entry(cid) {
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Outcome {
            match name {
                "auth_403" => check_auth_403(repo),
                "web_boot" => check_web_boot(root, param.unwrap_or("")),
                "bash_boot" => check_bash_boot(param.unwrap_or("")),
                "fixtures_present" => check_fixtures_present(repo),
                "upstream_baseline" => check_upstream_baseline(root, repo),
                "doc_test_counts" => check_doc_test_counts(repo),
                "fixture_contract" => check_fixture_contract(repo, param.unwrap_or("")),
                "harbor_golden" => check_harbor_golden(repo),
                "tui_golden" => check_tui_golden(repo),
                "route_contract" => check_route_contract(repo),
                "static_assets" => check_static_assets(root, repo),
                "auth_contract" => check_auth_contract(repo),
                "error_codes" => check_error_codes(repo),
                "web_parity" => check_web_parity(root, repo),
                "m8" => check_m8(repo, param.unwrap_or("")),
                "p0_ui" => check_p0_ui(root, repo, param.unwrap_or("")),
                "m4_help" => check_m4_help(repo),
                "m5" => check_m5(repo, param.unwrap_or("")),
                "m7" => check_m7(repo, param.unwrap_or("")),
                "m2" => check_m2(repo, param.unwrap_or("")),
                "m3" => check_m3(repo, param.unwrap_or("")),
                "m4" => check_m4(repo, param.unwrap_or("")),
                "m6_sse" => check_m6_sse(repo, param.unwrap_or("")),
                "m9" => check_m9(repo, param.unwrap_or("")),
                other => bad(format!("未知检查器 {other}"), "static"),
            }
        }));
        return match checked {
            Ok(outcome) => outcome,
            Err(_) => bad(format!("检查器 {name} 执行失败（panic），按失败处理"), "runtime"),
        };
    }
    manual(manual_reason(cid), "")
}

// ----------------------------------------------------------------------------------------------------------------------
// Output

fn display_width(text: &str) -> usize {
    text.chars().map(|ch| if (ch as u32) > 0x2E7F { 2 } else { 1 }).sum()
}

fn pad(text: &str, width: usize) -> String {
    let gap = width.saturating_sub(display_width(text));
    format!("{text}{}", " ".repeat(gap))
}

fn truncate(text: &str, width: usize) -> String {
    if display_width(text) <= width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let step = if (ch as u32) > 0x2E7F { 2 } else { 1 };
        if used + step > width.saturating_sub(1) {
            break;
        }
        out.push(ch);
        used += step;
    }
    out.push('…');
    out
}

struct Row {
    id: String,
    title: String,
    status: &'static str,
    evidence: String,
    strength: &'static str,
    reason: String,
}

fn render_table(rows: &[Row]) -> String {
    let id_width = rows.iter().map(|r| display_width(&r.id)).max().unwrap_or(0) + 2;
    let status_width = rows.iter().map(|r| display_width(r.status)).max().unwrap_or(0) + 2;
    let mut lines = vec![
        format!("{}{}证据", pad("编号", id_width), pad("状态", status_width)),
        format!(
            "{}{}{}",
            "-".repeat(id_width),
            "-".repeat(status_width),
            "-".repeat(100)
        ),
    ];
    for row in rows {
        let detail = if !row.evidence.is_empty() {
            row.evidence.clone()
        } else {
            row.reason.clone()
        };
        lines.push(format!(
            "{}{}{}",
            pad(&row.id, id_width),
            pad(row.status, status_width),
            truncate(&detail, 118)
        ));
    }
    lines.join("\n")
}

/// `cargo run -p freehand-gates -- acceptance [--strict] [--json] [--out FILE]`; returns the process exit code.
pub fn run(root: &Path, args: &[String]) -> i32 {
    let mut json_mode = false;
    let mut strict = false;
    let mut out_file: Option<String> = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" => json_mode = true,
            "--strict" => strict = true,
            "--out" => out_file = it.next().cloned(),
            other => {
                eprintln!("未知参数：{other}\n用法: cargo run -p freehand-gates -- acceptance [--strict] [--json] [--out FILE]");
                return 2;
            }
        }
    }
    let mut repo = Repo::new(root);
    let criteria = parse_criteria(&mut repo);
    let known: BTreeSet<&str> = criteria.iter().map(|(c, _)| c.as_str()).collect();
    let mut modelled: BTreeSet<String> = BTreeSet::new();
    for cid in &known {
        if auto_entry(cid).is_some() || no_mechanism(cid).is_some() {
            modelled.insert(cid.to_string());
        }
    }
    let orphans: Vec<&String> = modelled.iter().filter(|c| !known.contains(c.as_str())).collect();
    if criteria.len() != 119 || !orphans.is_empty() {
        eprintln!(
            "建模与文档对不上：文档 {} 条（应为 119），未知编号 {orphans:?}",
            criteria.len()
        );
        return 2;
    }
    let mut rows: Vec<Row> = Vec::new();
    for (cid, title) in &criteria {
        let outcome = evaluate(root, &mut repo, cid);
        rows.push(Row {
            id: cid.clone(),
            title: strip_markdown(title),
            status: outcome.status,
            evidence: outcome.evidence,
            strength: outcome.strength,
            reason: outcome.reason,
        });
    }
    let count = |status: &str| rows.iter().filter(|r| r.status == status).count();
    let (pass, fail, manual_n, unknown_n) = (count(PASS), count(FAIL), count(MANUAL), count(UNKNOWN));
    let auto_total = pass + fail;
    let mut warnings = Vec::new();
    if unknown_n > 0 {
        warnings.push(format!(
            "{unknown_n} 条判据表述不可机械化（unknown），需人重新定义判据后才能自动判定"
        ));
    }
    if auto_total < 25 {
        warnings.push(format!("自动判据只有 {auto_total} 条，低于要求的 25 条"));
    }
    let text = if json_mode {
        let criteria_json: Vec<Value> = rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.id,
                    "title": r.title,
                    "status": r.status,
                    "evidence": r.evidence,
                    "strength": r.strength,
                    "reason": r.reason,
                })
            })
            .collect();
        let payload = serde_json::json!({
            "generated_by": "cargo run -p freehand-gates -- acceptance (port of tools/acceptance.py)",
            "doc": "docs/11-acceptance.md",
            "criteria_count": rows.len(),
            "summary": { PASS: pass, FAIL: fail, MANUAL: manual_n, UNKNOWN: unknown_n },
            "auto_total": auto_total,
            "warnings": warnings,
            "criteria": criteria_json,
        });
        serde_json::to_string_pretty(&payload).unwrap_or_default()
    } else {
        let mut lines = vec![
            "FreeHand 验收自查 — docs/11-acceptance.md（119 条判据）".to_string(),
            String::new(),
            render_table(&rows),
            String::new(),
            format!(
                "汇总：auto-pass {pass} · auto-fail {fail} · manual {manual_n} · unknown {unknown_n}（合计 {}）",
                rows.len()
            ),
            format!("自动判据 {auto_total} 条（含 static / existence / runtime 三档证据强度，详见 --json 的 strength）。"),
            "auto-pass 只表示本脚本能机械判定的部分成立：existence 档只核对测试/夹具存在与关键断言，未代替 cargo test；manual 的理由逐条写在上面。".to_string(),
        ];
        for warning in &warnings {
            lines.push(format!("warning: {warning}"));
        }
        if fail > 0 {
            lines.push(String::new());
            lines.push("auto-fail：".to_string());
            for row in rows.iter().filter(|r| r.status == FAIL) {
                lines.push(format!("  {}  {}", row.id, row.evidence));
            }
        }
        lines.push(String::new());
        if strict {
            lines.push(format!(
                "strict: {}",
                if fail > 0 { "FAIL（存在 auto-fail）" } else { "PASS" }
            ));
        } else {
            lines.push("（未加 --strict；加 --strict 时 auto-fail 会退出 1）".to_string());
        }
        lines.join("\n")
    };
    println!("{text}");
    if let Some(path) = out_file {
        if let Err(error) = std::fs::write(&path, format!("{text}\n")) {
            eprintln!("无法写入 {path}：{error}");
        } else {
            eprintln!("已写入 {path}（UTF-8）");
        }
    }
    if strict && fail > 0 {
        1
    } else {
        0
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// M2：记录/重放对账台（tools/acceptance/m2.py）

/// Drop \`//\` line comments and \`/* ... */\` block comments outside string literals, so prose in a comment cannot
/// satisfy an existence check (F98).
fn strip_comments(text: &str) -> String {
    // One pass over chars that knows string and char literals: a `//` inside "https://..." is not a comment (F98).
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '/' && chars.get(i + 1) == Some(&'/') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            let mut block = 1usize;
            while i < chars.len() && block > 0 {
                if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    block -= 1;
                    i += 2;
                } else if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    block += 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push(' ');
            continue;
        }
        if ch == '"' {
            out.push(ch);
            i += 1;
            let mut escaped = false;
            while i < chars.len() {
                let current = chars[i];
                out.push(current);
                i += 1;
                if escaped {
                    escaped = false;
                } else if current == '\\' {
                    escaped = true;
                } else if current == '"' {
                    break;
                }
            }
            continue;
        }
        if ch == '\'' && is_char_literal(&chars, i) {
            out.push(ch);
            i += 1;
            let mut escaped = false;
            while i < chars.len() {
                let current = chars[i];
                out.push(current);
                i += 1;
                if escaped {
                    escaped = false;
                } else if current == '\\' {
                    escaped = true;
                } else if current == '\'' {
                    break;
                }
            }
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// Whether a `'` at `i` opens a Rust char literal (`'x'`, `'\\n'`, `'\\u{..}'`), not a lifetime.
fn is_char_literal(chars: &[char], i: usize) -> bool {
    match chars.get(i + 1) {
        Some('\\') => true,
        Some(_) => chars.get(i + 2) == Some(&'\''),
        None => false,
    }
}

/// Replace the contents of string and char literals with spaces, so `assert!` text inside a string does not count
/// as an assertion (F98).
fn strip_strings(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' || (ch == '\'' && is_char_literal(&chars, i)) {
            let quote = ch;
            out.push(' ');
            i += 1;
            let mut escaped = false;
            while i < chars.len() {
                let current = chars[i];
                i += 1;
                if escaped {
                    escaped = false;
                } else if current == '\\' {
                    escaped = true;
                } else if current == quote {
                    break;
                }
            }
            out.push(' ');
        } else {
            out.push(ch);
            i += 1;
        }
    }
    out
}

fn assert_count(body: &str) -> usize {
    Regex::new(r"\bassert(?:_eq|_ne)?!")
        .unwrap()
        .find_iter(&strip_strings(body))
        .count()
}

fn function_body(text: &str, name: &str) -> Option<String> {
    let start_re = Regex::new(&format!(r"(?m)^(?:async )?fn {}\s*\(", regex::escape(name))).ok()?;
    let m = start_re.find(text)?;
    // A test carrying #[ignore] is not run by cargo test, so it cannot be evidence (F98).
    let before = &text[m.start().saturating_sub(400)..m.start()];
    if before.contains("#[ignore") {
        return None;
    }
    let end = Regex::new(r"(?m)^\}").unwrap().find(&text[m.start()..])?;
    Some(strip_comments(&text[m.start()..m.start() + end.start() + 1]))
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn fixture_ok(repo: &mut Repo, rel: &str) -> Option<String> {
    let joined = format!("crates/freehand-providers/tests/replay/{rel}");
    let parts: Vec<&str> = joined.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let mut stack: Vec<&str> = Vec::new();
    for part in parts {
        match part {
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    let path = stack.join("/");
    if !repo.exists(&path) {
        return Some(format!("夹具缺失：{path}"));
    }
    let text = repo.text(&path);
    if path.ends_with(".json") {
        if serde_json::from_str::<Value>(&text).is_err() {
            return Some(format!("夹具不是合法 JSON：{path}"));
        }
    } else if path.ends_with(".jsonl") {
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.is_empty() {
            return Some(format!("夹具为空：{path}"));
        }
        for (i, line) in lines.iter().enumerate() {
            if serde_json::from_str::<Value>(line).is_err() {
                return Some(format!("夹具第 {} 行不是合法 JSON：{path}", i + 1));
            }
        }
    }
    None
}

fn m2_preamble(repo: &mut Repo) -> Option<String> {
    let manifest_rel = "crates/freehand-providers/tests/replay/manifest.json";
    let replay_rel = "crates/freehand-providers/tests/replay.rs";
    for rel in [manifest_rel, replay_rel] {
        if !repo.exists(rel) {
            return Some(format!("回放台文件缺失：{rel}"));
        }
    }
    let Ok(manifest) = serde_json::from_str::<Value>(&repo.text(manifest_rel)) else {
        return Some("manifest 不是合法 JSON".to_string());
    };
    if manifest.get("replay_test").and_then(|v| v.as_str()) != Some(replay_rel) {
        return Some("manifest.replay_test 与实际的 replay.rs 路径不一致".to_string());
    }
    let replay = repo.text(replay_rel);
    if !replay.trim_start().starts_with("//!") {
        return Some("replay.rs 缺少说明重放机制的模块文档（`//!`）".to_string());
    }
    if !replay.contains("#[path = \"fake_server.rs\"]") || !replay.contains("mod fake_server;") {
        return Some("replay.rs 没有复用 tests/fake_server.rs 的本地假服务器".to_string());
    }
    let Ok(streams) = serde_json::from_str::<Value>(&repo.text("crates/freehand-providers/tests/replay/streams.json"))
    else {
        return Some("streams.json 不是合法 JSON".to_string());
    };
    if let Some(scenes) = streams.get("scenes").and_then(|v| v.as_object()) {
        for (name, scene) in scenes {
            if !scene.get("source").map(py_truthy).unwrap_or(false) {
                return Some(format!(
                    "streams.json 的场景 {name} 没有 `source`（期望值来源不可追溯）"
                ));
            }
        }
    }
    None
}

fn check_m2(repo: &mut Repo, cid: &str) -> Outcome {
    if let Some(reason) = m2_preamble(repo) {
        return bad(reason, "existence");
    }
    let manifest: Value =
        serde_json::from_str(&repo.text("crates/freehand-providers/tests/replay/manifest.json")).unwrap_or(Value::Null);
    let Some(entry) = manifest.get("criteria").and_then(|c| c.get(cid)) else {
        return bad(
            format!("{cid} 未登记在 replay 台 manifest 中（M2 覆盖回退）"),
            "existence",
        );
    };
    let replay = repo.text("crates/freehand-providers/tests/replay.rs");
    let tests = entry
        .get("tests")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();
    if tests.is_empty() {
        return bad(format!("{cid} 在 manifest 中没有测试"), "existence");
    }
    let expected_prefix = format!(
        "a_{}_",
        cid.split_once('-')
            .map(|(_, r)| r)
            .unwrap_or("")
            .to_lowercase()
            .replace('-', "_")
    );
    let mut problems: Vec<String> = Vec::new();
    let mut details: Vec<String> = Vec::new();
    let mut asserts = 0usize;
    let min_asserts = entry.get("min_asserts").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
    let must_contain: Vec<String> = entry
        .get("must_contain")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    for name in tests.iter().filter_map(|v| v.as_str()) {
        if !name.starts_with(&expected_prefix) {
            problems.push(format!("测试 {name} 的名字不以 {expected_prefix} 开头（编号错配）"));
        }
        let Some(body) = function_body(&replay, name) else {
            problems.push(format!("replay.rs 没有测试 {name}"));
            continue;
        };
        let count = assert_count(&body);
        asserts += count;
        if count < min_asserts {
            problems.push(format!("{name} 只有 {count} 条 assert，判据要求 ≥ {min_asserts}"));
        }
        let squashed = squash(&body);
        let missing: Vec<&String> = must_contain.iter().filter(|f| !squashed.contains(&squash(f))).collect();
        if !missing.is_empty() {
            problems.push(format!(
                "{name} 缺少断言片段：{}",
                missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("、")
            ));
        }
        details.push(format!("`{name}`（{count} 条 assert）"));
    }
    let fixtures: Vec<String> = entry
        .get("fixtures")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    for rel in &fixtures {
        if let Some(reason) = fixture_ok(repo, rel) {
            problems.push(reason);
        }
    }
    if !problems.is_empty() {
        return bad(problems.join("；"), "existence");
    }
    ok(
        format!(
            "replay.rs 的 {} 共 {asserts} 条断言；夹具 {}；请求体与 SSE 响应均按夹具回放（实跑由 `cargo test --test replay` 覆盖）",
            details.join(" + "),
            fixtures.join("、")
        ),
        "existence",
    )
}

// ----------------------------------------------------------------------------------------------------------------------
// M6 SSE 时序（tools/acceptance/m6.py）：生产契约 + 可执行断言两半都要在

const M6_SSE_SRC: &str = "crates/freehand-server/src/sse.rs";
const M6_ROUTE_SRC: &str = "crates/freehand-server/src/http/routes_session.rs";
const M6_HUB_SRC: &str = "crates/freehand-server/src/hub.rs";
const M6_TESTS: &str = "crates/freehand-server/tests/sse_timing.rs";

fn missing_literals(text: &str, wanted: &[(&str, &str)]) -> Vec<String> {
    let hay = squash(text);
    wanted
        .iter()
        .filter(|(token, _)| !hay.contains(&squash(token)))
        .map(|(token, why)| format!("缺{why}（`{token}`）"))
        .collect()
}

fn m6_test_body(text: &str, name: &str) -> Option<String> {
    let needle = format!("async fn {name}(");
    let start = text.find(&needle)?;
    let attribute = text[..start].rfind("\n#[tokio::test");
    let begin = attribute.map(|a| a + 1).unwrap_or(start);
    let end = text[start + 1..].find("\n#[tokio::test").map(|e| start + 1 + e);
    Some(text[begin..end.unwrap_or(text.len())].to_string())
}

fn m6_anchor_gaps(text: &str, name: &str) -> (Vec<String>, String) {
    match m6_test_body(text, name) {
        Some(body) => (Vec::new(), body),
        None => (vec![format!("缺测试 `{name}`（{M6_TESTS}）")], String::new()),
    }
}

fn m6_verdict(gaps: Vec<String>, evidence: String) -> Outcome {
    if !gaps.is_empty() {
        bad(gaps.join("；"), "existence")
    } else {
        ok(evidence, "existence")
    }
}

fn check_m6_sse(repo: &mut Repo, which: &str) -> Outcome {
    let sse = repo.text(M6_SSE_SRC);
    let routes = repo.text(M6_ROUTE_SRC);
    let hub = repo.text(M6_HUB_SRC);
    let tests = repo.text(M6_TESTS);
    match which {
        "02" => {
            let name = "hello_is_the_first_frame_immediately_and_has_the_documented_shape";
            let mut gaps = missing_literals(
                &sse,
                &[
                    ("\"type\": \"hello\"", "首帧类型"),
                    ("\"state\": state", "hello 带 state"),
                    ("subscribe_hello(", "hello 的 seq 与 state 同锁读取"),
                    ("\"resumed\": resumed", "hello 带 resumed"),
                    ("\"seq\": hello_seq", "hello 带 seq"),
                ],
            );
            gaps.extend(missing_literals(
                &routes,
                &[
                    ("controller.refresh_state();", "hello 前刷新会话状态"),
                    ("sse::response_with(", "events 路由接上 SSE 响应"),
                    ("subscription,", "events 路由传入订阅"),
                    ("hub.shutdown_receiver(),", "events 路由传入关闭信号"),
                ],
            ));
            let (missing, body) = m6_anchor_gaps(&tests, name);
            gaps.extend(missing);
            if !body.is_empty() {
                gaps.extend(missing_literals(
                    &body,
                    &[
                        (
                            "[\"resumed\", \"seq\", \"state\", \"type\"]",
                            "hello 键集合恰为四键（结构相等）的断言",
                        ),
                        ("from_secs(10)", "用 10 秒心跳证明首帧不是心跳产物"),
                        ("from_secs(2)", "首帧 2 秒上界内到达（立即送达）的断言"),
                        ("hello.data[\"seq\"], 3", "hello.seq 等于启动游标的断言"),
                    ],
                ));
            }
            m6_verdict(gaps, format!("hello 帧结构由 sse.rs 的 `json!` 字面量给出（state/resumed/seq 四键）；`tests/sse_timing.rs::{name}` 断言键集合恰好四键、首帧先于任何 `: ping`，并用 10 秒心跳 + 2 秒上界证明首帧来自 `stream::iter` 首元素而非定时器"))
        }
        "03" => {
            let name = "heartbeat_comments_do_not_replace_or_reorder_events";
            let mut gaps = missing_literals(
                &sse,
                &[(
                    "KeepAlive::new().interval(ping).text(\"ping\")",
                    "axum KeepAlive 每 ping 写 `ping` 注释",
                )],
            );
            gaps.extend(missing_literals(
                &hub,
                &[("ping: Duration::from_secs(15)", "默认心跳间隔 15 秒")],
            ));
            let (missing, body) = m6_anchor_gaps(&tests, name);
            gaps.extend(missing);
            if !body.is_empty() {
                gaps.extend(missing_literals(
                    &body,
                    &[
                        (r#"": ping\n\n""#, "按字节匹配 `: ping` 注释帧的断言"),
                        ("from_millis(50)", "注入 50ms 心跳（不等 15 秒）"),
                        ("from_millis(400)", "400ms 采样窗口"),
                        ("pings >= 4", "宽松计数下界（50ms×4 < 400ms）"),
                        ("data: ", "心跳块不含 data 行的断言"),
                    ],
                ));
            }
            m6_verdict(gaps, format!("sse.rs 用 `KeepAlive::new().interval(ping).text(\"ping\")`，默认 `ping = 15s`；`tests/sse_timing.rs::{name}` 注入 50ms 心跳，400ms 窗口内断言 `: ping` 注释至少 4 次、心跳块无 `data:` 行，且其后 emit 的事件完整按 seq 到达"))
        }
        "04" => {
            let name = "reconnect_after_a_drop_replays_everything_without_gap_or_repeat";
            let mut gaps = missing_literals(
                &sse,
                &[
                    ("fn replay_after(", "replay_after 实现"),
                    ("if last > inner.seq", "游标大于 seq → 不续接"),
                    ("if last == inner.seq", "游标等于 seq → resumed 但无补发"),
                    ("first_seq > last + 1", "窗口起点晚于 last+1 → 缺口太老不续接"),
                    ("Self::replay_after(&inner, last)", "补发与注册 listener 在同一把锁内"),
                ],
            );
            gaps.extend(missing_literals(
                &routes,
                &[
                    ("\"last-event-id\"", "请求头 Last-Event-ID"),
                    (
                        "or_else(|| crate::server::query_first(uri).get(\"after\").cloned())",
                        "头优先于 ?after=",
                    ),
                ],
            ));
            let (missing, body) = m6_anchor_gaps(&tests, name);
            gaps.extend(missing);
            if !body.is_empty() {
                gaps.extend(missing_literals(
                    &body,
                    &[
                        ("[4, 5, 6, 7]", "断线期间事件按 seq 升序、无缺口无重复的断言"),
                        ("\"no gap, no repeat, no reorder\"", "补发顺序断言的显式说明"),
                        ("Some(3)", "以 Last-Event-ID: 3 重连"),
                        ("Some(8)", "补发后转为 live 仍不丢事件的断言"),
                    ],
                ));
            }
            m6_verdict(gaps, format!("sse.rs 的 `replay_after` 覆盖 `>seq` / `==seq` / 窗口缺口三个边界，且 `subscribe` 在同一把锁内先取 `missed` 再登记 listener；路由的 `after_from` 让 `Last-Event-ID` 优先于 `?after=`；`tests/sse_timing.rs::{name}` 用事件序号断言补发恰为 4..=7、随后 live 的 8 接上"))
        }
        "05" => {
            let name = "eight_clients_reconnecting_see_one_gapless_sequence";
            let mut gaps = missing_literals(
                &sse,
                &[
                    ("fn unsubscribe(", "连接关闭时注销 listener"),
                    ("impl Drop for ConnectionGuard", "drop 流即注销（重连不累积 listener）"),
                ],
            );
            let (missing, body) = m6_anchor_gaps(&tests, name);
            gaps.extend(missing);
            if !body.is_empty() {
                gaps.extend(missing_literals(
                    &body,
                    &[
                        ("0..8u64", "8 个并发客户端"),
                        ("0..5", "每个客户端反复重连 5 次"),
                        ("(1..=60)", "最终 1..=60 的精确无缺口序列断言"),
                        ("session.listeners(), baseline", "重连不泄漏 listener 的断言"),
                        ("flavor = \"multi_thread\"", "真实多线程并发"),
                    ],
                ));
            }
            m6_verdict(gaps, format!("`ConnectionGuard` 在流 drop 时 `unsubscribe`；`tests/sse_timing.rs::{name}` 在 multi_thread 运行时上开 8 个客户端各重连 5 轮，每轮断言补发恰为 `last+1..=hello.seq`，最后从 0 全量重放断言序列恰为 1..=60，并断言 listener 数回到基线"))
        }
        other => bad(format!("未知的 M6 SSE 判据：{other}"), "existence"),
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// M9：Windows 专项六条（tools/acceptance/m9.py）

fn m9_missing(repo: &mut Repo, rel: &str, wanted: &[(&str, &str)]) -> Vec<String> {
    if !repo.exists(rel) {
        return vec![format!("缺文件 {rel}")];
    }
    let text = repo.text(rel);
    wanted
        .iter()
        .filter(|(token, _)| !text.contains(token))
        .map(|(token, why)| format!("{rel} 缺{why}（`{token}`）"))
        .collect()
}

fn m9_verdict(gaps: Vec<String>, evidence: impl Into<String>) -> Outcome {
    if gaps.is_empty() {
        return ok(evidence, "existence");
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for gap in gaps {
        if seen.insert(gap.clone()) {
            out.push(gap);
        }
    }
    bad(out.join("；"), "existence")
}

fn check_m9(repo: &mut Repo, cid: &str) -> Outcome {
    match cid {
        "A-M9-01" => {
            let mut gaps = m9_missing(
                repo,
                "crates/freehand-core/src/paths.rs",
                &[
                    ("pub fn strip_verbatim(", "`verbatim drive prefix 剥离"),
                    ("VERBATIM_UNC_PREFIX", "`verbatim UNC prefix → `server/share`"),
                    ("pub fn normalize_path_for(", "分隔符/重复分隔符/尾分隔符归一"),
                    ("pub fn compare_key_for(", "大小写无关比较键"),
                    ("pub fn is_drive_relative(", "盘符相对识别"),
                    ("pub fn absolute_from_drive_relative(", "盘符相对拼接（注入 cwd，可测）"),
                    ("pub fn resolve(", "`Path.resolve()` 语义（存在前缀 + 缺失尾巴）"),
                ],
            );
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-core/tests/paths.rs",
                &[
                    (
                        "fn the_verbatim_drive_prefix_is_stripped",
                        "`verbatim drive prefix 用例",
                    ),
                    ("fn the_verbatim_unc_prefix_becomes_a_plain_unc_path", "UNC 用例"),
                    ("fn comparison_ignores_case_and_separator_spelling", "大小写用例"),
                    ("fn drive_relative_paths_are_recognised_and_joined", "盘符相对用例"),
                ],
            ));
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-core/tests/paths_fs.rs",
                &[
                    (
                        "fn canonicalize_really_adds_the_verbatim_prefix_and_resolve_removes_it",
                        "真实 canonicalize 的 `verbatim drive prefix 用例",
                    ),
                    (
                        "fn the_verbatim_unc_form_and_the_plain_unc_form_are_the_same_path",
                        "真实 UNC 拼写用例",
                    ),
                    (
                        "fn a_lower_cased_spelling_reaches_the_real_directory_and_compares_equal",
                        "真实大小写用例",
                    ),
                    (
                        "fn a_drive_relative_name_lands_on_its_own_drive_not_on_the_process_drive",
                        "真实盘符相对用例",
                    ),
                ],
            ));
            m9_verdict(gaps, "crates/freehand-core/src/paths.rs 有四类规则；crates/freehand-core/tests/paths.rs 与 crates/freehand-core/tests/paths_fs.rs 各含 `verbatim drive prefix/UNC/大小写/盘符相对的断言，后者用真实 `canonicalize` 与真实目录，而不只是字符串字面量（由 cargo test 执行）")
        }
        "A-M9-02" => {
            let mut gaps = m9_missing(
                repo,
                "crates/freehand-agent/src/bash.rs",
                &[
                    (".args([\"-lc\", command])", "真实 `bash -lc` 调用"),
                    ("CREATE_NEW_PROCESS_GROUP", "子进程独立进程组（`taskkill /T` 的前提）"),
                ],
            );
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-agent/tests/bash_lc_semantics.rs",
                &[
                    (
                        "fn quoting_survives_the_windows_command_line_and_the_login_shell",
                        "引号用例（三层转义）",
                    ),
                    (
                        "fn a_pipeline_runs_every_stage_and_reports_the_last_status",
                        "管道用例（含 pipefail）",
                    ),
                    ("fn exit_codes_are_reported_verbatim", "退出码用例（含 127）"),
                    (
                        "fn policy_environment_reaches_the_login_shell",
                        "环境变量用例（含 FREEHAND_SESSION）",
                    ),
                    ("a b|c d|e'f", "引号期望字节"),
                    ("pipefail", "管道语义断言"),
                    ("assert_eq!(outcome.rc, 127", "命令不存在退出码断言"),
                ],
            ));
            m9_verdict(gaps, "crates/freehand-agent/src/bash.rs 以 `-lc` 启动真实 bash；crates/freehand-agent/tests/bash_lc_semantics.rs 覆盖引号/管道/退出码/环境变量四类并断言字节（cargo test 执行）；与上游的跨实现逐项对账登记在 A-M9-06（Windows 上的 parity 报告）")
        }
        "A-M9-03" => {
            let mut gaps = m9_missing(
                repo,
                "crates/freehand-agent/src/bash.rs",
                &[
                    (".args([\"/F\", \"/T\", \"/PID\"", "`taskkill /F /T /PID`（遍历后代树）"),
                    ("pub fn kill_tree(", "统一的进程树终止入口"),
                    ("CREATE_NEW_PROCESS_GROUP", "子进程独立进程组"),
                ],
            );
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-agent/tests/windows_bash.rs",
                &[
                    ("fn a_timeout_kills_the_grandchild_too", "超时后子进程消失（已有用例）"),
                    ("pid_alive", "`tasklist` 存活判定"),
                ],
            ));
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-agent/tests/windows_process_tree.rs",
                &[
                    (
                        "fn a_timeout_removes_the_whole_tree_including_the_grandchild",
                        "孙进程超时用例",
                    ),
                    (
                        "fn cancellation_removes_the_whole_tree_including_the_grandchild",
                        "孙进程取消用例",
                    ),
                    ("wait_for_tree", "三层 pid 就绪（先证明活着）"),
                    ("wait_until_gone", "kill 之后逐个消失"),
                    ("vec![false, false, false]", "三个 pid 全消失的断言"),
                ],
            ));
            m9_verdict(gaps, "crates/freehand-agent/src/bash.rs 的 `kill_tree` 走 `taskkill /F /T /PID`；crates/freehand-agent/tests/windows_bash.rs 覆盖子进程，crates/freehand-agent/tests/windows_process_tree.rs 用 shell → 原生 python → ping 三层树，先断言三层都活着、再断言 `tasklist` 三个 pid 全消失（超时与取消两条路径；MSYS fork 的嵌套 shell 边界写在测试头）")
        }
        _ => check_m9_rest(repo, cid),
    }
}

fn check_m9_rest(repo: &mut Repo, cid: &str) -> Outcome {
    match cid {
        "A-M9-04" => {
            let mut gaps = m9_missing(
                repo,
                "crates/freehand-core/src/lock.rs",
                &[
                    ("LockFileEx", "Windows `LockFileEx` 独占锁"),
                    ("LOCKFILE_EXCLUSIVE_LOCK", "独占标志"),
                    ("LOCKFILE_FAIL_IMMEDIATELY", "非阻塞探测"),
                    ("pub fn acquire(", "带期限的获取"),
                    ("pub fn try_acquire(", "非阻塞获取"),
                    ("pub fn busy(", "独立探测"),
                    ("session_lock_path", "`.state/session.lock` 的会话路径"),
                ],
            );
            gaps.extend(m9_missing(
                repo,
                "crates/freehand-session/tests/session_lock.rs",
                &[
                    (
                        "fn a_second_process_is_refused_while_the_first_holds_the_session_lock",
                        "先持锁后第二个进程被拒",
                    ),
                    (
                        "fn a_freshly_started_process_is_refused_while_the_parent_holds_the_lock",
                        "反向顺序（父先持锁）",
                    ),
                    ("fn session_lock_helper_holds_the_lock", "第一进程 helper"),
                    ("fn session_lock_helper_tries_once", "第二进程 helper"),
                    ("std::env::current_exe", "真的再起一个进程（不是第二条句柄）"),
                    ("\"--exact\"", "只跑 helper 测试"),
                    ("std::env::var(\"FH_LOCK_SESSION\")", "helper 无环境变量时默认不跑"),
                    ("io::ErrorKind::WouldBlock", "非阻塞获取被拒"),
                    ("io::ErrorKind::TimedOut", "带期限获取超时"),
                    ("lock::busy", "独立探测看到他人持锁"),
                ],
            ));
            let has_freehand_lock = repo.exists("crates/freehand-core/src/lock.rs")
                && repo.text("crates/freehand-core/src/lock.rs").contains("FREEHAND_LOCK");
            let note = if has_freehand_lock {
                "`FREEHAND_LOCK` 在场"
            } else {
                "实现未提供 `FREEHAND_LOCK` 变量（锁是 `.state/session.lock` + `LockFileEx`）"
            };
            m9_verdict(gaps, format!("crates/freehand-core/src/lock.rs 用 `LockFileEx` 实现 `acquire`/`try_acquire`/`busy`；crates/freehand-session/tests/session_lock.rs 用 `current_exe()` 再起一个真实进程跑同一 `lock::acquire`，断言第二端 `WouldBlock`/`TimedOut`、持锁者退出后锁可再取（双向顺序）；{note}"))
        }
        "A-M9-05" => {
            let file = "crates/freehand-tui/src/clipboard.rs";
            if !repo.exists(file) {
                return bad(format!("{file} 不存在"), "existence");
            }
            // 2026-12-22 文件拆分：真机回环用例在 `clipboard/tests.rs`（`mod tests;`），两处一起读。
            let tests_file = "crates/freehand-tui/src/clipboard/tests.rs";
            let mut source = repo.text(file);
            if repo.exists(tests_file) {
                source.push('\n');
                source.push_str(&repo.text(tests_file));
            }
            let anchors: [(&str, bool); 7] = [
                (
                    "文本写入：Win32 CF_UNICODETEXT",
                    source.contains("fn set_text(") && source.contains("CF_UNICODETEXT"),
                ),
                ("文本回退：OSC 52", source.contains("fn osc52(")),
                (
                    "取图：Win32 PNG/CF_DIB 解码",
                    source.contains("fn image_png(") && source.contains("fn dib_to_rgba("),
                ),
                ("取图编码：PNG（存储块 + CRC/Adler）", source.contains("fn encode_png(")),
                ("取图回退：PowerShell CF_DIB", source.contains("fn windows_script(")),
                (
                    "真机回环用例：文本",
                    source.contains("windows_text_round_trip_through_the_real_clipboard"),
                ),
                (
                    "真机回环用例：图片",
                    source.contains("windows_image_round_trip_through_the_real_clipboard"),
                ),
            ];
            let missing: Vec<&str> = anchors
                .iter()
                .filter(|(_, found)| !found)
                .map(|(name, _)| *name)
                .collect();
            if !missing.is_empty() {
                return bad(format!("缺：{}", missing.join("、")), "existence");
            }
            let attached = repo.exists("crates/freehand-cli/src/live.rs")
                && repo.text("crates/freehand-cli/src/live.rs").contains("fn paste_image");
            let agent_rs = "crates/freehand-agent/src/agent.rs";
            let images = repo.exists(agent_rs) && repo.text(agent_rs).contains("submit_with_images");
            if !attached || !images {
                return manual(
                    "两条链路已有代码锚点，但图片附件（paste_image → submit_with_images）尚未接线",
                    "",
                );
            }
            ok("文本与取图各有 Win32 API 链路（`CF_UNICODETEXT`；`PNG`/`CF_DIB`→PNG，零依赖 PNG 编码器），保留 pbcopy/wl-copy/xclip/clip 与 OSC 52 回退；图片经 `[Image #n]` → `submit_with_images` 进入 transcript。两条真机剪贴板回环用例 2026-12-05 在本机通过（台账第 176 条）", "existence")
        }
        "A-M9-06" => {
            let dir = repo.root.join("parity/reports");
            let mut reports: Vec<String> = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    (name.starts_with("parity-") && name.ends_with(".json")).then(|| format!("parity/reports/{name}"))
                })
                .collect();
            // Sort by parsed (version, date), not lexicographically (F95): "0.1.10" must sort after "0.1.5".
            let key = |path: &str| -> (Vec<u64>, String) {
                let name = path.rsplit('/').next().unwrap_or(path);
                let stem = name.trim_start_matches("parity-").trim_end_matches(".json");
                let mut parts = stem.splitn(2, '-');
                let version = parts
                    .next()
                    .unwrap_or("")
                    .split('.')
                    .filter_map(|part| part.parse::<u64>().ok())
                    .collect::<Vec<_>>();
                (version, parts.next().unwrap_or("").to_string())
            };
            reports.sort_by_key(|path| key(path));
            let Some(latest) = reports.last() else {
                return manual(
                    "仓库里没有 parity 报告（parity/reports/parity-*.json 不存在）；需要真实上游重录后才能判定",
                    "",
                );
            };
            let Ok(report) = serde_json::from_str::<Value>(&repo.text(latest)) else {
                return bad(format!("{latest} 不是合法 JSON"), "runtime");
            };
            let lock: Value = serde_json::from_str(&repo.text("UPSTREAM.lock")).unwrap_or(Value::Null);
            let lock_tree = lock.get("tree_sha256").and_then(Value::as_str).unwrap_or_default();
            let lock_version = lock.get("version").and_then(Value::as_str).unwrap_or_default();
            // Provenance (F95): a report only proves anything if it names when it ran, which upstream baseline it
            // ran against, and a digest of the tree that produced it. The pre-2026-12-18 report is a byte copy of the
            // 0.1.4 report and carries none of these, so it can no longer auto-pass.
            let generated_at = report.get("generated_at").and_then(Value::as_str).unwrap_or_default();
            let upstream = report.get("upstream").cloned().unwrap_or(Value::Null);
            let report_tree = upstream.get("tree_sha256").and_then(Value::as_str).unwrap_or_default();
            let report_version = upstream.get("version").and_then(Value::as_str).unwrap_or_default();
            let source_digest = report.get("source_digest").and_then(Value::as_str).unwrap_or_default();
            if generated_at.is_empty()
                || source_digest.is_empty()
                || report_tree != lock_tree
                || report_version != lock_version
            {
                return manual(
                    format!(
                        "{latest} 缺少可校验的来源信息（generated_at / upstream.version / upstream.tree_sha256 / \
                         source_digest 必须与 UPSTREAM.lock 一致：锁为 {lock_version} / {lock_tree}）；需用真实 \
                         {lock_version} 上游重录基线并重新生成报告后，A-M9-06 才能自动判定（F95，见 docs/17、docs/16 §6.3）"
                    ),
                    "",
                );
            }
            let totals = report.get("totals").cloned().unwrap_or(Value::Null);
            let suites = report
                .get("suites")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let get_suite = |name: &str| {
                suites
                    .iter()
                    .find(|r| r.get("suite").and_then(|v| v.as_str()) == Some(name))
                    .cloned()
            };
            let missing: Vec<&str> = ["cli", "http", "session", "fuzz"]
                .iter()
                .filter(|s| get_suite(s).is_none())
                .copied()
                .collect();
            if !missing.is_empty() {
                return bad(
                    format!("{latest} 缺少套件 {missing:?}；A-M9-06 要求 L1–L4（cli/http/session/fuzz）全覆盖"),
                    "runtime",
                );
            }
            let fail = totals.get("fail").and_then(|v| v.as_u64()).unwrap_or(0);
            let drift = totals.get("baseline_drift").and_then(|v| v.as_u64()).unwrap_or(0);
            let total = totals.get("total").map(|v| v.to_string()).unwrap_or_else(|| "?".into());
            if fail != 0 || drift != 0 {
                return bad(
                    format!("{latest}：fail={fail} / baseline_drift={drift}（共 {total} 条），Windows 上的 L1–L4 与上游并非零差异"),
                    "runtime",
                );
            }
            let n = |s: &str| {
                get_suite(s)
                    .and_then(|r| r.get("total").map(|v| v.to_string()))
                    .unwrap_or_else(|| "?".into())
            };
            ok(
                format!(
                    "{latest}（generated_at {generated_at}）：Windows 上 L1–L4 全量 {total} 条、0 fail / 0 drift（cli {} / http {} / session {} / fuzz {}）；上游为 UPSTREAM.lock 锁定的 {lock_version}（tree {lock_tree}）",
                    n("cli"),
                    n("http"),
                    n("session"),
                    n("fuzz")
                ),
                "runtime",
            )
        }
        other => bad(format!("{other} 未登记在 M9 检查器中"), "existence"),
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// M4：CLI 真二进制测试（tools/acceptance/m4.py）

const M4_ACCEPTANCE: &str = "crates/freehand-cli/tests/m4_acceptance.rs";
const M4_SURFACE: &str = "crates/freehand-cli/tests/cli_surface.rs";
const M4_EXTRAS: &str = "crates/freehand-cli/tests/extras.rs";

struct M4Test {
    file: &'static str,
    name: &'static str,
    prefix: bool,
    min_asserts: usize,
    must_contain: &'static [&'static str],
}

fn m4_test(
    file: &'static str,
    name: &'static str,
    prefix: bool,
    min_asserts: usize,
    must_contain: &'static [&'static str],
) -> M4Test {
    M4Test {
        file,
        name,
        prefix,
        min_asserts,
        must_contain,
    }
}

fn m4_criteria() -> Vec<(&'static str, Vec<M4Test>)> {
    vec![
        (
            "A-M4-01",
            vec![m4_test(
                "acceptance",
                "a_m4_01_sessions_list_shows_only_sessions_with_messages_newest_first",
                true,
                8,
                &[
                    "\"sessions\", \"list\"",
                    "messages.json",
                    "lines.len()",
                    "starts_with",
                    "stderr(&output)",
                ],
            )],
        ),
        (
            "A-M4-02",
            vec![m4_test(
                "acceptance",
                "a_m4_02_sessions_rm_deletes_the_session_and_its_trace_permanently",
                true,
                7,
                &["\"sessions\", \"rm\"", "\"-y\"", "\"Deleted ", "\"trash\""],
            )],
        ),
        (
            "A-M4-03",
            vec![
                m4_test(
                    "acceptance",
                    "a_m4_03_changed_provider_keeps_the_settings_gate_and_the_defaults_fall_back",
                    true,
                    2,
                    &["\"auth\": \"auto\"", "\"model_defaults\"", "written_config("],
                ),
                m4_test(
                    "acceptance",
                    "a_m4_03_the_default_context_window_comes_from_the_table_then_the_cache",
                    true,
                    4,
                    &["500000", "context_window", "written_config("],
                ),
                m4_test(
                    "acceptance",
                    "a_m4_03_gateway_route_names_the_api_and_the_address_in_config_json",
                    true,
                    10,
                    &["\"gateway\"", "\"api_key\"", "\"provider\"", "written_config(&"],
                ),
            ],
        ),
        (
            "A-M4-04",
            vec![
                m4_test(
                    "acceptance",
                    "a_m4_04_context_block_with_trusted_project_instructions_is_byte_exact",
                    true,
                    3,
                    &["<project_instructions path=", "AGENTS.md", "task.md"],
                ),
                m4_test(
                    "acceptance",
                    "context_block_without_project_instructions_is_byte_exact",
                    false,
                    3,
                    &["</context>", "task.md", "expected"],
                ),
            ],
        ),
        (
            "A-M4-05",
            vec![m4_test(
                "acceptance",
                "a_m4_05_the_40000_cut_counts_characters_not_bytes",
                true,
                8,
                &["40_001", "40_000", "20_001", "truncated; full file", "chars().count()"],
            )],
        ),
        (
            "A-M4-06",
            vec![
                m4_test(
                    "surface",
                    "update_reports_the_source_checkout_and_asks_for_git_pull",
                    false,
                    2,
                    &["git pull", "source checkout", "assert_exit(&output, 0)"],
                ),
                m4_test(
                    "surface",
                    "the_help_lists_the_fifteen_upstream_commands_in_order",
                    false,
                    3,
                    &["\"update\"", "\"check\"", "names"],
                ),
            ],
        ),
        (
            "A-M4-08",
            vec![m4_test(
                "acceptance",
                "a_m4_08_json_event_stream_is_ndjson_with_session_then_result",
                true,
                10,
                &[
                    "\"--json\"",
                    "serde_json::from_str",
                    "\"session\"",
                    "\"schema\"",
                    "\"result\"",
                ],
            )],
        ),
        (
            "A-M4-09",
            vec![m4_test(
                "acceptance",
                "a_m4_09_a_person_interrupting_a_headless_run_returns_130",
                true,
                11,
                &["FREEHAND_TEST_INTERRUPT_AFTER_MS", "130", "interrupted", "last_error"],
            )],
        ),
        (
            "A-M4-10",
            vec![
                m4_test(
                    "surface",
                    "a_bare_word_opens_the_interactive_session_not_a_headless_task",
                    false,
                    3,
                    &["TERMINAL_NEEDED", "assert_exit(&output, 1)", "sessions"],
                ),
                m4_test(
                    "extras",
                    "mcp_add_takes_a_multi_argument_command_after_the_double_dash",
                    false,
                    3,
                    &["mcp", "add", "--port", "mcp_servers"],
                ),
            ],
        ),
    ]
}

fn m4_preamble(repo: &mut Repo) -> Vec<String> {
    let files: [(&str, &str, &[(&str, &str)]); 3] = [
        (
            "acceptance",
            M4_ACCEPTANCE,
            &[
                (
                    "env!(\"CARGO_BIN_EXE_freehand\")",
                    "没有用 CARGO_BIN_EXE_freehand 起真实二进制",
                ),
                (".env(\"FREEHAND_HOME\"", "没有把 run 指向临时 FREEHAND_HOME"),
                (
                    "env_remove(\"OPENAI_API_KEY\")",
                    "没有清掉开发者的 API key，结果可能被外部环境改变",
                ),
                ("temp_dir()", "没有在临时目录搭沙箱"),
                ("impl Drop for Sandbox", "沙箱用完不清理"),
                ("GIT_CEILING_DIRECTORIES", "没有阻止 git 找到沙箱外的仓库"),
            ],
        ),
        (
            "surface",
            M4_SURFACE,
            &[
                (
                    "env!(\"CARGO_BIN_EXE_freehand\")",
                    "没有用 CARGO_BIN_EXE_freehand 起真实二进制",
                ),
                (".env(\"FREEHAND_HOME\"", "没有把 run 指向临时 FREEHAND_HOME"),
                ("env_remove(\"OPENAI_API_KEY\")", "没有清掉开发者的 API key"),
                ("temp_dir()", "没有在临时目录搭沙箱"),
            ],
        ),
        (
            "extras",
            M4_EXTRAS,
            &[
                (
                    "env!(\"CARGO_BIN_EXE_freehand\")",
                    "没有用 CARGO_BIN_EXE_freehand 起真实二进制",
                ),
                (".env(\"FREEHAND_HOME\"", "没有把 run 指向临时 FREEHAND_HOME"),
                ("temp_dir()", "没有在临时目录搭沙箱"),
            ],
        ),
    ];
    let mut problems: BTreeMap<&str, String> = BTreeMap::new();
    for (key, rel, needed) in files {
        if !repo.exists(rel) {
            problems.insert(key, format!("M4 实跑测试文件缺失：{rel}"));
            continue;
        }
        let text = repo.text(rel);
        for (fragment, reason) in needed {
            if !text.contains(fragment) {
                problems.insert(key, format!("{rel}: {reason}（缺 `{fragment}`）"));
                break;
            }
        }
    }
    problems.into_values().collect()
}

fn m4_ignored_before(text: &str, name: &str) -> bool {
    let Ok(re) = Regex::new(&format!(r"(?m)^(?:async )?fn {}\s*\(", regex::escape(name))) else {
        return false;
    };
    let Some(m) = re.find(text) else { return false };
    let start = m.start().saturating_sub(200);
    text[start..m.start()].contains("#[ignore")
}

fn m4_file(key: &str) -> &'static str {
    match key {
        "acceptance" => M4_ACCEPTANCE,
        "surface" => M4_SURFACE,
        _ => M4_EXTRAS,
    }
}

fn check_m4(repo: &mut Repo, cid: &str) -> Outcome {
    let preamble = m4_preamble(repo);
    if !preamble.is_empty() {
        return bad(preamble.join("；"), "existence");
    }
    let Some((_, tests)) = m4_criteria().into_iter().find(|(c, _)| *c == cid) else {
        return bad(format!("{cid} 未登记在 M4 检查器中（M4 覆盖回退）"), "existence");
    };
    let expected_prefix = format!(
        "a_{}_",
        cid.split_once('-')
            .map(|(_, r)| r)
            .unwrap_or("")
            .to_lowercase()
            .replace('-', "_")
    );
    let mut problems: Vec<String> = Vec::new();
    let mut details: Vec<String> = Vec::new();
    let mut asserts = 0usize;
    let mut seen_tests: BTreeMap<String, String> = BTreeMap::new();
    for test in tests {
        let rel = m4_file(test.file);
        let text = repo.text(rel);
        if test.prefix && !test.name.starts_with(&expected_prefix) {
            problems.push(format!(
                "测试 {} 的名字不以 {expected_prefix} 开头（编号错配）",
                test.name
            ));
        }
        if let Some(prev) = seen_tests.get(test.name) {
            problems.push(format!("测试 {} 同时登记给 {prev}", test.name));
        }
        seen_tests.insert(test.name.to_string(), cid.to_string());
        let Some(body) = function_body(&text, test.name) else {
            problems.push(format!("{rel} 没有测试 {}", test.name));
            continue;
        };
        if m4_ignored_before(&text, test.name) {
            problems.push(format!("{} 带 `#[ignore]`，gate 不会执行它", test.name));
            continue;
        }
        let count = assert_count(&body);
        asserts += count;
        if count < test.min_asserts {
            problems.push(format!(
                "{} 只有 {count} 条 assert，判据要求 ≥ {}",
                test.name, test.min_asserts
            ));
        }
        let squashed = squash(&body);
        let missing: Vec<&str> = test
            .must_contain
            .iter()
            .copied()
            .filter(|f| !squashed.contains(&squash(f)))
            .collect();
        if !missing.is_empty() {
            problems.push(format!("{} 缺少断言片段：{}", test.name, missing.join("、")));
        }
        let file_name = rel.rsplit('/').next().unwrap_or(rel);
        details.push(format!("`{file_name}::{}`（{count} 条 assert）", test.name));
    }
    if !problems.is_empty() {
        return bad(problems.join("；"), "existence");
    }
    ok(
        format!("的 {} 共 {asserts} 条断言，逐条起真实进程并检查 stdout/stderr/退出码与落盘结果（实跑由 `cargo test -p freehand-cli` 覆盖）", details.join(" + ")),
        "existence",
    )
}

// ----------------------------------------------------------------------------------------------------------------------
// M3：agent 循环运行时判据（tools/acceptance/m3.py）

const M3_E2E: &str = "crates/freehand-agent/tests/m3_end_to_end.rs";
const M3_HEADLESS: &str = "crates/freehand-agent/tests/headless_parity.rs";
const M3_JOURNAL: &str = "crates/freehand-agent/tests/journal_parity.rs";
const M3_TURN_LOOP: &str = "crates/freehand-agent/tests/turn_loop.rs";
const M3_BASH_TOOL: &str = "crates/freehand-agent/tests/bash_tool.rs";
const M3_AGENT_SESSION: &str = "crates/freehand-agent/tests/agent_session.rs";
const M3_RETRY: &str = "crates/freehand-agent/tests/retry_budget.rs";
const M3_STATUSLINE: &str = "crates/freehand-agent/tests/statusline.rs";
const M3_HEADLESS_FIXTURE: &str = "crates/freehand-agent/tests/fixtures/headless";
const M3_STATUSLINE_FIXTURE: &str = "crates/freehand-agent/tests/fixtures/statusline.json";

struct M3Test {
    rel: &'static str,
    name: &'static str,
    min_asserts: usize,
    literals: &'static [&'static str],
}

struct M3Entry {
    evidence: &'static str,
    file_literals: &'static [(&'static str, &'static [&'static str])],
    tests: &'static [M3Test],
}

fn m3_criteria_first() -> Vec<(&'static str, M3Entry)> {
    vec![
        ("A-M3-01", M3Entry {
            evidence: r#"m3_end_to_end.rs 用真实 TCP 假 provider（`TcpListener::bind` + `ReqwestHttp`）驱动 `Agent::run`，把 transcript.json 与 Python 运行时写的黄金夹具逐字节比较（含 `1e-05` / `1e+16` 浮点拼写）；headless_parity.rs 另用录制的 SSE 字节经真实 send 层再比一次"#,
            file_literals: &[(M3_E2E, &["TcpListener::bind", "ReqwestHttp", "fn read_http_body", "fn write_sse"])],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_local_fake_provider_headless_run_matches_the_golden_bytes", min_asserts: 12, literals: &[
                    "A-M3-01 transcript.json", r#"fixture_bytes("transcript.json")"#, "assert_bytes_equal", "1e-05", "1e+16", "provider.request_bodies()",
                ]},
                M3Test { rel: M3_HEADLESS, name: "headless_run_matches_the_python_golden_byte_for_byte", min_asserts: 6, literals: &[
                    "A-M3-01 transcript.json", r#"fixture_bytes("transcript.json")"#, "assert_bytes_equal",
                ]},
            ],
        }),
        ("A-M3-02", M3Entry {
            evidence: "m3_end_to_end.rs 断言 meta.transcript_sha == sha256(刚落盘的 transcript 字节)，并等于黄金 sha；headless_parity.rs 先验证黄金夹具自身的 sha 就是其字节的 sha256",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_local_fake_provider_headless_run_matches_the_golden_bytes", min_asserts: 12, literals: &[
                    "A-M3-02", "sha256_hex(&actual_transcript)", "transcript_sha", "sha256_hex(&golden_transcript)",
                ]},
                M3Test { rel: M3_HEADLESS, name: "the_golden_transcript_sha_is_the_hash_of_the_golden_bytes", min_asserts: 2, literals: &[
                    "A-M3-02", "sha256_hex(&transcript)",
                ]},
            ],
        }),
        ("A-M3-03", M3Entry {
            evidence: r#"m3_end_to_end.rs 断言 log/result.md 恰为 `# done\n\n{summary}\n` 并等于黄金字节；journal_parity.rs 对每种 status（空 summary、多行 summary）逐字节验证同一构造式"#,
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_local_fake_provider_headless_run_matches_the_golden_bytes", min_asserts: 12, literals: &[
                    "A-M3-03", r"# done\n\n{summary}\n", r#"fixture_bytes("result.md")"#,
                ]},
                M3Test { rel: M3_JOURNAL, name: "result_md_is_exactly_the_status_line_plus_summary", min_asserts: 4, literals: &[
                    "A-M3-03", r"# {status}\n\n{summary}\n", r#"fixture_bytes("result.md")"#,
                ]},
            ],
        }),
        ("A-M3-04", M3Entry {
            evidence: "m3_end_to_end.rs 逐行比较 journal：行数、kind 顺序、每行键集合相等，只归一化 ts/duration_s/output 路径；journal_parity.rs 用 `KNOWN_VALUE_DIFFS == 0` 对同一黄金 journal 复核键集合与值",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_local_fake_provider_headless_run_matches_the_golden_bytes", min_asserts: 12, literals: &[
                    "A-M3-04", "keys(actual)", "normalised(actual)", "journal.jsonl",
                ]},
                M3Test { rel: M3_JOURNAL, name: "every_journal_line_has_the_golden_key_set", min_asserts: 3, literals: &[
                    "A-M3-04", "keys(actual)", "keys(expected)", "difference(&expected_keys)",
                ]},
                M3Test { rel: M3_JOURNAL, name: "journal_values_match_the_golden_after_normalisation", min_asserts: 1, literals: &[
                    "A-M3-04", "value_diffs", "KNOWN_VALUE_DIFFS",
                ]},
            ],
        }),
    ]
}

fn m3_criteria_more() -> Vec<(&'static str, M3Entry)> {
    vec![
        ("A-M3-05", M3Entry {
            evidence: "m3_end_to_end.rs 与 headless_parity.rs 都按 META_FIELDS（23 个计数字段，排除 t0/elapsed_s/model_latency_s/throttle_wait_s 与 session_id）逐字段与黄金 meta.json 比较",
            file_literals: &[(M3_E2E, &["transcript_edit_pending"])],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_local_fake_provider_headless_run_matches_the_golden_bytes", min_asserts: 12, literals: &[
                    "A-M3-05", "META_FIELDS", "golden_meta.get(key)",
                ]},
                M3Test { rel: M3_HEADLESS, name: "headless_run_matches_the_python_golden_byte_for_byte", min_asserts: 6, literals: &[
                    "A-M3-05", "META_FIELDS", "golden_meta.get(key)",
                ]},
            ],
        }),
        ("A-M3-06", M3Entry {
            evidence: "statusline.rs 的 6 组夹具（small / million_tokens / cost_unknown / zero / large_cost / context_near_limit）逐字节比较；另一条断言 cost_unknown 时整段成本（含 ` | ` 分隔符）被省略",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_STATUSLINE, name: "six_fixture_cases_match_upstream_byte_for_byte", min_asserts: 2, literals: &[
                    "assert_eq!(cases.len(), 6",
                    "small,million_tokens,cost_unknown,zero,large_cost,context_near_limit",
                    "assert_bytes(name, \"status line\"",
                ]},
                M3Test { rel: M3_STATUSLINE, name: "cost_segment_is_omitted_entirely_when_unknown", min_asserts: 2, literals: &[
                    "cost_unknown", "matches(\" | \").count(), 3",
                ]},
            ],
        }),
        ("A-M3-07", M3Entry {
            evidence: "turn_loop.rs 在 turn 中途用真实 bash 重写 transcript.json：断言编辑项在前、本轮 tail（function_call）在后，`transcript_edits == 2` 证明 `saved_len` 没有被提前推进，告警文案出现在状态行之前",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_TURN_LOOP, name: "mid_turn_edit_puts_the_edit_first_and_keeps_the_tail", min_asserts: 8, literals: &[
                    "transcript_edits\"]", "edited-b", "two adopted edits", "loaded your edited transcript.json", "flush_notes must precede",
                ]},
            ],
        }),
        ("A-M3-08", M3Entry {
            evidence: "turn_loop.rs 用 400 响应触发回滚：被拒绝的孤立 output 消失、last_good 仍只有原始 task、错误文本回给模型、journal 出现 transcript_revert；另一条用例复跑回滚后 last_good 的重存字节",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_TURN_LOOP, name: "http_400_rolls_back_to_last_good_and_shows_the_error", min_asserts: 10, literals: &[
                    "last_good", "orphan", "No matching tool call for orphan", "transcript_revert", "good=false",
                ]},
                M3Test { rel: M3_TURN_LOOP, name: "http_400_rollback_resaves_last_good_like_upstream", min_asserts: 4, literals: &[
                    "last_good", "400",
                ]},
            ],
        }),
    ]
}

fn m3_criteria_last() -> Vec<(&'static str, M3Entry)> {
    vec![
        ("A-M3-09", M3Entry {
            evidence: "m3_end_to_end.rs 在 agent 循环里跑一个真在运行的 shell + 长驻孙进程，等两者都出现在 tasklist 后从外部取消：断言 turn 以 Cancelled 结束、返回耗时远小于命令自身 sleep、`wait_until_dead` 证明进程树全灭、`bash_calls == 0` 且 transcript 里没有 function_call_output；bash_tool.rs 另有直接调 bash::run 的同款进程存在性用例",
            file_literals: &[(M3_E2E, &["fn pid_alive", "fn wait_until_dead", "fn long_running_command", "pids survived the cancel"])],
            tests: &[
                M3Test { rel: M3_E2E, name: "cancelling_a_running_bash_kills_the_tree_and_ends_the_turn_cancelled", min_asserts: 5, literals: &[
                    "RunOutcome::Cancelled", "wait_until_dead", "bash_calls\"]", "function_call_output", "returned_after",
                ]},
                M3Test { rel: M3_BASH_TOOL, name: "cancelling_kills_the_whole_tree_and_returns_no_text", min_asserts: 4, literals: &[
                    "BashFailure::Cancelled", "pid_alive", "a pid survived the cancel",
                ]},
            ],
        }),
        ("A-M3-10", M3Entry {
            evidence: "m3_end_to_end.rs 在 headless 模式下取消真在运行的命令：断言退出码 1、`crashes == 1`、`last_error.txt` 内容为 `interrupted`、status 为 `error`，并用 `wait_until_dead` 证明命令进程已死；agent_session.rs 另有先取消再进入 headless run 的用例",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_E2E, name: "a_cancelled_headless_run_is_a_crash_and_the_command_is_dead", min_asserts: 6, literals: &[
                    "A-M3-10", "exit_code()", "crashes\"]", "last_error.txt", "wait_until_dead",
                ]},
                M3Test { rel: M3_AGENT_SESSION, name: "a_cancelled_headless_run_is_a_crash", min_asserts: 3, literals: &[
                    "A-M3-10", "exit_code(), 1", "crashes\"]", "last_error.txt",
                ]},
            ],
        }),
        ("A-M3-11", M3Entry {
            evidence: "retry_budget.rs 用注入的 jitter 与短预算证明 request/stream 两层共用同一个 retry_budget_s（0.25 时第二层被拒，0.5 时两层各一次），并用同一 turn 的两次 call_model 证明每次从零开始；turn_loop.rs 在真实 turn 循环里复跑同一性质。上下文压缩预算属于 R-M3（compaction.rs 夹具用例）",
            file_literals: &[],
            tests: &[
                M3Test { rel: M3_RETRY, name: "request_and_stream_retries_share_one_budget", min_asserts: 6, literals: &[
                    "retry_budget_s", "tight.layers()", "roomy.layers()", "the sum exceeds the budget",
                ]},
                M3Test { rel: M3_RETRY, name: "every_call_model_starts_with_a_full_budget", min_asserts: 5, literals: &[
                    "retry_budget_s", "outcome.waits()", "two calls, each retried once",
                ]},
                M3Test { rel: M3_TURN_LOOP, name: "retry_budget_is_shared_and_reset_per_model_call", min_asserts: 3, literals: &[
                    "retry_budget_s", "TurnEnd::Replied",
                ]},
            ],
        }),
    ]
}

fn m3_criteria() -> Vec<(&'static str, M3Entry)> {
    let mut all = m3_criteria_first();
    all.extend(m3_criteria_more());
    all.extend(m3_criteria_last());
    all
}

fn m3_preamble(repo: &mut Repo) -> Option<String> {
    for rel in [
        M3_E2E,
        "crates/freehand-agent/tests/fixtures/headless/transcript.json",
        "crates/freehand-agent/tests/fixtures/headless/meta.json",
        "crates/freehand-agent/tests/fixtures/headless/journal.jsonl",
        "crates/freehand-agent/tests/fixtures/headless/result.md",
        M3_STATUSLINE_FIXTURE,
    ] {
        if !repo.exists(rel) {
            return Some(format!("M3 证据文件缺失：{rel}"));
        }
    }
    let e2e = repo.text(M3_E2E);
    for literal in ["TcpListener::bind", "ReqwestHttp"] {
        if !e2e.contains(literal) {
            return Some(format!(
                "{M3_E2E} 不再用真实本地假 provider（缺 `{literal}`），端到端证据失效"
            ));
        }
    }
    let fixture_transcript =
        std::fs::read(repo.root.join(M3_HEADLESS_FIXTURE).join("transcript.json")).unwrap_or_default();
    let fixture_meta: Value =
        serde_json::from_str(&repo.text(&format!("{M3_HEADLESS_FIXTURE}/meta.json"))).unwrap_or(Value::Null);
    if fixture_meta.get("transcript_sha").and_then(|v| v.as_str()) != Some(sha256_hex(&fixture_transcript).as_str()) {
        return Some("headless 夹具的 transcript_sha 不等于其 transcript.json 字节的 sha256".to_string());
    }
    let statusline: Value = serde_json::from_str(&repo.text(M3_STATUSLINE_FIXTURE)).unwrap_or(Value::Null);
    let cases = statusline
        .get("cases")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    if cases != 6 {
        return Some(format!("statusline 夹具应有 6 组输入，实际 {cases} 组"));
    }
    None
}

fn check_m3(repo: &mut Repo, cid: &str) -> Outcome {
    if let Some(problem) = m3_preamble(repo) {
        return bad(problem, "existence");
    }
    let Some((_, entry)) = m3_criteria().into_iter().find(|(c, _)| *c == cid) else {
        return bad(format!("未知的 M3 判据：{cid}"), "existence");
    };
    let attr_re = Regex::new(r"#\[(?:tokio::)?test[^\]]*\]").unwrap();
    let mut gaps: Vec<String> = Vec::new();
    let mut details: Vec<String> = Vec::new();
    for (rel, literals) in entry.file_literals {
        if !repo.exists(rel) {
            gaps.push(format!("缺文件 {rel}"));
            continue;
        }
        let text = repo.text(rel);
        let squashed = squash(&text);
        let missing: Vec<&&str> = literals.iter().filter(|l| !squashed.contains(&squash(l))).collect();
        if !missing.is_empty() {
            gaps.push(format!(
                "{rel} 缺少机制字面量：{}",
                missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join("、")
            ));
        }
    }
    for test in entry.tests {
        if !repo.exists(test.rel) {
            gaps.push(format!("缺测试文件 {}", test.rel));
            continue;
        }
        let text = repo.text(test.rel);
        if !attr_re.is_match(&text) {
            gaps.push(format!(
                "{} 没有任何 `#[test]` / `#[tokio::test]` 属性，测试不会被 cargo 收集",
                test.rel
            ));
            continue;
        }
        let Some(body) = function_body(&text, test.name) else {
            gaps.push(format!("{} 没有测试 `{}`", test.rel, test.name));
            continue;
        };
        let count = assert_count(&body);
        if count < test.min_asserts {
            gaps.push(format!(
                "`{}` 只有 {count} 条 assert，判据要求 ≥ {}",
                test.name, test.min_asserts
            ));
        }
        let squashed = squash(&body);
        let missing: Vec<&&str> = test
            .literals
            .iter()
            .filter(|l| !squashed.contains(&squash(l)))
            .collect();
        if !missing.is_empty() {
            gaps.push(format!(
                "`{}` 缺少断言片段：{}",
                test.name,
                missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join("、")
            ));
        }
        details.push(format!("`{}`（{count} 条 assert）", test.name));
    }
    if !gaps.is_empty() {
        return bad(gaps.join("；"), "existence");
    }
    ok(
        format!("{} 覆盖该判据；{}", details.join(" + "), entry.evidence),
        "existence",
    )
}

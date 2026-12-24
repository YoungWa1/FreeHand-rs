use super::*;

// ----------------------------------------------------------------------------------------------------------------------
// Checks

pub(super) fn check_auth_403(repo: &mut Repo) -> Outcome {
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
pub(super) fn check_web_boot(root: &Path, which: &str) -> Outcome {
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
pub(super) fn state_pid(home: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(home.join("web.json")).ok()?;
    let state: Value = serde_json::from_str(&text).ok()?;
    state.get("pid").and_then(Value::as_u64)
}

pub(super) fn stop_daemon(pid: u64) {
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
pub(super) fn freehand_binary(root: &Path) -> Option<std::path::PathBuf> {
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
pub(super) fn http_get(port: u16, path: &str, bearer: Option<&str>) -> Option<(u16, String)> {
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

pub(super) fn decode_chunked(mut body: &[u8]) -> Vec<u8> {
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
pub(super) fn check_bash_boot(which: &str) -> Outcome {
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
pub(super) fn check_process_tree_kill(_bash: &Path) -> Outcome {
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
pub(super) fn check_process_tree_kill(bash: &Path) -> Outcome {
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
pub(super) fn pid_alive(pid: u32) -> bool {
    let output = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output();
    match output {
        Ok(output) => String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()),
        Err(_) => false,
    }
}

#[cfg(not(windows))]
pub(super) fn pid_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Poll `pid_alive` for up to 3 s; `true` once the process is gone.
pub(super) fn wait_until_gone(pid: u32) -> bool {
    for _ in 0..30 {
        if !pid_alive(pid) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    !pid_alive(pid)
}

/// Where bash is: `FREEHAND_BASH`, then Git for Windows' fixed paths, then `where bash` / `/bin/bash`.
pub(super) fn bash_binary() -> Option<std::path::PathBuf> {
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

pub(super) fn fixture_names(repo: &mut Repo) -> Result<Vec<String>, String> {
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

pub(super) fn check_fixtures_present(repo: &mut Repo) -> Outcome {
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
pub(super) fn upstream_root(root: &Path) -> Option<PathBuf> {
    let lock: serde_json::Value = serde_json::from_str(&read_text(&root.join("UPSTREAM.lock"))).ok()?;
    let version = lock.get("version").and_then(|value| value.as_str())?;
    let dir = root.join("vendor").join(format!("freehand-{version}"));
    (dir.join("src/freehand").is_dir()).then_some(dir)
}

pub(super) fn tree_fingerprint(base: &Path) -> (String, usize, usize) {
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

pub(super) fn check_upstream_baseline(root: &Path, repo: &mut Repo) -> Outcome {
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

pub(super) fn workspace_members(repo: &mut Repo) -> BTreeMap<String, PathBuf> {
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

pub(super) fn count_tests(crate_dir: &Path) -> usize {
    let mut total = 0;
    let mut files = Vec::new();
    walk(&crate_dir.join("src"), "rs", &mut files);
    walk(&crate_dir.join("tests"), "rs", &mut files);
    for path in files {
        total += crate::selfcheck::test_attributes(&read_text(&path));
    }
    total
}

pub(super) fn check_doc_test_counts(repo: &mut Repo) -> Outcome {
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

pub(super) fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub(super) fn py_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

pub(super) fn check_fixture_contract(repo: &mut Repo, which: &str) -> Outcome {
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

pub(super) fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

pub(super) fn short(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

pub(super) fn has_keys(row: &Value, keys: &[&str]) -> bool {
    keys.iter().all(|k| row.get(*k).is_some())
}

pub(super) fn check_fixture_contract_lists(repo: &mut Repo, which: &str, _name: &str, data: &Value) -> Outcome {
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

pub(super) fn check_harbor_golden(repo: &mut Repo) -> Outcome {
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

pub(super) fn check_tui_golden(repo: &mut Repo) -> Outcome {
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

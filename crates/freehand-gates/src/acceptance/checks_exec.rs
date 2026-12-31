//! 2026-12-27 实判升级：把一批原先只核对"测试/夹具存在"（`existence` 档）的判据改成**真实进程**断言。
//!
//! 本文件是共享底座（沙箱、回环假模型、缓存、分派）；各判据的断言写在同目录的
//! `exec_cli.rs`（真实 CLI 进程）、`exec_headless.rs`（`A-M3-*`）、`exec_session.rs`（`A-M4-*`）、
//! `exec_web.rs`（真实 web 服务 + SSE）里。
//!
//! 三类实跑，全部离线、无 GUI、不联网、不跑 cargo、不写仓库（只用系统临时目录做沙箱）：
//! * `exec_cli`：起 `freehand` 二进制，比较真实 stdout / stderr / 退出码（命令面、帮助面、四类退出码、两个预处理、管道降级）；
//! * `exec_headless`：起 `freehand -p`，模型换成本机回环假服务器（[`Mock`]，脚本化 Reply），
//!   再读回落盘的 `transcript.json` / `journal.jsonl` / `meta.json` / `log/result.md` / `task.md` 做字节与结构断言；
//! * `exec_web`：起 `freehand web --background`，实测 `web.json` 的复用/替换，并连真实 SSE 端点读 `hello` 首帧。
//!
//! 边界（不硬凑）：找不到 `freehand` 二进制、或起不了回环端口时记 `manual` 并写明理由，不谎报 auto-pass；
//! 其余原先的 `existence` 档判据已改为在 `verified.rs`/`verified_ui.rs`/`m2.rs`/`m3.rs`/`m6.rs`/`m9.rs`
//! 里实跑仓库测试或真实库函数；需要 GUI 窗口/系统对话框/安装包的条目明确记 `manual` 并写清所需环境。

use super::runner::{run_command_timeout, DEFAULT_COMMAND_TIMEOUT};
use super::*;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 需要真实 CLI 进程的判据（`exec_cli`）。
pub(super) const EXEC_CLI: &[&str] = &["A-M4-06", "A-M4-07", "A-M4-09", "A-M4-10", "A-M5-05"];

/// 需要真实 headless 运行（`freehand -p` + 回环假模型）的判据（`exec_headless`）。
pub(super) const EXEC_HEADLESS: &[&str] = &[
    "A-M3-01", "A-M3-02", "A-M3-03", "A-M3-04", "A-M3-05", "A-M3-06", "A-M4-01", "A-M4-02", "A-M4-03", "A-M4-04",
    "A-M4-05", "A-M4-08",
];

/// 需要真实 web 服务（`freehand web --background` + SSE）的判据（`exec_web`）。
pub(super) const EXEC_WEB: &[&str] = &["A-M6-02", "A-M6-04", "A-M7-03", "P0-SH-05"];

/// `cli.run_interactive` / `cli.first_message` 对管道的那句话，逐字（`crates/freehand-cli/src/headless.rs`）。
pub(super) const TERMINAL_NEEDED: &str =
    "The interactive session needs a terminal; use `freehand -p \"<task>\"` for scripts.";

/// argparse 的用法块，逐字来自 `crates/freehand-cli/tests/cli_surface.rs`（上游采集值）。
pub(super) const UPSTREAM_USAGE: &str = "usage: freehand [-h] [--version] [-p TASK] [--json] [-c] [--resume [SESSION]]\n                [--fork] [--model SESSION_MODEL]\n                [--effort {none,low,medium,high,xhigh,max,persistent}]\n                [--provider {openai-responses,openai-chat,anthropic,copilot}]\n                [--api-base API_BASE] [--api-key-env API_KEY_ENV]\n                {login,logout,status,models,sessions,trace,skills,mcp,acp,web,stats,doctor,gc,update,check} ...\n";

/// 上游 `--help` 的 `Commands:` 段，顺序即 argparse 的声明顺序。
pub(super) const UPSTREAM_COMMANDS: &[&str] = &[
    "login", "logout", "status", "models", "sessions", "trace", "skills", "mcp", "acp", "web", "stats", "doctor", "gc",
    "update", "check",
];

/// `docs/03-interfaces-cli.md` §3.7 允许的 `--json` 事件种类（`session` 首、`result` 末单独断言）。
pub(super) const JSON_EVENT_KINDS: &[&str] = &[
    "session",
    "text",
    "reasoning",
    "model_call",
    "tool_start",
    "tool_end",
    "context_edit",
    "retry",
    "transport_fallback",
    "compaction_start",
    "compaction",
    "compaction_failed",
    "result",
];

// ----------------------------------------------------------------------------------------------------------------------
// 沙箱：真实二进制 + 临时 FREEHAND_HOME

/// 一个 throwaway 沙箱：`home`（`$FREEHAND_HOME`）与 `work`（cwd），用完即删。
pub(super) struct Sandbox {
    base: PathBuf,
    pub(super) home: PathBuf,
    pub(super) work: PathBuf,
}

impl Sandbox {
    pub(super) fn new(tag: &str) -> Sandbox {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!("freehand-accept-exec-{tag}-{}-{nanos}", std::process::id()));
        let home = base.join("home");
        let work = base.join("work");
        let _ = std::fs::create_dir_all(&home);
        let _ = std::fs::create_dir_all(&work);
        Sandbox { base, home, work }
    }

    /// 子进程环境：读不到开发者的 `~/.freehand`、API key、也找不到沙箱外的 git 仓库。
    pub(super) fn command(&self, bin: &Path) -> Command {
        let mut command = Command::new(bin);
        command
            .env("FREEHAND_HOME", &self.home)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("GIT_CEILING_DIRECTORIES", &self.base)
            .current_dir(&self.work)
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("FREEHAND_API_KEY")
            .stdin(Stdio::null());
        command
    }

    pub(super) fn run(&self, bin: &Path, args: &[&str]) -> Result<Output, String> {
        let mut command = self.command(bin);
        command.args(args);
        run_command_timeout(&mut command, DEFAULT_COMMAND_TIMEOUT)
            .map_err(|error| format!("无法启动或运行 {}: {error}", bin.display()))
    }

    pub(super) fn sessions(&self) -> PathBuf {
        self.home.join("sessions")
    }

    /// 沙箱里留下的会话目录（按名排序）。
    pub(super) fn session_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(self.sessions())
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        dirs.sort();
        dirs
    }

    pub(super) fn only_session(&self) -> Option<PathBuf> {
        let dirs = self.session_dirs();
        if dirs.len() == 1 {
            dirs.into_iter().next()
        } else {
            None
        }
    }

    /// 写入一个种子文件：`spec` 以 `work/` 开头写到 cwd，否则写到 `$FREEHAND_HOME`。
    pub(super) fn seed(&self, spec: &str, content: &[u8]) -> Result<(), String> {
        let (root, rel) = spec.split_once('/').unwrap_or(("home", spec));
        let base = if root == "work" { &self.work } else { &self.home };
        let path = base.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| format!("无法创建 {}：{error}", parent.display()))?;
        }
        std::fs::write(&path, content).map_err(|error| format!("无法写入 {}：{error}", path.display()))
    }

    /// 一个"以前跑过"的会话目录：`session.json` + `.state/meta.json`（+ 可选 `messages.json`）。
    ///
    /// 形状取自 `crates/freehand-cli/tests/m4_acceptance.rs::Sandbox::make_session`。
    pub(super) fn make_session(&self, id: &str, asked: Option<f64>, title: &str) -> Result<PathBuf, String> {
        let dir = self.sessions().join(id);
        for sub in [".state", "log"] {
            std::fs::create_dir_all(dir.join(sub)).map_err(|error| format!("无法创建 {}：{error}", dir.display()))?;
        }
        let cwd = self.work.display().to_string();
        let body = serde_json::json!({
            "id": id,
            "cwd": cwd,
            "project": cwd,
            "created": "2026-01-01T00:00:00+0800",
            "interactive": false,
            "title": title,
        });
        write_json(&dir.join("session.json"), &body)?;
        let meta = match asked {
            Some(_) => {
                serde_json::json!({"turn": 1, "model_calls": 2, "tool_calls": 0, "input_tokens": 1_500_000, "output_tokens": 9})
            }
            None => {
                serde_json::json!({"turn": 0, "model_calls": 0, "tool_calls": 0, "input_tokens": 0, "output_tokens": 0})
            }
        };
        write_json(&dir.join(".state").join("meta.json"), &meta)?;
        if let Some(asked) = asked {
            write_json(&dir.join("messages.json"), &serde_json::json!([{ "time": asked }]))?;
        }
        Ok(dir)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

pub(super) fn write_json(path: &Path, value: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|error| format!("无法序列化 {value}：{error}"))?;
    std::fs::write(path, text).map_err(|error| format!("无法写入 {}：{error}", path.display()))
}

pub(super) fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

pub(super) fn stdout_of(output: &Output) -> String {
    text_of(&output.stdout)
}

pub(super) fn stderr_of(output: &Output) -> String {
    text_of(&output.stderr)
}

// ----------------------------------------------------------------------------------------------------------------------
// 回环假模型：只回一份脚本化 Reply，不连外网

/// 本机回环上的假模型端点：每个请求回同一份 body，`requests` 记录被调用次数。
pub(super) struct Mock {
    pub(super) url: String,
    requests: Arc<AtomicUsize>,
}

impl Mock {
    pub(super) fn start(body: String) -> Option<Mock> {
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let port = listener.local_addr().ok()?.port();
        let requests = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                counter.fetch_add(1, Ordering::SeqCst);
                let _ = answer(&mut stream, &body);
            }
        });
        Some(Mock {
            url: format!("http://127.0.0.1:{port}/v1"),
            requests,
        })
    }

    pub(super) fn hits(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

/// 读掉一个完整请求（头 + `Content-Length` 字节），回 200 + JSON body。
fn answer(stream: &mut TcpStream, body: &str) -> std::io::Result<()> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(head_end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
            let length = head
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let start = head_end + 4;
            while buffer.len() < start + length {
                let read = stream.read(&mut chunk)?;
                if read == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            break;
        }
    }
    let payload = body.as_bytes();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(payload)?;
    stream.flush()
}

/// 一个完整的 Responses 对象（`send::check_json_reply` 要的形状），带脚本化的 usage。
pub(super) fn completed_reply(text: &str, input: u64, cached: u64, output: u64) -> String {
    serde_json::json!({
        "id": "resp_1",
        "object": "response",
        "status": "completed",
        "model": "gpt-test",
        "output": [{
            "type": "message",
            "role": "assistant",
            "content": [{ "type": "output_text", "text": text }]
        }],
        "usage": {
            "input_tokens": input,
            "cached_tokens": cached,
            "output_tokens": output,
            "total_tokens": input + output,
        },
    })
    .to_string()
}

/// 读了请求就挂住的假模型（A-M4-09 要在"正等模型"的时刻打断）。
pub(super) fn holding_mock() -> Option<String> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            std::thread::spawn(move || {
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                std::thread::sleep(Duration::from_millis(1200));
                let _ = stream.flush();
            });
        }
    });
    Some(format!("http://127.0.0.1:{port}/v1"))
}

// ----------------------------------------------------------------------------------------------------------------------
// 一次真实 headless 运行留下的东西

/// `freehand -p <task>` 跑完后从沙箱里读出来的全部证据（沙箱随后删除，内容留在内存）。
pub(super) struct Headless {
    pub(super) code: Option<i32>,
    pub(super) stdout: String,
    pub(super) stderr: String,
    pub(super) home: String,
    pub(super) work: String,
    pub(super) id: String,
    pub(super) requests: usize,
    files: BTreeMap<String, Vec<u8>>,
}

impl Headless {
    pub(super) fn text(&self, name: &str) -> String {
        text_of(self.files.get(name).map(|bytes| bytes.as_slice()).unwrap_or(&[]))
    }

    pub(super) fn bytes(&self, name: &str) -> &[u8] {
        self.files.get(name).map(|bytes| bytes.as_slice()).unwrap_or(&[])
    }

    pub(super) fn json(&self, name: &str) -> Result<Value, String> {
        serde_json::from_str(&self.text(name)).map_err(|error| format!("{name} 不是合法 JSON：{error}"))
    }

    pub(super) fn session_path(&self) -> String {
        format!(
            "{}{}sessions{}{}",
            self.home,
            std::path::MAIN_SEPARATOR,
            std::path::MAIN_SEPARATOR,
            self.id
        )
    }
}

/// 在给定沙箱里跑一次 `-p`（模型走回环假服务器）。
pub(super) fn model_run(
    sandbox: &Sandbox,
    bin: &Path,
    task: &str,
    reply: &str,
    extra: &[&str],
) -> Result<(Output, Mock), String> {
    let mock = Mock::start(reply.to_string()).ok_or_else(|| "无法在本机回环端口上起假模型服务器".to_string())?;
    let mut args: Vec<&str> = vec!["-p", task, "--api-base", &mock.url];
    args.extend_from_slice(extra);
    let output = sandbox.run(bin, &args)?;
    Ok((output, mock))
}

/// 读回一次 headless 运行留下的会话文件。
pub(super) fn collect(sandbox: &Sandbox, output: &Output, requests: usize) -> Headless {
    let dir = sandbox.only_session();
    let mut files = BTreeMap::new();
    if let Some(dir) = &dir {
        for (name, rel) in [
            ("result.md", "log/result.md"),
            ("journal.jsonl", "log/journal.jsonl"),
            ("harness.log", "log/harness.log"),
            ("meta.json", ".state/meta.json"),
            ("last_error.txt", ".state/last_error.txt"),
            ("transcript.json", "transcript.json"),
            ("task.md", "task.md"),
            ("config.json", "config.json"),
            ("session.json", "session.json"),
            ("prompt.md", "prompt.md"),
        ] {
            if let Ok(bytes) = std::fs::read(dir.join(rel)) {
                files.insert(name.to_string(), bytes);
            }
        }
    }
    Headless {
        code: output.status.code(),
        stdout: stdout_of(output),
        stderr: stderr_of(output),
        home: sandbox.home.display().to_string(),
        work: sandbox.work.display().to_string(),
        id: dir
            .as_ref()
            .and_then(|dir| dir.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        requests,
        files,
    }
}

/// 一次性跑完并读回（沙箱随手删掉）。
pub(super) fn headless(
    bin: &Path,
    tag: &str,
    task: &str,
    reply: &str,
    seed: &[(&str, &[u8])],
    extra: &[&str],
) -> Result<Headless, String> {
    let sandbox = Sandbox::new(tag);
    for (spec, content) in seed {
        sandbox.seed(spec, content)?;
    }
    let (output, mock) = model_run(&sandbox, bin, task, reply, extra)?;
    if output.status.code() != Some(0) {
        return Err(format!(
            "`freehand -p {task}` 退出码 {:?}（期望 0）：stderr={}",
            output.status.code(),
            stderr_of(&output).trim()
        ));
    }
    Ok(collect(&sandbox, &output, mock.hits()))
}

// ----------------------------------------------------------------------------------------------------------------------
// 缓存：多个判据共用同一次实跑

pub(super) type Cached<T> = OnceLock<Mutex<Option<(PathBuf, Arc<Result<T, String>>)>>>;

pub(super) fn cached<T>(
    slot: &Cached<T>,
    root: &Path,
    build: impl FnOnce() -> Result<T, String>,
) -> Arc<Result<T, String>> {
    let cell = slot.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached_root, value)) = guard.as_ref() {
        if cached_root == root {
            return Arc::clone(value);
        }
    }
    let value = Arc::new(build());
    *guard = Some((root.to_path_buf(), Arc::clone(&value)));
    value
}

static MAIN_RUN: Cached<Headless> = OnceLock::new();
static BIG_USAGE_RUN: Cached<Headless> = OnceLock::new();
static MERGE_RUN: Cached<Headless> = OnceLock::new();

pub(super) fn bin_or_manual(root: &Path) -> Result<PathBuf, Outcome> {
    freehand_binary(root).ok_or_else(|| {
        manual(
            "未找到 freehand 二进制（先 `cargo build -p freehand-cli`，或设 FREEHAND_BIN）：这条判据的证据是真实进程，缺二进制时记 manual 而不是 auto-pass。",
            "",
        )
    })
}

/// `A-M3-01/02/03/04/05`、`A-M4-04`、`A-M4-08` 共用的那一次真实 headless 运行（`--json`）。
pub(super) fn main_run(root: &Path, bin: &Path) -> Arc<Result<Headless, String>> {
    cached(&MAIN_RUN, root, || {
        headless(
            bin,
            "main",
            "say hello",
            &completed_reply("hello from mock", 10, 0, 4),
            &[("AGENTS.md", b"user rules\n"), ("work/AGENTS.md", b"project rules\n")],
            &["--json"],
        )
    })
}

/// `A-M3-06` 的那一次运行：usage 是六位数（千分位）与非零成本（`.2f`）。
pub(super) fn big_usage_run(root: &Path, bin: &Path) -> Arc<Result<Headless, String>> {
    cached(&BIG_USAGE_RUN, root, || {
        headless(
            bin,
            "usage",
            "say hello",
            &completed_reply("hello from mock", 1_234_567, 1_000, 56),
            &[],
            &[],
        )
    })
}

/// `A-M4-03` 的那一次运行：`settings` 里写着另一个 provider 的设置，命令行给新 provider/model/effort。
pub(super) fn merge_run(root: &Path, bin: &Path) -> Arc<Result<Headless, String>> {
    cached(&MERGE_RUN, root, || {
        let settings = serde_json::json!({
            "provider": "openai-chat",
            "bash_timeout_s": 42,
            "context_window": 999,
            "request_max_retries": 7,
        })
        .to_string();
        headless(
            bin,
            "merge",
            "say hello",
            &completed_reply("hello from mock", 10, 0, 4),
            &[("config.json", settings.as_bytes())],
            &["--provider", "openai-responses", "--model", "m1", "--effort", "high"],
        )
    })
}

// ----------------------------------------------------------------------------------------------------------------------
// 小工具

pub(super) fn session_file(dir: &Path, rel: &str) -> Option<String> {
    std::fs::read(dir.join(rel)).ok().map(|bytes| text_of(&bytes))
}

/// 文本里两个标记之间的内容（标记缺失时给出说明）。
pub(super) fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(open)?;
    let (body, _) = rest.split_once(close)?;
    Some(body)
}

pub(super) fn json_keys(value: &Value) -> BTreeSet<String> {
    value
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default()
}

pub(super) fn key_set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| name.to_string()).collect()
}

pub(super) fn problems_verdict(cid: &str, problems: Vec<String>, evidence: String, strength: &'static str) -> Outcome {
    if problems.is_empty() {
        ok(evidence, strength)
    } else {
        bad(format!("{cid}：{}", problems.join("；")), strength)
    }
}

/// 登记测试的锚点（`m4.rs`）：实跑断言之外，登记的测试仍在且未被 `#[ignore]`。
pub(super) fn anchor_gate(anchor: Outcome, what: &str) -> Result<String, Outcome> {
    if anchor.status == PASS {
        // `m4.rs` 的证据串以"的 `文件::测试`"开头，这里去掉那个"的"。
        Ok(anchor.evidence.trim_start_matches("的 ").to_string())
    } else {
        Err(bad(format!("{what}：{}", anchor.evidence), "runtime"))
    }
}

// ----------------------------------------------------------------------------------------------------------------------
// 分派

pub(super) fn check_exec_cli(repo: &mut Repo, root: &Path, cid: &str) -> Outcome {
    let bin = match bin_or_manual(root) {
        Ok(bin) => bin,
        Err(outcome) => return outcome,
    };
    match cid {
        "A-M4-07" => super::exec_cli::exec_help_surface(repo, &bin),
        "A-M4-06" => super::exec_cli::exec_command_surface(repo, &bin),
        "A-M4-09" => super::exec_cli::exec_exit_codes(repo, &bin),
        "A-M4-10" => super::exec_cli::exec_preprocessings(repo, &bin),
        "A-M5-05" => super::exec_cli::exec_pipe_degradation(repo, &bin),
        other => bad(format!("未知实跑判据：{other}"), "runtime"),
    }
}

pub(super) fn check_exec_headless(repo: &mut Repo, root: &Path, cid: &str) -> Outcome {
    let bin = match bin_or_manual(root) {
        Ok(bin) => bin,
        Err(outcome) => return outcome,
    };
    match cid {
        "A-M3-01" => super::exec_headless::exec_transcript(&bin, root),
        "A-M3-02" => super::exec_headless::exec_transcript_sha(&bin, root),
        "A-M3-03" => super::exec_headless::exec_result_md(&bin, root),
        "A-M3-04" => super::exec_headless::exec_journal(&bin, root),
        "A-M3-05" => super::exec_headless::exec_meta(&bin, root),
        "A-M3-06" => super::exec_headless::exec_status_line(&bin, root),
        "A-M4-01" => super::exec_session::exec_sessions_list(&bin),
        "A-M4-02" => super::exec_session::exec_sessions_rm(&bin),
        "A-M4-03" => super::exec_session::exec_settings_merge(repo, &bin, root),
        "A-M4-04" => super::exec_session::exec_context_block(&bin, root),
        "A-M4-05" => super::exec_session::exec_forty_thousand_cut(&bin),
        "A-M4-08" => super::exec_session::exec_json_events(repo, &bin, root),
        other => bad(format!("未知实跑判据：{other}"), "runtime"),
    }
}

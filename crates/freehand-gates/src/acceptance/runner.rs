//! 运行仓库里已有的真实测试（`cargo test -p … --test …` 或 `node --test`），把逐测试结果解析成可判定证据。
//!
//! 验收门禁的 `runtime` 档不再以“源码里存在测试名/断言片段”为证据：它用 [`Runner`] 真正执行被映射的测试，
//! 并要求每个列出的测试在输出里明确 `ok`。三种结果分开处理：
//! * 测试 `ok`（且没有被 `SKIP` 标记）→ 通过；
//! * 测试失败 / 未被执行 / 被 `#[ignore]` / 编译或启动失败 → 失败（auto-fail）；
//! * 测试因缺少可选依赖而打印 `SKIP <name>: <reason>` 并正常退出 → 记 `manual` 并把跳过原因原样写进证据，
//!   绝不把跳过算作通过。解析器仍兼容旧 skip helper 的固定 panic 后缀，但 runner 不设置会触发它的开关。
//!
//! 同一进程内按（包、目标、测试名集合）缓存结果，避免多条判据重复启动同一批测试。

use super::*;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 测试的逐条结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Case {
    Passed,
    Failed,
    Ignored,
    /// 因缺少可选依赖而按策略跳过（原因原样保留）。
    Skipped(String),
}

/// 一次测试命令的完整结果。
#[derive(Clone, Debug)]
pub(super) struct TestRun {
    pub(super) command: String,
    /// 启动/超时/编译失败等“整条命令没有正常跑完”的错误；`manual_error` 为真时按缺少依赖记 manual。
    pub(super) error: Option<String>,
    pub(super) manual_error: bool,
    pub(super) cases: BTreeMap<String, Case>,
    pub(super) tail: String,
}

/// 一组必跑测试的结论。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Pass,
    Fail(String),
    Manual(String),
}

/// 已编译目标的种类。
#[derive(Clone, Copy)]
pub(super) enum CargoTarget<'a> {
    Test(&'a str),
    Lib,
}

/// 多组测试执行结果的汇总输入。
pub(super) struct RunPart<'a> {
    pub(super) run: Rc<TestRun>,
    pub(super) names: &'a [&'a str],
}

pub(super) struct Runner {
    root: PathBuf,
    cache: RefCell<BTreeMap<String, Rc<TestRun>>>,
}

const DEFAULT_TIMEOUT_S: u64 = 900;

fn timeout() -> Duration {
    let seconds = std::env::var("FREEHAND_ACCEPTANCE_TEST_TIMEOUT_S")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_TIMEOUT_S);
    Duration::from_secs(seconds)
}

struct ProcOutput {
    success: bool,
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    timed_out: bool,
}

/// 运行子进程并读取全部输出；超时后杀掉整棵进程树并标记 `timed_out`。
fn run_process(mut command: Command, limit: Duration) -> Result<ProcOutput, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| format!("无法启动命令：{error}"))?;
    let pid = child.id();
    let mut stdout_pipe = child.stdout.take().expect("stdout is piped");
    let mut stderr_pipe = child.stderr.take().expect("stderr is piped");
    let stdout_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buffer);
        buffer
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buffer);
        buffer
    });
    let deadline = Instant::now() + limit;
    let mut status = None;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(finished)) => {
                status = Some(finished);
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(format!("等待子进程失败：{error}"));
            }
        }
    }
    let timed_out = status.is_none();
    if timed_out {
        kill_tree(pid);
        let _ = child.kill();
        let _ = child.wait();
    }
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    Ok(ProcOutput {
        success: !timed_out
            && status
                .and_then(|finished| finished.code())
                .is_some_and(|code| code == 0),
        code: status.and_then(|finished| finished.code()),
        stdout,
        stderr,
        timed_out,
    })
}

fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill")
            .args(["-KILL", &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// 验收门禁里外部命令（`freehand` 子进程、bash、git、taskkill 等）的默认超时；超时视为该判据的问题，不挂死。
pub(super) const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

fn spawn_reader<R: Read + Send + 'static>(
    mut pipe: R,
    buffer: Arc<Mutex<Vec<u8>>>,
    done: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    if let Ok(mut guard) = buffer.lock() {
                        guard.extend_from_slice(&chunk[..read]);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        done.store(true, Ordering::Release);
    })
}

fn tail_for_error(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let chars: Vec<char> = text.trim().chars().collect();
    let start = chars.len().saturating_sub(300);
    chars[start..].iter().collect()
}

/// 运行外部子进程并读取 stdout/stderr，超过 `limit` 即杀掉整棵进程树并返回 [`io::ErrorKind::TimedOut`]
/// （错误信息带已捕获的输出）。
///
/// 与 `Command::output()` 的差别：如果子进程留下的后代（如 `freehand web --background` 的 daemon）继承了
/// stdout/stderr 管道，`output()` 会等不到 EOF 而永久挂死；这里在子进程退出后只宽限一小段时间收集已产生的输出，
/// 然后直接返回，不等待管道 EOF。stdin 由调用方配置（沙箱命令已设 `Stdio::null()`）；若调用方设为
/// `Stdio::piped()`，这里在子进程启动后立即关闭写端，等价于 `Command::output()` 的空输入。
pub(super) fn run_command_timeout(command: &mut Command, limit: Duration) -> io::Result<Output> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let pid = child.id();
    drop(child.stdin.take());
    let stdout_pipe = child.stdout.take().expect("stdout is piped");
    let stderr_pipe = child.stderr.take().expect("stderr is piped");
    let stdout_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stdout_done = Arc::new(AtomicBool::new(false));
    let stderr_done = Arc::new(AtomicBool::new(false));
    let stdout_reader = spawn_reader(stdout_pipe, Arc::clone(&stdout_buf), Arc::clone(&stdout_done));
    let stderr_reader = spawn_reader(stderr_pipe, Arc::clone(&stderr_buf), Arc::clone(&stderr_done));
    let deadline = Instant::now() + limit;
    let mut status = None;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(finished)) => {
                status = Some(finished);
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => {
                kill_tree(pid);
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
    }
    let timed_out = status.is_none();
    if timed_out {
        kill_tree(pid);
        let _ = child.kill();
        status = child.wait().ok();
    }
    // 普通命令退出即 EOF，读线程马上结束；留下后台 daemon 持有管道时等不到 EOF：给一个短宽限期拿已产生的输出，
    // 不 join 仍阻塞的读线程（drop 句柄，让它随管道关闭自然退出）。
    let grace = if timed_out {
        Duration::from_secs(2)
    } else {
        Duration::from_millis(500)
    };
    let grace_deadline = Instant::now() + grace;
    while Instant::now() < grace_deadline {
        if stdout_done.load(Ordering::Acquire) && stderr_done.load(Ordering::Acquire) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let stdout = stdout_buf.lock().map(|guard| guard.clone()).unwrap_or_default();
    let stderr = stderr_buf.lock().map(|guard| guard.clone()).unwrap_or_default();
    if stdout_done.load(Ordering::Acquire) {
        let _ = stdout_reader.join();
    }
    if stderr_done.load(Ordering::Acquire) {
        let _ = stderr_reader.join();
    }
    if timed_out {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "命令超时（{} s，已杀进程树，退出码 {:?}）；stdout={}；stderr={}",
                limit.as_secs_f64(),
                status.and_then(|finished| finished.code()),
                tail_for_error(&stdout),
                tail_for_error(&stderr),
            ),
        ));
    }
    let status = status.ok_or_else(|| io::Error::other("无法取得子进程退出状态"))?;
    Ok(Output { status, stdout, stderr })
}

fn tail_of(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(8);
    lines[start..].join(" | ")
}

/// 解析 libtest 输出。可选依赖跳过在 `FREEHAND_REQUIRE_DEPS=1` 下表现为 panic，消息带固定后缀，
/// 这里把它还原成 [`Case::Skipped`]，避免“跳过 = 通过”。
pub(super) fn parse_libtest(output: &str) -> BTreeMap<String, Case> {
    const SUFFIX: &str = " (FREEHAND_REQUIRE_DEPS is set)";
    let mut cases = BTreeMap::new();
    let mut skipped: BTreeMap<String, String> = BTreeMap::new();
    for raw in output.lines() {
        let line = raw.trim();
        if let Some(idx) = line.find(SUFFIX) {
            if let Some((name, reason)) = line[..idx].split_once(": ") {
                let name = name.trim();
                if !name.is_empty() && !name.contains(' ') {
                    skipped.insert(name.to_string(), reason.trim().to_string());
                }
            }
        }
        if let Some(rest) = line.strip_prefix("SKIP ") {
            if let Some((name, reason)) = rest.split_once(": ") {
                skipped.insert(name.trim().to_string(), reason.trim().to_string());
            }
        }
    }
    for raw in output.lines() {
        let line = raw.trim();
        let Some(rest) = line.strip_prefix("test ") else {
            continue;
        };
        let Some((name, status)) = rest.rsplit_once(" ... ") else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name.contains(' ') {
            continue;
        }
        let case = match status.trim() {
            "ok" => Case::Passed,
            "FAILED" => Case::Failed,
            "ignored" => Case::Ignored,
            _ => continue,
        };
        cases.insert(name.to_string(), case);
    }
    for (name, reason) in skipped {
        cases.insert(name, Case::Skipped(reason));
    }
    cases
}

fn parse_summary_count(part: &str, label: &str) -> Option<usize> {
    part.trim().strip_suffix(label)?.trim().parse().ok()
}

/// libtest 只有打印完整汇总行才算正常结束；测试全打印 `ok` 后在汇总行前 abort 时不能放行。
fn complete_libtest_summary(output: &str) -> bool {
    output.lines().any(|raw| {
        let line = raw.trim();
        let Some(rest) = line.strip_prefix("test result: ok. ") else {
            return false;
        };
        let mut parts = rest.split(';').map(str::trim);
        let Some(_passed) = parts.next().and_then(|part| parse_summary_count(part, "passed")) else {
            return false;
        };
        let Some(failed) = parts.next().and_then(|part| parse_summary_count(part, "failed")) else {
            return false;
        };
        let Some(_ignored) = parts.next().and_then(|part| parse_summary_count(part, "ignored")) else {
            return false;
        };
        failed == 0
    })
}

fn cargo_output_error(output: &ProcOutput, combined: &str, tail: &str) -> Option<String> {
    if output.timed_out {
        Some(format!("测试命令超时（{} s）", timeout().as_secs()))
    } else if !output.success {
        Some(format!(
            "命令退出码 {:?}（非零退出、编译或启动失败）：{tail}",
            output.code
        ))
    } else if !complete_libtest_summary(combined) {
        Some(format!(
            "命令退出 0 但缺少完整 `test result: ok. N passed; 0 failed; N ignored` 汇总行：{tail}"
        ))
    } else {
        None
    }
}

/// 解析 `node --test --test-reporter=tap` 的 TAP 行。
pub(super) fn parse_node_tap(output: &str) -> BTreeMap<String, Case> {
    let mut cases = BTreeMap::new();
    for raw in output.lines() {
        let line = raw.trim_end();
        let (ok, rest) = if let Some(rest) = line.strip_prefix("ok ") {
            (true, rest)
        } else if let Some(rest) = line.strip_prefix("not ok ") {
            (false, rest)
        } else {
            continue;
        };
        let Some((number, _)) = rest.split_once(' ') else {
            continue;
        };
        if !number.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let name_part = rest[number.len() + 1..].trim_start();
        let Some(name_part) = name_part.strip_prefix("- ") else {
            continue;
        };
        let mut name = name_part.trim().to_string();
        let mut skipped = None;
        if let Some((before, directive)) = name.split_once(" # SKIP") {
            let reason = directive.trim_start_matches([':', ' ']).to_string();
            name = before.trim().to_string();
            skipped = Some(reason);
        } else if let Some((before, directive)) = name.split_once(" # TODO") {
            // 0.2.2.5: an expected failure (TODO) is not a pass; count it as skipped so it reads as manual rather
            // than being reported as a passing test.
            let todo_reason = format!("TODO{}", directive.trim_end());
            name = before.trim().to_string();
            skipped = Some(todo_reason);
        }
        if name.is_empty() {
            continue;
        }
        let case = if let Some(reason) = skipped {
            Case::Skipped(reason)
        } else if ok {
            Case::Passed
        } else {
            Case::Failed
        };
        cases.insert(name, case);
    }
    cases
}

/// 一组必跑测试的判定（纯函数，便于负例单测）。
pub(super) fn verdict(run: &TestRun, names: &[&str]) -> Verdict {
    if let Some(error) = &run.error {
        return if run.manual_error {
            Verdict::Manual(error.clone())
        } else {
            Verdict::Fail(error.clone())
        };
    }
    let mut missing = Vec::new();
    let mut failed = Vec::new();
    let mut ignored = Vec::new();
    let mut skipped = Vec::new();
    for name in names {
        match run.cases.get(*name) {
            None => missing.push(*name),
            Some(Case::Passed) => {}
            Some(Case::Failed) => failed.push(*name),
            Some(Case::Ignored) => ignored.push(*name),
            Some(Case::Skipped(reason)) => skipped.push(format!("{name}: {reason}")),
        }
    }
    if !missing.is_empty() {
        return Verdict::Fail(format!(
            "命令没有运行这些测试（名称未匹配或未构建）：{}；输出尾部：{}",
            missing.join(", "),
            run.tail
        ));
    }
    if !failed.is_empty() {
        return Verdict::Fail(format!("测试失败：{}；输出尾部：{}", failed.join(", "), run.tail));
    }
    if !ignored.is_empty() {
        return Verdict::Fail(format!("测试被 #[ignore] 跳过，不构成证据：{}", ignored.join(", ")));
    }
    if !skipped.is_empty() {
        return Verdict::Manual(format!("测试因缺少可选依赖而跳过：{}", skipped.join("；")));
    }
    Verdict::Pass
}

impl Runner {
    pub(super) fn new(root: &Path) -> Runner {
        Runner {
            root: root.to_path_buf(),
            cache: RefCell::new(BTreeMap::new()),
        }
    }

    /// 运行 `cargo test -p <package> (--test <name> | --lib) -- --exact --test-threads=1 <names...>`。
    pub(super) fn cargo(&self, package: &str, target: CargoTarget<'_>, names: &[&str]) -> Rc<TestRun> {
        let mut clean: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        clean.sort();
        clean.dedup();
        let target_text = match target {
            CargoTarget::Test(name) => format!("--test {name}"),
            CargoTarget::Lib => "--lib".to_string(),
        };
        let key = format!("cargo|{package}|{target_text}|{}", clean.join(","));
        if let Some(hit) = self.cache.borrow().get(&key) {
            return Rc::clone(hit);
        }
        let mut args = vec!["test".to_string(), "-p".to_string(), package.to_string()];
        match target {
            CargoTarget::Test(name) => args.extend(["--test".to_string(), name.to_string()]),
            CargoTarget::Lib => args.push("--lib".to_string()),
        }
        args.extend(["--".to_string(), "--exact".to_string(), "--test-threads=1".to_string()]);
        args.extend(clean.iter().cloned());
        let command_text = format!(
            "cargo test -p {package} {target_text} -- --exact --test-threads=1 {}",
            clean.join(" ")
        );
        self.exec_cargo(key, command_text, args)
    }

    /// 运行整个测试目标（不传过滤名），用于逐 action 套件等需要全量用例的判据。
    pub(super) fn cargo_suite(&self, package: &str, target: CargoTarget<'_>) -> Rc<TestRun> {
        let target_text = match target {
            CargoTarget::Test(name) => format!("--test {name}"),
            CargoTarget::Lib => "--lib".to_string(),
        };
        let key = format!("cargo-suite|{package}|{target_text}");
        if let Some(hit) = self.cache.borrow().get(&key) {
            return Rc::clone(hit);
        }
        let mut args = vec!["test".to_string(), "-p".to_string(), package.to_string()];
        match target {
            CargoTarget::Test(name) => args.extend(["--test".to_string(), name.to_string()]),
            CargoTarget::Lib => args.push("--lib".to_string()),
        }
        args.extend(["--".to_string(), "--test-threads=1".to_string()]);
        let command_text = format!("cargo test -p {package} {target_text} -- --test-threads=1");
        self.exec_cargo(key, command_text, args)
    }

    fn exec_cargo(&self, key: String, command_text: String, args: Vec<String>) -> Rc<TestRun> {
        let cargo = std::env::var("FREEHAND_CARGO")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var("CARGO").ok().filter(|value| !value.is_empty()))
            .unwrap_or_else(|| "cargo".to_string());
        let mut command = Command::new(&cargo);
        command.args(&args);
        command
            .current_dir(&self.root)
            .env("CARGO_TERM_COLOR", "never")
            .env("NO_COLOR", "1")
            .env_remove("FREEHAND_REQUIRE_DEPS");
        let started = Instant::now();
        let run = match run_process(command, timeout()) {
            Ok(output) => {
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                let cases = parse_libtest(&combined);
                let tail = tail_of(&combined);
                let error = cargo_output_error(&output, &combined, &tail);
                TestRun {
                    command: command_text.clone(),
                    error,
                    manual_error: false,
                    cases,
                    tail,
                }
            }
            Err(error) => TestRun {
                command: command_text.clone(),
                error: Some(error),
                manual_error: false,
                cases: BTreeMap::new(),
                tail: String::new(),
            },
        };
        if std::env::var_os("FREEHAND_ACCEPTANCE_TIMING").is_some() {
            eprintln!(
                "[acceptance-timing] {:.1}s {command_text}",
                started.elapsed().as_secs_f64()
            );
        }
        let shared = Rc::new(run);
        self.cache.borrow_mut().insert(key, Rc::clone(&shared));
        shared
    }

    /// 运行 `node --test --test-reporter=tap <dir>/<file>`；缺 node 时记 manual 而不是通过。
    pub(super) fn node_file(&self, dir: &str, file: &str) -> Rc<TestRun> {
        let key = format!("node|{dir}|{file}");
        if let Some(hit) = self.cache.borrow().get(&key) {
            return Rc::clone(hit);
        }
        let command_text = format!("node --test --test-reporter=tap {dir}/{file}");
        let mut command = Command::new("node");
        command
            .args(["--test", "--test-reporter=tap", file])
            .current_dir(self.root.join(dir))
            .env("NO_COLOR", "1");
        let started = Instant::now();
        let run = match run_process(command, timeout()) {
            Ok(output) => {
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                let cases = parse_node_tap(&combined);
                let tail = tail_of(&combined);
                let error = if output.timed_out {
                    Some(format!("测试命令超时（{} s）", timeout().as_secs()))
                } else if !output.success {
                    // 0.2.2.5: a non-zero exit is a failure even when some cases parsed as ok (the file itself
                    // crashed/errored, or another case in the same file failed without a TAP line).
                    let failed: Vec<String> = cases
                        .iter()
                        .filter(|(_, case)| matches!(case, Case::Failed))
                        .map(|(name, _)| name.clone())
                        .collect();
                    Some(format!(
                        "Node 测试命令退出码 {:?}：{tail}；失败用例：{}",
                        output.code,
                        if failed.is_empty() {
                            "（未从 TAP 解析到，查看上方输出）".to_string()
                        } else {
                            failed.join(", ")
                        }
                    ))
                } else {
                    None
                };
                TestRun {
                    command: command_text.clone(),
                    error,
                    manual_error: false,
                    cases,
                    tail,
                }
            }
            Err(error) => TestRun {
                command: command_text.clone(),
                error: Some(format!("缺少依赖：{error}（需要 Node.js 24+ 与已安装的依赖）")),
                manual_error: true,
                cases: BTreeMap::new(),
                tail: String::new(),
            },
        };
        if std::env::var_os("FREEHAND_ACCEPTANCE_TIMING").is_some() {
            eprintln!(
                "[acceptance-timing] {:.1}s {command_text}",
                started.elapsed().as_secs_f64()
            );
        }
        let shared = Rc::new(run);
        self.cache.borrow_mut().insert(key, Rc::clone(&shared));
        shared
    }
}

/// 把多组测试的判定合成一个 [`Outcome`]：任何一个失败即失败；否则任何跳过即 manual；全部通过才是 runtime auto-pass。
pub(super) fn combine_runs(cid: &str, summary: &str, parts: Vec<RunPart<'_>>) -> Outcome {
    let mut passed = Vec::new();
    let mut manuals = Vec::new();
    for part in parts {
        match verdict(&part.run, part.names) {
            Verdict::Fail(message) => {
                return bad(
                    format!("{cid} 实跑失败：{message}（命令：{}）", part.run.command),
                    "runtime",
                )
            }
            Verdict::Manual(message) => manuals.push(format!("{message}（{}）", part.run.command)),
            Verdict::Pass => passed.push(format!("`{}`：{} 全部通过", part.run.command, part.names.join(", "))),
        }
    }
    if !manuals.is_empty() {
        return manual(
            format!("{cid} 实跑的测试因环境依赖被跳过，不计为通过：{}", manuals.join("；")),
            passed.join("；"),
        );
    }
    ok(format!("{cid} {summary}；实跑 {}", passed.join("；")), "runtime")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with(cases: &[(&str, Case)]) -> TestRun {
        TestRun {
            command: "cargo test -p demo --test demo -- --exact --test-threads=1 a b".to_string(),
            error: None,
            manual_error: false,
            cases: cases
                .iter()
                .map(|(name, case)| (name.to_string(), case.clone()))
                .collect(),
            tail: "tail".to_string(),
        }
    }

    #[test]
    fn parse_libtest_reads_pass_fail_ignore_and_required_deps_skip() {
        let output = "\
running 3 tests
test alpha ... ok
test beta ... FAILED
test gamma ... ignored
---- delta stdout ----
thread 'delta' panicked at tests/demo.rs:10:9:
delta: no interactive desktop (FREEHAND_REQUIRE_DEPS is set)
";
        let cases = parse_libtest(output);
        assert_eq!(cases.get("alpha"), Some(&Case::Passed));
        assert_eq!(cases.get("beta"), Some(&Case::Failed));
        assert_eq!(cases.get("gamma"), Some(&Case::Ignored));
        assert_eq!(
            cases.get("delta"),
            Some(&Case::Skipped("no interactive desktop".to_string()))
        );
        let skipped = parse_libtest("test alpha ... ok\nSKIP alpha: no desktop\n");
        assert_eq!(
            skipped.get("alpha"),
            Some(&Case::Skipped("no desktop".to_string())),
            "a passing test explicitly marked SKIP must remain manual"
        );
    }

    #[test]
    fn cargo_abort_after_ok_without_complete_summary_is_error() {
        let output = ProcOutput {
            success: false,
            code: Some(134),
            stdout: b"running 1 test\ntest alpha ... ok\n".to_vec(),
            stderr: b"fatal runtime error: abort\n".to_vec(),
            timed_out: false,
        };
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let cases = parse_libtest(&combined);
        assert_eq!(cases.get("alpha"), Some(&Case::Passed));
        let error = cargo_output_error(&output, &combined, "test alpha ... ok").expect("crash must error");
        assert!(error.contains("非零退出"), "unexpected error: {error}");
        let run = TestRun {
            command: "cargo test -p demo --test demo".to_string(),
            error: Some(error),
            manual_error: false,
            cases,
            tail: "abort".to_string(),
        };
        assert!(matches!(verdict(&run, &["alpha"]), Verdict::Fail(_)));

        let missing_summary = ProcOutput {
            success: true,
            code: Some(0),
            stdout: b"running 1 test\ntest alpha ... ok\n".to_vec(),
            stderr: Vec::new(),
            timed_out: false,
        };
        let combined = String::from_utf8_lossy(&missing_summary.stdout).into_owned();
        let error =
            cargo_output_error(&missing_summary, &combined, "test alpha ... ok").expect("missing summary must error");
        assert!(error.contains("缺少完整"), "unexpected error: {error}");

        let complete = ProcOutput {
            success: true,
            code: Some(0),
            stdout: b"running 1 test\ntest alpha ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n".to_vec(),
            stderr: Vec::new(),
            timed_out: false,
        };
        let combined = String::from_utf8_lossy(&complete.stdout).into_owned();
        assert!(cargo_output_error(&complete, &combined, "ok").is_none());

        let nonzero_with_summary = ProcOutput {
            success: false,
            code: Some(101),
            stdout: complete.stdout,
            stderr: Vec::new(),
            timed_out: false,
        };
        let combined = String::from_utf8_lossy(&nonzero_with_summary.stdout).into_owned();
        let error = cargo_output_error(&nonzero_with_summary, &combined, "ok")
            .expect("nonzero exit must error even with a summary");
        assert!(error.contains("非零退出"), "unexpected error: {error}");
    }

    #[test]
    fn verdict_fails_when_a_command_failed_errored_missed_or_ignored() {
        let passing = run_with(&[("a", Case::Passed), ("b", Case::Passed)]);
        assert_eq!(verdict(&passing, &["a", "b"]), Verdict::Pass);

        let failed = run_with(&[("a", Case::Passed), ("b", Case::Failed)]);
        assert!(matches!(verdict(&failed, &["a", "b"]), Verdict::Fail(message) if message.contains("测试失败")));

        let missing = run_with(&[("a", Case::Passed)]);
        assert!(matches!(verdict(&missing, &["a", "b"]), Verdict::Fail(message) if message.contains("没有运行")));

        let ignored = run_with(&[("a", Case::Ignored)]);
        assert!(matches!(verdict(&ignored, &["a"]), Verdict::Fail(message) if message.contains("#[ignore]")));

        let mut broken = passing.clone();
        broken.error = Some("命令退出码 Some(101)（编译或启动失败）".to_string());
        assert!(
            matches!(verdict(&broken, &["a"]), Verdict::Fail(_)),
            "run failure must not pass"
        );

        let mut missing_dependency = run_with(&[]);
        missing_dependency.error = Some("无法启动命令：program not found".to_string());
        missing_dependency.manual_error = true;
        assert!(matches!(verdict(&missing_dependency, &["a"]), Verdict::Manual(_)));

        let skipped = run_with(&[("a", Case::Skipped("node missing".to_string()))]);
        assert!(matches!(verdict(&skipped, &["a"]), Verdict::Manual(reason) if reason.contains("node missing")));
    }

    #[test]
    fn parse_node_tap_reads_ok_not_ok_and_skip_directives() {
        let output = "\
TAP version 13
ok 1 - first test
not ok 2 - broken test
ok 3 - skipped test # SKIP needs desktop
ok 4 - todo test # TODO later
";
        let cases = parse_node_tap(output);
        assert_eq!(cases.get("first test"), Some(&Case::Passed));
        assert_eq!(cases.get("broken test"), Some(&Case::Failed));
        assert_eq!(
            cases.get("skipped test"),
            Some(&Case::Skipped("needs desktop".to_string()))
        );
        assert!(
            matches!(cases.get("todo test"), Some(Case::Skipped(_))),
            "a TODO directive is not a pass"
        );
    }

    #[test]
    fn a_failed_command_wrapper_is_a_failure_not_a_pass() {
        // An empty output from a real failing command records no cases; verdict must fail on missing names.
        let mut command = Command::new("cmd");
        #[cfg(not(windows))]
        {
            command = Command::new("sh");
        }
        if cfg!(windows) {
            command.args(["/C", "exit 7"]);
        } else {
            command.args(["-c", "exit 7"]);
        }
        let output = run_process(command, Duration::from_secs(10)).expect("spawns");
        assert!(!output.success);
        let run = TestRun {
            command: "failing command".to_string(),
            error: Some(format!("命令退出码 {:?}", output.code)),
            manual_error: false,
            cases: BTreeMap::new(),
            tail: String::new(),
        };
        assert!(matches!(verdict(&run, &["a"]), Verdict::Fail(_)));
    }

    #[test]
    fn run_command_timeout_kills_a_slow_command_and_reports_timed_out() {
        let mut command = Command::new("cmd");
        if cfg!(windows) {
            command.args(["/C", "ping -n 10 127.0.0.1"]);
        } else {
            command = Command::new("sh");
            command.args(["-c", "sleep 5"]);
        }
        let started = Instant::now();
        let error = run_command_timeout(&mut command, Duration::from_millis(100))
            .expect_err("a command sleeping longer than the limit must time out");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut, "unexpected error: {error}");
        assert!(error.to_string().contains("超时"), "unexpected error: {error}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "run_command_timeout took {:?} instead of returning promptly",
            started.elapsed()
        );
    }

    #[test]
    fn run_command_timeout_returns_fast_command_output() {
        let mut command = Command::new("cmd");
        if cfg!(windows) {
            command.args(["/C", "echo hello"]);
        } else {
            command = Command::new("sh");
            command.args(["-c", "echo hello"]);
        }
        let output = run_command_timeout(&mut command, Duration::from_secs(10)).expect("fast command succeeds");
        assert!(output.status.success(), "status: {:?}", output.status);
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "hello");
    }
}

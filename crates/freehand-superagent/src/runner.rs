//! Async Worker process runner (§6.1/§6.5): prepare, spawn, stream NDJSON, timeout, report finalisation.
//!
//! The process template copies `freehand_agent::subtask` (piped stdio, `kill_on_drop`, Unix process group,
//! `kill_tree`, last `result` event, bounded reader joins) without touching that file (§2.3/§2.4).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

use crate::engine::Engine;
use crate::engine_admin::{LaunchContext, WorkerFinish};
use crate::executor::*;
use crate::log::{redact, Logger};
use crate::model::*;
use crate::process_id::ProcessIdentity;

/// Output kept from the `prepare` command (both streams are drained, only the tail is retained; review R3).
const PREPARE_OUTPUT_KEEP: usize = 1024 * 1024;
/// Longest Worker NDJSON line that is kept; the rest of the line is consumed and dropped (review R3).
const WORKER_LINE_LIMIT: usize = 1024 * 1024;
/// Worker stderr kept for the failure Report (the tail `stderr_tail` reads from; review R3).
const STDERR_TAIL_KEEP: usize = 2048;
/// Upper bound for one Assignment's raw NDJSON event log under `log/runner/` (review R3).
const EVENTS_FILE_LIMIT: u64 = 16 * 1024 * 1024;

/// The pid of one running Worker plus the identity captured right after the spawn. The stall watchdog and the
/// graceful stop go through [`WorkerPid::kill`], which refuses a pid that no longer belongs to the process this
/// daemon started (review R1/S-3).
#[derive(Default)]
pub struct WorkerPid {
    pid: AtomicU32,
    identity: Mutex<Option<ProcessIdentity>>,
}

impl WorkerPid {
    pub fn new() -> Arc<WorkerPid> {
        Arc::new(WorkerPid::default())
    }

    pub fn set(&self, pid: u32, identity: Option<ProcessIdentity>) {
        self.pid.store(pid, Ordering::SeqCst);
        *self.identity.lock().unwrap_or_else(|e| e.into_inner()) = identity;
    }

    pub fn load(&self) -> (u32, Option<ProcessIdentity>) {
        let identity = self.identity.lock().unwrap_or_else(|e| e.into_inner()).clone();
        (self.pid.load(Ordering::SeqCst), identity)
    }

    /// Kill the Worker's process tree, but only while the pid still is that Worker. `false` means the pid was
    /// skipped: the process is gone or the number was reused by something else.
    pub fn kill(&self) -> bool {
        let (pid, identity) = self.load();
        if pid == 0 || !crate::process_id::verify_pid(pid, identity.as_ref()) {
            return false;
        }
        freehand_agent::bash::kill_tree(pid);
        true
    }
}

/// Read `pipe` to EOF while keeping only its last `keep` bytes: the child is always drained (it can never block
/// on a full pipe) but memory stays bounded however much it writes (review R3).
pub(crate) async fn read_tail(mut pipe: impl tokio::io::AsyncRead + Unpin, keep: usize) -> String {
    let mut tail: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; 8192];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) => break,
            Ok(read) => {
                tail.extend_from_slice(&chunk[..read]);
                if tail.len() > keep {
                    let drop = tail.len() - keep;
                    tail.drain(..drop);
                }
            }
            Err(_) => break,
        }
    }
    // Drop a partial UTF-8 sequence left at the front by the tail cut.
    let aligned = tail.iter().position(|byte| byte & 0xC0 != 0x80).unwrap_or(tail.len());
    String::from_utf8_lossy(&tail[aligned..]).into_owned()
}

/// Live worker activity for the stall watchdog: last NDJSON line time and event count.
pub struct WorkerTrack {
    started_at: f64,
    inner: Mutex<TrackState>,
}

struct TrackState {
    last_event_at: f64,
    events: usize,
}

impl WorkerTrack {
    pub fn new(now: f64) -> WorkerTrack {
        WorkerTrack {
            started_at: now,
            inner: Mutex::new(TrackState {
                last_event_at: now,
                events: 0,
            }),
        }
    }
    pub fn touch(&self, now: f64) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.last_event_at = now.max(guard.last_event_at);
        guard.events += 1;
    }
    /// `(started_at, last_event_at, events)`.
    pub fn snapshot(&self) -> (f64, f64, usize) {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (self.started_at, guard.last_event_at, guard.events)
    }
}

pub struct WorkerContext {
    pub engine: Arc<Engine>,
    pub state_dir: PathBuf,
    pub freehand_home: PathBuf,
    pub worker_bin: Option<PathBuf>,
    pub logger: Arc<Logger>,
    pub clock: Arc<dyn Fn() -> f64 + Send + Sync>,
    pub yolo: bool,
}

impl WorkerContext {
    pub fn now(&self) -> f64 {
        (self.clock)()
    }
}

/// First launch only: create the Ticket work directory, or run the configured `prepare` command (10 min cap,
/// §6.3). Output is redacted before it can reach a Report. A prepare failure leaves the Ticket in `failed`.
async fn prepare_workdir(
    ctx: &WorkerContext,
    ticket: &Ticket,
    assignment_id: &str,
    cfg: &crate::config::SuperAgentConfig,
) -> Result<(), String> {
    let workdir = Path::new(&ticket.workdir);
    let command = cfg.executor.prepare.trim();
    if command.is_empty() {
        return std::fs::create_dir_all(workdir)
            .map_err(|error| format!("cannot create workdir {}: {error}", workdir.display()));
    }
    let root = workdir.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    std::fs::create_dir_all(&root)
        .map_err(|error| format!("cannot create execution root {}: {error}", root.display()))?;
    let bash = freehand_agent::bash::locate_bash(&|name| std::env::var_os(name), &|path: &Path| path.is_file())
        .ok_or_else(|| "prepare: no bash found".to_string())?;
    let mut cmd = tokio::process::Command::new(&bash);
    cmd.arg("-c")
        .arg(command)
        .current_dir(&root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in prepare_env(ticket, assignment_id) {
        cmd.env(key, value);
    }
    cmd.env("FREEHAND_SUPERAGENT_STATE_DIR", &ctx.state_dir);
    cmd.env("FREEHAND_HOME", &ctx.freehand_home);
    for key in removed_env() {
        cmd.env_remove(key);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.as_std_mut().process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|error| format!("prepare could not start: {error}"))?;
    let pid = child.id().unwrap_or(0);
    let identity = crate::process_id::capture(pid);
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_task = tokio::spawn(async move {
        match out_pipe.take() {
            Some(pipe) => read_tail(pipe, PREPARE_OUTPUT_KEEP).await,
            None => String::new(),
        }
    });
    let err_task = tokio::spawn(async move {
        match err_pipe.take() {
            Some(pipe) => read_tail(pipe, PREPARE_OUTPUT_KEEP).await,
            None => String::new(),
        }
    });
    let mut waited = Box::pin(child.wait());
    let timeout = Duration::from_secs(600);
    let exit_ok = match tokio::select! {
        result = &mut waited => Some(result),
        _ = tokio::time::sleep(timeout) => None,
    } {
        Some(Ok(status)) => status.success(),
        Some(Err(_)) => false,
        None => {
            if crate::process_id::verify_pid(pid, identity.as_ref()) {
                freehand_agent::bash::kill_tree(pid);
            }
            let _ = tokio::time::timeout(Duration::from_secs(2), &mut waited).await;
            let _ = stdout_tail(out_task).await;
            let _ = stdout_tail(err_task).await;
            return Err(format!("prepare timed out after {}s", timeout.as_secs()));
        }
    };
    let stdout = stdout_tail(out_task).await;
    let stderr = stdout_tail(err_task).await;
    if !exit_ok {
        let combined = format!("{}\n{}", stdout, stderr);
        let tail: String = combined
            .chars()
            .rev()
            .take(2048)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!("prepare failed: {}", redact(tail.trim())));
    }
    if !workdir.is_dir() {
        return Err(format!("prepare succeeded but did not create {}", workdir.display()));
    }
    Ok(())
}

async fn stdout_tail(task: tokio::task::JoinHandle<String>) -> String {
    match tokio::time::timeout(Duration::from_secs(2), task).await {
        Ok(Ok(text)) => text,
        Ok(Err(_)) => String::new(),
        Err(_) => String::new(),
    }
}

/// Run one pending Assignment as a Worker subprocess to completion, then finalise its Report (§6.1/§6.2).
pub async fn run_worker(
    ctx: Arc<WorkerContext>,
    assignment_id: String,
    track: Arc<WorkerTrack>,
    pid_slot: Arc<WorkerPid>,
) {
    let launch = match ctx.engine.begin_launch(&assignment_id, ctx.now()) {
        Ok(context) => context,
        Err(error) => {
            ctx.logger
                .warn(&format!("assignment {assignment_id} could not start: {error}"));
            return;
        }
    };
    let LaunchContext {
        assignment,
        ticket,
        inputs,
        cfg,
    } = launch;
    // The approval gate is re-read before every launch, not only when the daemon starts: `extras.json` may
    // have been deleted, disabled or switched to `yolo` since then, and a Worker started without a gate is
    // exactly what the gate exists to prevent (review S-1).
    let yolo = ctx.yolo || cfg.executor.approval == "yolo";
    if !yolo {
        let gate = crate::doctor::gate_info(&ctx.freehand_home);
        if let Some(problem) = gate.problem {
            let detail = format!("approval gate is not enforcing: {problem}");
            let finish = WorkerFinish {
                success: false,
                sidecar: None,
                block: None,
                detail: detail.clone(),
                end_reason: "failed_launch",
            };
            let _ = ctx.engine.finish_assignment(&assignment.id, finish, ctx.now());
            ctx.engine.set_health("gate", "error", &problem, ctx.now());
            ctx.engine.set_health("executor", "error", &detail, ctx.now());
            ctx.logger
                .error(&format!("worker for ticket {} refused: {detail}", ticket.id));
            return;
        }
    }
    if !Path::new(&ticket.workdir).is_dir() {
        if let Err(detail) = prepare_workdir(&ctx, &ticket, &assignment.id, &cfg).await {
            let finish = WorkerFinish {
                success: false,
                sidecar: None,
                block: None,
                detail,
                end_reason: "failed_launch",
            };
            let _ = ctx.engine.finish_assignment(&assignment.id, finish, ctx.now());
            return;
        }
    }
    let report_file = ctx.engine.report_file(&ticket.short_name, &assignment.id);
    if let Some(parent) = report_file.parent() {
        let _ = std::fs::create_dir_all(parent);
        crate::config::restrict_once(parent, true);
    }
    let reports_dir = crate::config::reports_dir(&ctx.state_dir);
    if reports_dir.is_dir() {
        crate::config::restrict_once(&reports_dir, true);
    }
    let _ = std::fs::remove_file(&report_file);
    let task = task_text(&ticket, &cfg, &inputs);
    let args = worker_args(ticket.session_id.as_deref(), yolo);
    let Some(binary) = resolve_worker_binary(ctx.worker_bin.as_deref()) else {
        let finish = WorkerFinish {
            success: false,
            sidecar: None,
            block: None,
            detail: "no freehand-rs worker binary found (set FREEHAND_SUPERAGENT_BIN)".into(),
            end_reason: "failed_launch",
        };
        let _ = ctx.engine.finish_assignment(&assignment.id, finish, ctx.now());
        return;
    };
    let envs = worker_env(
        &ctx.state_dir,
        &ctx.freehand_home,
        &report_file,
        &ticket,
        &assignment.id,
        &cfg,
    );
    let mut command = tokio::process::Command::new(&binary);
    command
        .args(&args)
        .current_dir(&ticket.workdir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in &envs {
        command.env(key, value);
    }
    for key in removed_env() {
        command.env_remove(key);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.as_std_mut().process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let finish = WorkerFinish {
                success: false,
                sidecar: None,
                block: None,
                detail: format!("worker could not start {}: {error}", binary.display()),
                end_reason: "failed_launch",
            };
            let _ = ctx.engine.finish_assignment(&assignment.id, finish, ctx.now());
            return;
        }
    };
    let pid = child.id().unwrap_or(0);
    // Capture the process identity now, while the pid is definitely still this Worker: `recover`,
    // `stop_ticket`, the stall watchdog and `stop-daemon` will compare it before killing anything (R1/S-3).
    let identity = crate::process_id::capture(pid);
    pid_slot.set(pid, identity.clone());
    ctx.engine
        .set_assignment_pid(&assignment.id, pid, identity.as_ref(), ctx.now());
    // The task text goes to stdin, never to argv: a long issue would exceed the Windows command-line limit.
    if let Some(mut stdin) = child.stdin.take() {
        let bytes = task.into_bytes();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let _ = stdin.write_all(&bytes).await;
            let _ = stdin.shutdown().await;
        });
    }
    ctx.logger.info(&format!(
        "worker started: ticket={} assignment={} pid={} binary={}",
        ticket.id,
        assignment.id,
        pid,
        binary.display()
    ));
    // The event log lives under the trusted state directory, never inside the Ticket workdir: `prepare`
    // may fill workdir from an untrusted repository, where `.runner`/`events.ndjson` could be a symlink
    // or reparse point redirecting the append elsewhere. Both path segments are encoded by the helper.
    let events_path = crate::config::runner_events_path(&ctx.state_dir, &ticket.short_name, &assignment.id);
    if let Some(parent) = events_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let track_reader = Arc::clone(&track);
    let clock_reader = Arc::clone(&ctx.clock);
    let engine_reader = Arc::clone(&ctx.engine);
    let ticket_id_reader = ticket.id.clone();
    let stdout_task = tokio::spawn(async move {
        use std::io::Write as _;
        let mut result_status: Option<String> = None;
        let mut result_summary: Option<String> = None;
        let mut session_seen = false;
        let mut events_file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&events_path)
            .ok();
        let mut events_bytes = events_file
            .as_ref()
            .and_then(|_| std::fs::metadata(&events_path).ok())
            .map(|meta| meta.len())
            .unwrap_or(0);
        let mut events_capped = false;
        if let Some(pipe) = out_pipe.take() {
            // Lines are read in bounded chunks instead of `lines()`: one line without a newline would
            // otherwise be buffered whole, and a Worker that writes a gigabyte of it would take the daemon
            // with it. Excess bytes are consumed and dropped so the child never blocks on a full pipe (R3).
            let mut reader = BufReader::with_capacity(64 * 1024, pipe);
            let mut line: Vec<u8> = Vec::new();
            let mut truncated = false;
            loop {
                let (consumed, complete, eof) = {
                    let next = reader.fill_buf().await;
                    match next {
                        Ok(chunk) if !chunk.is_empty() => {
                            let newline = chunk.iter().position(|byte| *byte == b'\n');
                            let end = newline.unwrap_or(chunk.len());
                            let room = WORKER_LINE_LIMIT.saturating_sub(line.len());
                            if end > room {
                                line.extend_from_slice(&chunk[..room]);
                                truncated = true;
                            } else {
                                line.extend_from_slice(&chunk[..end]);
                            }
                            (end + usize::from(newline.is_some()), newline.is_some(), false)
                        }
                        // End of stream: a last line without its newline still counts.
                        _ => (0, !line.is_empty(), true),
                    }
                };
                if consumed > 0 {
                    reader.consume(consumed);
                }
                if !complete {
                    if eof {
                        break;
                    }
                    continue;
                }
                let was_truncated = std::mem::replace(&mut truncated, false);
                let text = String::from_utf8_lossy(&line).into_owned();
                line.clear();
                let now = (clock_reader)();
                track_reader.touch(now);
                if let Some(file) = events_file.as_mut() {
                    if events_bytes >= EVENTS_FILE_LIMIT {
                        if !events_capped {
                            events_capped = true;
                            engine_reader.set_health(
                                "executor",
                                "warn",
                                &format!("runner event log reached its {EVENTS_FILE_LIMIT} byte cap"),
                                now,
                            );
                        }
                    } else if !was_truncated {
                        let _ = file.write_all(text.as_bytes());
                        let _ = file.write_all(b"\n");
                        events_bytes += text.len() as u64 + 1;
                    }
                }
                // A line that was cut at the limit is not a real event any more: never feed it to the parser.
                if was_truncated {
                    if eof {
                        break;
                    }
                    continue;
                }
                match parse_worker_event(&text) {
                    Some(WorkerEvent::Session { id, .. }) if !session_seen && !id.is_empty() => {
                        session_seen = true;
                        engine_reader.set_ticket_session(&ticket_id_reader, &id, now);
                    }
                    Some(WorkerEvent::Result { status, summary }) => {
                        result_status = Some(status);
                        result_summary = summary;
                    }
                    _ => {}
                }
                if eof {
                    break;
                }
            }
        }
        (result_status, result_summary)
    });
    let stderr_task = tokio::spawn(async move {
        match err_pipe.take() {
            Some(pipe) => read_tail(pipe, STDERR_TAIL_KEEP).await,
            None => String::new(),
        }
    });
    let timeout = Duration::from_secs(cfg.effective_timeout_seconds());
    let mut waited = Box::pin(child.wait());
    let mut exit_ok = false;
    let timed_out = match tokio::select! {
        result = &mut waited => Some(result),
        _ = tokio::time::sleep(timeout) => None,
    } {
        Some(result) => {
            exit_ok = matches!(result, Ok(status) if status.success());
            false
        }
        None => {
            // `pid` is this process's own unreaped child: the OS cannot hand the number to anybody else, so
            // no identity check is needed here (unlike the persisted pids handled by `process_id`).
            freehand_agent::bash::kill_tree(pid);
            let _ = tokio::time::timeout(Duration::from_secs(2), &mut waited).await;
            true
        }
    };
    let mut stdout_task = stdout_task;
    let (result_status, result_summary) = match tokio::time::timeout(Duration::from_secs(2), &mut stdout_task).await {
        Ok(Ok(value)) => value,
        _ => {
            stdout_task.abort();
            (None, None)
        }
    };
    let mut stderr_task = stderr_task;
    let stderr = match tokio::time::timeout(Duration::from_secs(2), &mut stderr_task).await {
        Ok(Ok(text)) => text,
        _ => {
            stderr_task.abort();
            String::new()
        }
    };
    let sidecar = read_sidecar(&report_file);
    let block = result_summary.as_deref().and_then(block_report);
    let result_ok = result_status.as_deref().map(result_is_success).unwrap_or(false);
    let success = !timed_out && exit_ok && result_ok;
    let detail = if timed_out {
        format!("worker timed out after {}s", timeout.as_secs())
    } else if success {
        String::new()
    } else {
        let mut detail = stderr_tail(&stderr);
        if detail.is_empty() {
            detail = format!(
                "worker exited without a successful result (exit_ok={exit_ok}, result_status={})",
                result_status.as_deref().unwrap_or("none")
            );
        }
        if let Some(summary) = result_summary.as_deref().filter(|text| !text.trim().is_empty()) {
            if detail.len() < 1024 {
                detail.push_str(&format!("\nresult.summary: {summary}"));
            }
        }
        detail
    };
    let end_reason = if success {
        "report"
    } else if timed_out {
        "timeout"
    } else {
        "exit"
    };
    ctx.logger.info(&format!(
        "worker finished: ticket={} assignment={} success={success} reason={end_reason}",
        ticket.id, assignment.id
    ));
    let finish = WorkerFinish {
        success,
        sidecar,
        block,
        detail: redact(&detail),
        end_reason,
    };
    if let Err(error) = ctx.engine.finish_assignment(&assignment.id, finish, ctx.now()) {
        ctx.logger
            .error(&format!("finish assignment {} failed: {error}", assignment.id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn read_tail_drains_the_pipe_but_keeps_only_the_tail() {
        let mut data = b"head-marker".to_vec();
        data.extend(std::iter::repeat_n(b'x', 200_000));
        data.extend_from_slice(b"tail-marker");
        let text = read_tail(std::io::Cursor::new(data), 64).await;
        assert!(text.ends_with("tail-marker"), "{text}");
        assert!(text.len() <= 64, "kept {} bytes", text.len());
        assert!(!text.contains("head-marker"), "{text}");
    }

    #[tokio::test]
    async fn read_tail_does_not_split_a_utf8_sequence() {
        // 3-byte characters: the tail cut lands in the middle of one of them.
        let mut data = "界".repeat(500).into_bytes();
        data.extend_from_slice(b"ok");
        let text = read_tail(std::io::Cursor::new(data), 7).await;
        assert!(text.ends_with("ok"), "{text}");
        assert!(!text.contains('\u{fffd}'), "the cut left a replacement char: {text:?}");
        assert!(text.chars().all(|ch| ch == '界' || ch == 'o' || ch == 'k'), "{text:?}");
    }

    #[test]
    fn worker_pid_refuses_a_zero_or_unknown_pid() {
        let slot = WorkerPid::new();
        assert!(slot.load().0 == 0);
        assert!(!slot.kill(), "an unset slot must never kill anything");
        slot.set(4_000_000, None);
        assert!(!slot.kill(), "a pid that names no process must not be killed");
    }

    #[test]
    fn worker_pid_kills_only_while_the_identity_matches() {
        let me = std::process::id();
        let identity = crate::process_id::capture(me).expect("this process is inspectable");
        let slot = WorkerPid::new();
        slot.set(me, Some(identity.clone()));
        assert_eq!(slot.load().0, me);
        // A wrong creation marker is refused: the caller learns nothing was killed.
        slot.set(
            me,
            Some(crate::process_id::ProcessIdentity {
                created: "0".into(),
                image: identity.image.clone(),
            }),
        );
        assert!(!slot.kill());
    }
}

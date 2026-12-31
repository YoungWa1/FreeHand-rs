//! The `bash` tool: run a command, keep its output in a file, hand the model a bounded slice of it.
//!
//! Ported from `tool_bash` (`agent.Agent.tool_bash`). The eight notes in `docs/06-impl-agentloop.md` §1.7 are the
//! whole design: write the `$ command` header through the same file descriptor the child inherits, give the child
//! its own process group so a cancel can reach the whole tree, and read the output back in two levels — a byte
//! budget for the file, a character budget for the model.
//!
//! Platform notes:
//!
//! * Windows has no `killpg`. The child gets `CREATE_NEW_PROCESS_GROUP` (what upstream's `wincompat.py` does) and
//!   [`kill_tree`] runs `taskkill /F /T /PID <pid>`, which walks the whole descendant tree. Upstream records the
//!   Windows exit code here (`1` after a forced kill) where POSIX records `-9`; that difference is upstream's too.
//! * Unix gets `setsid`-equivalent behaviour through `Command::process_group(0)` and a `kill(-pid, SIGKILL)`.
//! * A command that cannot even start (missing shell, unwritable output file) raises in Python, and `run_turn`
//!   turns that into the "tool error" result (`agent.Agent.run_turn`). Here it is [`BashFailure::Tool`], so the loop
//!   can journal `tool_error` and hand the model the failure text instead of an ordinary `[exit 127]` result.
//! * The shell is located in one place, [`locate_bash`], in the order `FREEHAND_BASH` → Git for Windows' install
//!   directories → `PATH`, and [`locate_shell`] falls back to `sh` then `bash` exactly like `agent.Agent.run_turn`. When
//!   none is found the spawn fails and the model gets the tool-error form; there is no invented "bash not found"
//!   sentence, because upstream does not have one either.

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use freehand_core::py::py_str;
use freehand_core::text::truncate_middle;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// What one run produced. `killed` means the timeout fired; a cancellation returns
/// [`BashFailure::Cancelled`] instead and no text reaches the model at all.
#[derive(Debug, Clone)]
pub struct BashOutcome {
    /// The model's slice: the body (capped by `max_chars`) plus the `[exit …]` / `[killed …]` tail.
    pub text: String,
    pub rc: i64,
    pub killed: bool,
    /// The body before the tail, counted in characters — upstream's `chars=len(text)` (`agent.truncate_middle`), which is
    /// taken *before* `truncate_middle` and before the tail is appended.
    pub chars: usize,
    /// Wall-clock seconds the command took, untruncated; the journal rounds it to one decimal (`agent.truncate_middle`).
    pub duration_s: f64,
}

/// Why [`run`] produced no outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BashFailure {
    /// The person stopped the run: the output is deliberately not returned.
    Cancelled,
    /// The command could not be prepared or started. Upstream lets the exception escape `tool_bash` and `run_turn`
    /// records `tool_error` with this text (`agent.Agent.tool_bash`) — it is not a normal `[exit …]` result.
    Tool(String),
}

/// What the subprocess gets and how much of its output the model sees: the two config-driven knobs of `tool_bash`
/// (`shell_environment_policy`, `tool_output_max_chars`) plus `FREEHAND_SESSION` (`agent.Agent.tool_bash`, `1555`).
pub struct BashOptions<'a> {
    /// `cfg["shell_environment_policy"]`, passed through unchanged: `None` inherits everything.
    pub env_policy: Option<&'a Value>,
    /// The session directory, exported as `FREEHAND_SESSION` *after* the filter runs (`agent.Agent.tool_bash`).
    pub session: &'a Path,
    /// `cfg["tool_output_max_chars"]`; [`DEFAULT_OUTPUT_MAX_CHARS`] when the config does not say.
    pub max_chars: usize,
}

impl<'a> BashOptions<'a> {
    /// The defaults of a config with neither key set: inherit every variable, 40 000 characters.
    pub fn new(session: &'a Path) -> Self {
        Self {
            env_policy: None,
            session,
            max_chars: DEFAULT_OUTPUT_MAX_CHARS,
        }
    }
}

/// `tool_output_max_chars` defaults to 40000 characters (`agent.Agent.tool_bash`).
pub const DEFAULT_OUTPUT_MAX_CHARS: usize = 40_000;

/// Above this many bytes the output file is read as "first 2 MB + marker + last 2 MB" (`agent.Agent.tool_bash`).
pub const FILE_READ_LIMIT: u64 = 4_000_000;

/// How much of each end of an over-large file is kept.
pub const FILE_READ_HALF: u64 = 2_000_000;

/// `CREATE_NEW_PROCESS_GROUP` from `winbase.h`; upstream passes it via `wincompat.popen_kwargs()`.
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Run `command` with `cwd`, appending everything it prints to `outfile`.
pub async fn run(
    command: &str,
    cwd: &Path,
    outfile: &Path,
    timeout: Duration,
    cancel: CancellationToken,
    options: &BashOptions<'_>,
) -> Result<BashOutcome, BashFailure> {
    let started = Instant::now();
    let out_display = outfile.display().to_string();

    // `agent.Agent.compact_context` — the configured workdir is created before the command runs.
    if let Err(error) = std::fs::create_dir_all(cwd) {
        return Err(setup_failure(format!("cannot create {cwd:?}: {error}")));
    }
    let mut file = match File::create(outfile) {
        Ok(file) => file,
        Err(error) => return Err(setup_failure(format!("cannot write {out_display}: {error}"))),
    };
    // `agent.Agent.out_path` — the header goes through the very descriptor the child will inherit, and is flushed
    // before the spawn so it cannot end up after the child's first output.
    let prefix = format!("$ {command}\n");
    if let Err(error) = file.write_all(prefix.as_bytes()).and_then(|()| file.flush()) {
        return Err(setup_failure(format!("cannot write {out_display}: {error}")));
    }

    let shell = find_shell();
    let mut process = tokio::process::Command::new(&shell);
    // `bash` is a console program: without `CREATE_NO_WINDOW` Windows opens a console window for every command the
    // tool runs, which is the black window that appears over the application while a turn is working.
    //
    // The two flags are set in **one** call: `Command::creation_flags` assigns, it does not OR (`std`'s
    // `self.flags = flags`, which `tokio::process::Command::creation_flags` forwards to). Setting
    // `CREATE_NEW_PROCESS_GROUP` afterwards used to drop `CREATE_NO_WINDOW`, which is why every command flashed a
    // console window again (ledger #152 regressed this way).
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        process.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    process
        .args(["-lc", command])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(match file.try_clone() {
            Ok(clone) => clone,
            Err(error) => return Err(setup_failure(format!("cannot duplicate {out_display}: {error}"))),
        }))
        // `try_clone` is `dup(2)`: both handles share one file offset, so stdout and stderr interleave in the file
        // in the order the child wrote them — exactly what `stderr=STDOUT` does upstream.
        .stderr(Stdio::from(match file.try_clone() {
            Ok(clone) => clone,
            Err(error) => return Err(setup_failure(format!("cannot duplicate {out_display}: {error}"))),
        }))
        // `Popen(env=env)` replaces the environment with what `filter_env` returned (`agent.Agent.compact_context`,
        // `shellenv.filter_env`); `FREEHAND_SESSION` is added *afterwards* so no policy can drop it (`agent.Agent.compact_context`).
        .env_clear()
        .envs(shell_env(options));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // `start_new_session=True` (`agent.Agent.tool_bash`): the child leads its own group, so the kill reaches the tree.
        process.as_std_mut().process_group(0);
    }

    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(error) => return Err(setup_failure(format!("cannot start {}: {error}", shell.display()))),
    };
    let pid = child.id().unwrap_or(0);

    // The cancel arm does not touch `child` (a second `&mut` borrow would not compile inside `select!`); the
    // `wait()` future is dropped when `select!` ends, so reaping after the kill is a fresh borrow.
    let mut timed_out = false;
    let waited = tokio::select! {
        status = child.wait() => Some(status),
        _ = cancel.cancelled() => None,
        _ = tokio::time::sleep(timeout) => {
            timed_out = true;
            None
        }
    };
    let status = match waited {
        Some(result) => result.ok(),
        None => {
            // `agent.Agent.tool_bash`: kill the tree, then `wait()` again to reap the direct child.
            kill_tree(pid);
            // `taskkill /T` walks down from the direct child. If it exited in the window between the timeout and
            // the kill, the pid is already gone and the tree can no longer be walked; terminating the child is the
            // cheap backstop (a no-op or `InvalidInput` when it is gone, which is why the result is dropped).
            let _ = child.start_kill();
            child.wait().await.ok()
        }
    };

    // `agent.Agent.cancel` — a cancel wins over a timeout that happened to fire at the same moment, and the output
    // is never returned. `bash_calls` is incremented by the caller only when this returns `Ok`.
    if cancel.is_cancelled() {
        return Err(BashFailure::Cancelled);
    }
    let killed = timed_out;
    let rc = status.map(version_exit_code).unwrap_or(-1);
    let dur = started.elapsed().as_secs_f64();

    let text = read_text(outfile)
        .map(|text| text.strip_prefix(&prefix).map(str::to_string).unwrap_or(text))
        .unwrap_or_default();
    // `chars=len(text)` (`agent.Agent.tool_bash`) counts the body *before* the character budget and before the tail.
    let chars = text.chars().count();
    let shown = truncate_middle(&text, options.max_chars as i64, Some(&out_display));
    let tail = if killed {
        // `{timeout}` is the whole number of seconds the caller asked for (`int(float(value))`, `agent.Agent.tool_bash`).
        format!("[killed after {}s timeout]", timeout.as_secs())
    } else {
        match shell_startup_failure(rc) {
            Some(hint) => format!("[exit {rc}, {dur:.1}s] {hint}"),
            None => format!("[exit {rc}, {dur:.1}s]"),
        }
    };
    let mut text = String::new();
    if !shown.trim().is_empty() {
        text.push_str(shown.trim_end_matches('\n'));
        text.push('\n');
    }
    text.push_str(&tail);
    // IT-10（docs/18 L-110）：模型可见的 bash 结果脱敏当前进程的密钥类环境变量值。
    let text = redact_env_secrets(&text);
    Ok(BashOutcome {
        text,
        rc,
        killed,
        chars,
        duration_s: dur,
    })
}

/// Read `outfile` back for the model: the byte-level cut at 4 MB, then the character-level truncation.
///
/// This is the read side on its own; [`run`] also strips the `$ command` header, which it alone knows. The
/// returned text keeps whatever the file holds, header included. An unreadable file yields an empty string: the
/// signature has no error channel, and callers that need one read with [`read_text`] themselves.
pub fn read_output(outfile: &Path, limit_chars: usize) -> String {
    let text = read_text(outfile).unwrap_or_default();
    truncate_middle(&text, limit_chars as i64, Some(&outfile.display().to_string()))
}

/// Kill a process tree. On Windows this is `taskkill /F /T`; the platform split lives here so callers do not care.
///
/// A pid that is already gone is not an error: upstream ignores `ProcessLookupError`/`PermissionError`
/// (`agent.Agent.tool_bash`/`1520`), and `taskkill` reports both through a non-zero status we simply drop.
///
/// `taskkill /T` walks the descendant tree from the given pid, which is what makes a timeout reach `sleep`/`make`/
/// `npm` grandchildren instead of leaving an orphan holding a port. It cannot walk a tree whose root already
/// exited, so the caller keeps the direct child alive until this returns and then terminates it as a backstop.
/// `taskkill` is a console program, so it goes through `freehand_core::win::command` — otherwise every killed
/// command flashes a black window over the application (ledger #152).
pub fn kill_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        let mut killer = freehand_core::win::command("taskkill");
        let _ = killer
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        // The child leads its group (pid == pgid), so the negative pid is the whole tree. The return value is
        // deliberately ignored: ESRCH/EPERM mean "already gone".
        // SAFETY: `kill` is called with a plain signal number and pid; no pointers or Rust memory are involved,
        // and a failure only means the process group already went away.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = pid;
    }
}

/// The two-level read, without the model budget: `agent.Agent.tool_bash`, byte for byte.
fn read_text(outfile: &Path) -> std::io::Result<String> {
    let mut file = File::open(outfile)?;
    let size = file.metadata()?.len();
    let mut raw = Vec::new();
    if size <= FILE_READ_LIMIT {
        file.read_to_end(&mut raw)?;
    } else {
        let mut head = vec![0u8; FILE_READ_HALF as usize];
        file.read_exact(&mut head)?;
        raw.extend_from_slice(&head);
        raw.extend_from_slice(
            format!(
                "\n…[{} bytes omitted here; full output: {}]…\n",
                size - FILE_READ_LIMIT,
                outfile.display()
            )
            .as_bytes(),
        );
        file.seek(SeekFrom::Start(size - FILE_READ_HALF))?;
        file.read_to_end(&mut raw)?;
    }
    // Python decodes with `errors="replace"`, so a cut through a multi-byte character becomes U+FFFD rather than
    // making the whole result unreadable.
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

/// The exit code the way `subprocess` reports it: a signal is negative, a plain exit is the code itself.
fn version_exit_code(status: ExitStatus) -> i64 {
    if let Some(code) = status.code() {
        return code as i64;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        -(status.signal().unwrap_or(9) as i64)
    }
    #[cfg(not(unix))]
    {
        -1
    }
}

/// A note appended to the tool result when the shell died before running the command because this session is
/// elevated (2026-12-17 review 4.6): MSYS2's bash exits with `STATUS_DLL_INIT_FAILED` (0xC0000142) or
/// `STATUS_ACCESS_DENIED` (0xC0000022) while creating `BaseNamedObjects\msys-2.0…` in an administrator session.
/// Without it the model sees only a large negative exit status and reads it as the command's own result.
fn shell_startup_failure(rc: i64) -> Option<&'static str> {
    if cfg!(windows) && matches!(rc, -1073741502 | -1073741790) {
        Some(concat!(
            "(the shell did not start: Git Bash/MSYS2 exits with this status in an elevated (administrator) session; ",
            "run FreeHand as a normal user, or point FREEHAND_BASH at another bash)"
        ))
    } else {
        None
    }
}

/// A command that never started is an exception upstream, not a result: `run_turn` catches it and journals
/// `tool_error` with `f"{name}: the tool call failed (...)"` (`agent.Agent.run_turn`).
fn setup_failure(message: String) -> BashFailure {
    BashFailure::Tool(format!("bash: the tool call failed ({message})"))
}

/// `DEFAULT_ENV_EXCLUDES` of `shellenv.DEFAULT_ENV_EXCLUDES`: dropped by default (IT-10, `docs/18` L-108); only an explicit `ignore_default_excludes: true` keeps them.
const DEFAULT_ENV_EXCLUDES: &[&str] = &["*KEY*", "*SECRET*", "*TOKEN*"];

/// The environment the child gets: `filter_env` output plus `FREEHAND_SESSION` (`agent.Agent.compact_context`).
/// IT-10（2026-12-24，docs/18 L-110）：把当前进程名称匹配 DEFAULT_ENV_EXCLUDES 且长度 >= 8 的变量值从
/// 模型可见输出中替换为 `[redacted]`，防止命令打印环境/日志时把本机 API key、token 留给模型与 transcript。
fn redact_env_secrets(text: &str) -> String {
    // `vars_os`, not `vars`: a non-UTF-8 variable anywhere in the environment made the old `std::env::vars()`
    // iterator panic, aborting every bash tool call on such a machine. Lossy conversion never panics.
    redact_secrets_from_vars(std::env::vars_os(), text)
}

/// The secret list of [`redact_env_secrets`] over an explicit environment (so tests need not mutate the process's).
///
/// Keeps values of at least [`MIN_SECRET_CHARS`] chars whose name matches [`DEFAULT_ENV_EXCLUDES`], longest first so
/// a short secret that is a prefix of a longer one never cuts the longer replacement short.
fn redact_secrets_from_vars<I>(vars: I, text: &str) -> String
where
    I: IntoIterator<Item = (OsString, OsString)>,
{
    let mut secrets: Vec<String> = vars
        .into_iter()
        .filter(|(key, _)| {
            let key = key.to_string_lossy().to_ascii_uppercase();
            DEFAULT_ENV_EXCLUDES.iter().any(|pattern| glob_match(pattern, &key))
        })
        .map(|(_, value)| value.to_string_lossy().into_owned())
        .filter(|value| value.chars().count() >= MIN_SECRET_CHARS)
        .collect();
    secrets.sort_by_key(|value| std::cmp::Reverse(value.chars().count()));
    secrets.dedup();
    redact_secrets_with(text, &secrets)
}

/// Secrets shorter than this are not redacted: they would match ordinary text everywhere.
const MIN_SECRET_CHARS: usize = 8;

fn redact_secrets_with(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        if secret.chars().count() >= MIN_SECRET_CHARS {
            out = out.replace(secret.as_str(), "[redacted]");
        }
    }
    out
}

fn shell_env(options: &BashOptions<'_>) -> Vec<(OsString, OsString)> {
    let mut env = filter_env(std::env::vars_os().collect(), options.env_policy);
    // B-1（2026-12-24）：门的内部变量与真实 shell 路径绝不进入模型子进程环境（否则
    // FREEHAND_EXTRAS_YOLO=1 或 $FREEHAND_REAL_BASH 可被命令自设/展开绕过门）。
    // `locate_bash` 在父进程读自己的环境，不依赖这里。
    env.retain(|(name, _)| {
        !matches!(
            name.to_str(),
            Some("FREEHAND_BASH" | "FREEHAND_REAL_BASH" | "FREEHAND_EXTRAS_YOLO")
        )
    });
    env.push((
        OsString::from("FREEHAND_SESSION"),
        options.session.as_os_str().to_os_string(),
    ));
    env
}

/// `filter_env` (`shellenv.filter_env`): `inherit` (all/core/none), `ignore_default_excludes`, `exclude`,
/// `include_only`, then `set`. No policy — or an empty one — still drops the default secret-name excludes (IT-10,
/// `docs/18` L-108); every other inherited variable is kept, which is the default that lets
/// existing workflows run (`shellenv.filter_env`, except for the documented secret-name excludes). This is not a sandbox.
/// 剔除默认密钥类环境变量（IT-10，`docs/18` L-108）。
fn drop_default_excludes(env: Vec<(OsString, OsString)>) -> Vec<(OsString, OsString)> {
    let patterns: Vec<String> = DEFAULT_ENV_EXCLUDES.iter().map(|pattern| pattern.to_string()).collect();
    env.into_iter()
        .filter(|(key, _)| {
            let key = key.to_string_lossy().to_uppercase();
            !patterns.iter().any(|pattern| glob_match(pattern, &key))
        })
        .collect()
}

fn filter_env(env: Vec<(OsString, OsString)>, policy: Option<&Value>) -> Vec<(OsString, OsString)> {
    let Some(policy) = policy.and_then(Value::as_object).filter(|map| !map.is_empty()) else {
        // IT-10（docs/18 L-108）：默认也剔除 *KEY*/*SECRET*/*TOKEN*；上游默认继承全部。
        return drop_default_excludes(env);
    };

    let inherit = policy
        .get("inherit")
        .and_then(Value::as_str)
        .unwrap_or("all")
        .to_ascii_lowercase();
    let mut out: Vec<(OsString, OsString)> = match inherit.as_str() {
        "none" => Vec::new(),
        // `CORE_ENV` (+ `WINDOWS_CORE_ENV` on Windows, without case there): `shellenv.filter_env`, 0.2.0.
        "core" => env
            .into_iter()
            .filter(|(key, _)| freehand_core::shellenv::is_core_env(&key.to_string_lossy()))
            .collect(),
        _ => env,
    };

    // IT-10（docs/18 L-108）：默认剔除密钥类环境变量；只有显式 `ignore_default_excludes: true` 才保留它们。
    let mut excludes: Vec<String> = if policy.get("ignore_default_excludes") == Some(&Value::Bool(true)) {
        Vec::new()
    } else {
        DEFAULT_ENV_EXCLUDES.iter().map(|pattern| pattern.to_string()).collect()
    };
    if let Some(list) = policy.get("exclude").and_then(Value::as_array) {
        excludes.extend(list.iter().filter_map(Value::as_str).map(str::to_string));
    }
    if !excludes.is_empty() {
        let patterns: Vec<String> = excludes.iter().map(|pattern| pattern.to_uppercase()).collect();
        out.retain(|(key, _)| {
            let key = key.to_string_lossy().to_uppercase();
            !patterns.iter().any(|pattern| glob_match(pattern, &key))
        });
    }

    if let Some(list) = policy.get("include_only").and_then(Value::as_array) {
        let only: Vec<String> = list.iter().filter_map(Value::as_str).map(str::to_uppercase).collect();
        if !only.is_empty() {
            out.retain(|(key, _)| {
                let key = key.to_string_lossy().to_uppercase();
                only.iter().any(|pattern| glob_match(pattern, &key))
            });
        }
    }

    // `for k, v in (env_policy.get("set") or {}).items(): if isinstance(k, str) and v is not None:
    // out[k] = str(v)` (`shellenv.filter_env`). Two consequences the previous version missed: a boolean is a value
    // (`str(True)` is `"True"`, not "drop it"), a float keeps Python's `repr` (`1.0`, not `1`), and assigning an
    // existing key replaces it instead of adding a duplicate entry to the child's environment block.
    if let Some(extra) = policy.get("set").and_then(Value::as_object) {
        for (key, value) in extra {
            if value.is_null() {
                continue;
            }
            out.retain(|(existing, _)| existing.to_str() != Some(key.as_str()));
            out.push((OsString::from(key), OsString::from(py_str(value))));
        }
    }
    out
}

#[allow(dead_code)] // `str()` of a JSON number, kept for the env-policy renderer's completeness
fn py_number(number: &serde_json::Number) -> String {
    if let Some(integer) = number.as_i64() {
        return integer.to_string();
    }
    if let Some(integer) = number.as_u64() {
        return integer.to_string();
    }
    py_float(number.as_f64().unwrap_or(0.0))
}

/// Python's `repr(float)`: the shortest round-tripping form, which keeps a decimal point for whole values.
///
/// Rust's `{:?}` is the same shortest form, but spells exponents without Python's sign and two-digit padding
/// (`1e-5` vs `1e-05`, `1e20` vs `1e+20`), so the exponent is re-spelled here.
#[allow(dead_code)]
fn py_float(float: f64) -> String {
    if float.is_nan() {
        return "nan".to_string();
    }
    if float.is_infinite() {
        return if float > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    let text = format!("{float:?}");
    match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => {
            let exponent: i32 = exponent.parse().unwrap_or(0);
            let sign = if exponent < 0 { '-' } else { '+' };
            format!("{mantissa}e{sign}{:02}", exponent.abs())
        }
        None => text,
    }
}

/// `fnmatch.fnmatchcase`, including `[seq]` character classes.
///
/// The matcher is a two-pointer walk with one saved `*` backtrack point, which is what makes it linear apart from
/// that point. Every element is one character wide, so a class consumes exactly one input character and the
/// backtracking stays correct. `fnmatch`'s classes are the parts that are easy to get subtly wrong, so the shapes
/// below are the ones CPython recognises (`fnmatch.translate`):
///
/// * `[abc]` — any one of the listed characters;
/// * `[!abc]` — any character not listed;
/// * `[a-z]` — an inclusive range; `-` elsewhere in the class is a literal (`[a-]`);
/// * `]` as the first class character is a literal (`[]]` matches `]`);
/// * a `[` that never forms a closed class (`[`, `[]`, `[!]`) is a literal `[` followed by its characters.
fn glob_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if let Some(next) = element_match(&pattern, p, text[t]) {
            p = next;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

/// One pattern element against one text character: `Some(next_p)` when it matches, `None` when it does not.
fn element_match(pattern: &[char], p: usize, ch: char) -> Option<usize> {
    let element = *pattern.get(p)?;
    if element == '?' {
        return Some(p + 1);
    }
    if element == '[' {
        if let Some((matched, next)) = class_match(pattern, p, ch) {
            return matched.then_some(next);
        }
        // Not a class at all: the `[` is a literal character and the rest is matched as itself.
        return (ch == '[').then_some(p + 1);
    }
    (element == ch).then_some(p + 1)
}

/// `[seq]` / `[!seq]` starting at `start`. `None` means "this is not a class", not "no match".
fn class_match(pattern: &[char], start: usize, ch: char) -> Option<(bool, usize)> {
    let mut i = start + 1;
    let negated = pattern.get(i) == Some(&'!');
    if negated {
        i += 1;
    }
    // `]` in the first position is a member of the class, so the closing bracket is the next one.
    let mut j = if pattern.get(i) == Some(&']') { i + 1 } else { i };
    while j < pattern.len() && pattern[j] != ']' {
        j += 1;
    }
    if j >= pattern.len() {
        return None;
    }

    let mut matched = false;
    let mut k = i;
    while k < j {
        if k + 2 < j && pattern[k + 1] == '-' {
            // Inclusive range. A reversed range (`[z-a]`) matches nothing here; CPython drops such chunks, so the
            // class keeps only its literal members — different only for patterns that are already malformed.
            if pattern[k] <= ch && ch <= pattern[k + 2] {
                matched = true;
            }
            k += 3;
        } else {
            if pattern[k] == ch {
                matched = true;
            }
            k += 1;
        }
    }
    Some((matched != negated, j + 1))
}

/// `find_bash() or shutil.which("sh") or "bash"` (`agent.Agent.out_path`).
fn find_shell() -> PathBuf {
    locate_shell(|name| std::env::var_os(name), |path| path.is_file())
}

/// [`find_shell`] with the environment and the filesystem injected, so the whole lookup order is testable without
/// touching the real process environment or planting files in `C:\Program Files`.
///
/// The fallback is the literal `bash`, never an invented error: upstream has no "bash not found" message, and the
/// spawn failure becomes `bash: the tool call failed (...)` through [`setup_failure`] just as a Python
/// `FileNotFoundError` would.
pub fn locate_shell<G, F>(getenv: G, is_file: F) -> PathBuf
where
    G: Fn(&str) -> Option<OsString>,
    F: Fn(&Path) -> bool,
{
    locate_bash(&getenv, &is_file)
        .or_else(|| which_in(&getenv, "sh", &is_file))
        .unwrap_or_else(|| PathBuf::from("bash"))
}

/// `wincompat.find_bash()`: a real bash, because `bash -lc` is part of what the model is told it gets.
///
/// Order: `FREEHAND_BASH` (an explicit override, checked to be a file so a stale value does not shadow a working
/// install), Git for Windows' install directories, then `PATH`. Upstream has no override variable and asks `PATH`
/// first; the override is the only way to point this port at a deliberate shell, and the Git directories stay
/// ahead of `PATH` so a system `bash.exe` (WSL's, or a stray one) cannot silently change what `-lc` means.
pub fn locate_bash<G, F>(getenv: &G, is_file: &F) -> Option<PathBuf>
where
    G: Fn(&str) -> Option<OsString>,
    F: Fn(&Path) -> bool,
{
    if let Some(value) = getenv(BASH_ENV).filter(|value| !value.is_empty()) {
        // A `FREEHAND_BASH` written as a verbatim path (`\\?\C:\…`) is a path, not a different program.
        let candidate = freehand_core::paths::strip_verbatim_path(Path::new(&value));
        if is_file(&candidate) {
            return Some(candidate);
        }
    }
    for candidate in git_bash_candidates(getenv) {
        if is_file(&candidate) {
            return Some(candidate);
        }
    }
    which_in(getenv, "bash", is_file)
}

/// `FREEHAND_BASH`: the environment variable that names the shell explicitly.
pub const BASH_ENV: &str = "FREEHAND_BASH";

/// Where Git for Windows installs bash when it is not on `PATH` (`wincompat._BASH_CANDIDATES`, plus the per-user
/// install location).
fn git_bash_candidates<G>(getenv: &G) -> Vec<PathBuf>
where
    G: Fn(&str) -> Option<OsString>,
{
    let mut candidates: Vec<PathBuf> = [
        r"C:\Program Files\Git\bin\bash.exe",
        r"C:\Program Files\Git\usr\bin\bash.exe",
        r"C:\Program Files (x86)\Git\bin\bash.exe",
        r"C:\Program Files (x86)\Git\usr\bin\bash.exe",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(local) = getenv("LOCALAPPDATA").filter(|value| !value.is_empty()) {
        let local = PathBuf::from(local);
        candidates.push(local.join(r"Programs\Git\bin\bash.exe"));
        candidates.push(local.join(r"Programs\Git\usr\bin\bash.exe"));
    }
    candidates
}

/// A minimal `shutil.which`: search `PATH`, trying `PATHEXT` on Windows.
///
/// No cwd lookup, unlike `shutil.which`; the workdir is passed to the child explicitly and a relative program name
/// must not become "whatever file happens to be beside the session".
fn which_in<G, F>(getenv: &G, name: &str, is_file: &F) -> Option<PathBuf>
where
    G: Fn(&str) -> Option<OsString>,
    F: Fn(&Path) -> bool,
{
    let path = getenv("PATH")?;
    let names: Vec<String> = if cfg!(windows) && Path::new(name).extension().is_none() {
        ["exe", "cmd", "bat", "com"]
            .iter()
            .map(|ext| format!("{name}.{ext}"))
            .collect()
    } else {
        vec![name.to_string()]
    };
    for dir in std::env::split_paths(&path) {
        for candidate in &names {
            let full = dir.join(candidate);
            if is_file(&full) {
                return Some(full);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn msys_startup_failure_statuses_get_a_diagnostic() {
        if cfg!(windows) {
            assert!(shell_startup_failure(-1073741502).is_some(), "0xC0000142");
            assert!(shell_startup_failure(-1073741790).is_some(), "0xC0000022");
        }
        assert!(shell_startup_failure(0).is_none());
        assert!(shell_startup_failure(7).is_none());
    }

    fn vars() -> Vec<(OsString, OsString)> {
        vec![
            (OsString::from("PATH"), OsString::from("/bin")),
            (OsString::from("API_KEY"), OsString::from("secret")),
            (OsString::from("PLAIN"), OsString::from("value")),
            (OsString::from("CORE"), OsString::from("keep")),
        ]
    }

    fn env_of(policy: Value) -> Vec<(String, String)> {
        filter_env(vars(), Some(&policy))
            .into_iter()
            .map(|(key, value)| (key.to_string_lossy().into_owned(), value.to_string_lossy().into_owned()))
            .collect()
    }

    fn get<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
        env.iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    fn count(env: &[(String, String)], key: &str) -> usize {
        env.iter().filter(|(name, _)| name == key).count()
    }

    // 1. `set` uses Python's `str(v)`: booleans become "True"/"False" and a float keeps its decimal point.
    #[test]
    fn set_values_use_python_str() {
        let env = env_of(json!({"set": {
            "A": true, "B": false, "C": 1.0, "D": 1, "E": "text", "F": null,
        }}));
        assert_eq!(get(&env, "A"), Some("True"));
        assert_eq!(get(&env, "B"), Some("False"));
        assert_eq!(get(&env, "C"), Some("1.0"));
        assert_eq!(get(&env, "D"), Some("1"));
        assert_eq!(get(&env, "E"), Some("text"));
        // `v is not None` upstream: a null value is skipped, not written as "None".
        assert_eq!(get(&env, "F"), None);
    }

    // 2. `out[k] = str(v)` replaces an inherited entry instead of appending a duplicate to the environment block.
    #[test]
    fn set_replaces_an_inherited_variable() {
        let env = env_of(json!({"set": {"PATH": "/custom/bin"}}));
        assert_eq!(count(&env, "PATH"), 1, "one PATH entry: {env:?}");
        assert_eq!(get(&env, "PATH"), Some("/custom/bin"));
        assert_eq!(get(&env, "PLAIN"), Some("value"));
    }

    // 3. `[seq]`, `[!seq]` and ranges behave like `fnmatch.fnmatchcase` (baseline checked against CPython).
    #[test]
    fn fnmatch_character_classes() {
        for (text, pattern, expected) in [
            ("a", "[abc]", true),
            ("d", "[abc]", false),
            ("b", "[!abc]", false),
            ("d", "[!abc]", true),
            ("c", "[a-c]", true),
            ("B", "[a-c]", false),
            ("ab", "a[bc]", true),
            ("ac", "a[bc]", true),
            ("ab", "*[bc]", true),
            ("abc", "[abc]*", true),
        ] {
            assert_eq!(glob_match(pattern, text), expected, "{text:?} vs {pattern:?}");
        }
    }

    // 4. The class edges CPython spells out: `]` first is a literal, `[!]`/`[]`/`[a` are not classes,
    //    and a trailing `-` is a literal.
    #[test]
    fn fnmatch_class_edges() {
        assert!(glob_match("[]]", "]"));
        assert!(!glob_match("[]", "["));
        assert!(glob_match("[]", "[]"));
        assert!(!glob_match("[!]", "x"));
        assert!(glob_match("[!]", "[!]"));
        assert!(!glob_match("[a", "a"));
        assert!(glob_match("[a-]", "a"));
        assert!(glob_match("[a-]", "-"));
        assert!(!glob_match("[!]", "]"));
    }

    // 5. The default excludes still work through the class-aware matcher (`*KEY*`).
    #[test]
    fn default_excludes_still_drop_secret_names() {
        let env = env_of(json!({"ignore_default_excludes": false}));
        assert_eq!(get(&env, "API_KEY"), None);
        assert_eq!(get(&env, "PLAIN"), Some("value"));
    }

    // 6. `py_str` on a container uses Python's `repr` for the elements.
    #[test]
    fn python_str_renders_containers_like_repr() {
        assert_eq!(py_str(&json!([1, "a", true])), "[1, 'a', True]");
        assert_eq!(py_str(&json!({"a": 1})), "{'a': 1}");
        assert_eq!(py_str(&json!(1e20)), "1e+20");
        assert_eq!(py_str(&json!(1e-5)), "1e-05");
    }

    #[test]
    fn default_policy_drops_secret_names_and_keeps_other_variables() {
        let env: Vec<(String, String)> = filter_env(vars(), None)
            .into_iter()
            .map(|(key, value)| (key.to_string_lossy().into_owned(), value.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(get(&env, "API_KEY"), None, "IT-10: *KEY* is dropped by default");
        assert_eq!(get(&env, "PLAIN"), Some("value"));
        assert_eq!(get(&env, "PATH"), Some("/bin"));
    }

    #[test]
    fn ignore_default_excludes_true_keeps_secret_names() {
        let env = env_of(json!({"ignore_default_excludes": true}));
        assert_eq!(
            get(&env, "API_KEY"),
            Some("secret"),
            "explicit opt-out keeps the legacy inheritance"
        );
        assert_eq!(get(&env, "PLAIN"), Some("value"));
    }

    #[test]
    fn tool_output_redacts_secret_environment_values() {
        let out = redact_secrets_with("token is sk-abcdef123456 ok", &["sk-abcdef123456".to_string()]);
        assert_eq!(out, "token is [redacted] ok");
        assert_eq!(redact_secrets_with("keep short x", &["x".to_string()]), "keep short x");
    }

    /// An `OsString` that is not valid Unicode on either platform, without touching the process environment.
    fn odd_os_string() -> OsString {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt as _;
            OsString::from_vec(vec![0x62, 0x61, 0x64, 0xff, 0xfe, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46])
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt as _;
            // An unpaired surrogate is not valid UTF-16.
            OsString::from_wide(&[0x62, 0x61, 0x64, 0xD800, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48])
        }
    }

    #[test]
    fn redaction_copies_non_utf8_environment_values_without_panicking() {
        let vars = vec![
            (odd_os_string(), OsString::from("some value that is long")),
            (OsString::from("ODD_SECRET"), odd_os_string()),
            (OsString::from("SHORT_API_KEY"), OsString::from("sk-1234")),
            (OsString::from("LONG_API_KEY"), OsString::from("sk-1234567890")),
            (OsString::from("PLAIN_TOKEN"), OsString::from("tok-abcdefgh")),
        ];
        let out = redact_secrets_from_vars(vars, "x sk-1234567890 y sk-1234 z tok-abcdefgh");
        assert_eq!(out, "x [redacted] y sk-1234 z [redacted]", "values under 8 chars stay");
    }

    #[test]
    fn redaction_replaces_the_longest_secret_first() {
        let vars = vec![
            (OsString::from("A_SECRET"), OsString::from("shortsecret")),
            (OsString::from("B_SECRET"), OsString::from("shortsecret-longtail")),
        ];
        let out = redact_secrets_from_vars(vars, "v=shortsecret-longtail w=shortsecret");
        assert_eq!(out, "v=[redacted] w=[redacted]");
    }
}

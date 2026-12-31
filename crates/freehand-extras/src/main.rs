//! `freehand-rs`: optional productization layer around the upstream-compatible `freehand` CLI.
//!
//! Everything here is opt-in and outside the equivalence core: with no `$FREEHAND_HOME/extras.json` the wrapper
//! forwards every argument to `freehand` unchanged. It adds:
//!   * `--setup`   key/provider wizard (writes `extras.json`; saves keys through `freehand login --key-env`)
//!   * approval    dangerous `bash` commands refused when enabled (via the `FREEHAND_BASH` hook); `--yolo` overrides
//!   * routing     a priority pool with cooldown, daily budget and success-rate demotion, passed as plain flags
//!   * `--doctor` / `--routes` / `--report`   local, no-network diagnostics
//!   * `--serve [PORT]`   local read-only status page on 127.0.0.1 (default 8787)
//!
//! The core binary's command surface, protocol and file formats are untouched (`docs/18` L-70).

mod gate;
mod report;
mod serve;
mod setup;

use freehand_routing::config::{self, Extras, Route, RouterState};
use freehand_routing::router;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Run,
    Setup,
    Doctor,
    Report,
    Routes,
    Serve,
    ClearTrace,
    Help,
    Version,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Invocation {
    mode: Option<Mode>,
    passthrough: Vec<String>,
    route: Option<String>,
    serve_port: Option<u16>,
    yolo: bool,
}

fn set_mode(inv: &mut Invocation, mode: Mode) -> Result<(), String> {
    if inv.mode.is_some_and(|existing| existing != mode) {
        return Err(
            "choose one of --setup, --doctor, --report, --routes, --serve, --clear-trace, --help, --version"
                .to_string(),
        );
    }
    inv.mode = Some(mode);
    Ok(())
}

/// Split wrapper flags from the `freehand` arguments; everything unknown is passed through untouched.
fn parse_args(args: &[String]) -> Result<Invocation, String> {
    let mut inv = Invocation::default();
    let mut index = 0;
    // Mode switches are only wrapper switches before the first pass-through argument: `freehand-rs web --serve`
    // is the core CLI's hidden daemon mode and `freehand-rs web --help` belongs to the core CLI.
    let mut passthrough_started = false;
    while index < args.len() {
        let arg = &args[index];
        index += 1;
        match arg.as_str() {
            "--setup" if !passthrough_started => set_mode(&mut inv, Mode::Setup)?,
            "--doctor" if !passthrough_started => set_mode(&mut inv, Mode::Doctor)?,
            "--report" if !passthrough_started => set_mode(&mut inv, Mode::Report)?,
            "--routes" if !passthrough_started => set_mode(&mut inv, Mode::Routes)?,
            "--clear-trace" if !passthrough_started => set_mode(&mut inv, Mode::ClearTrace)?,
            "--serve" if !passthrough_started => {
                set_mode(&mut inv, Mode::Serve)?;
                if let Some(value) = args.get(index) {
                    if value.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
                        // Anything that starts like a port must parse as one (X F18): `--serve 12abc` used to be
                        // passed through silently as a positional argument.
                        inv.serve_port = Some(
                            value
                                .parse::<u16>()
                                .map_err(|_| format!("--serve port must be 0-65535, got {value}"))?,
                        );
                        index += 1;
                    }
                }
            }
            other if other.starts_with("--serve=") && !passthrough_started => {
                set_mode(&mut inv, Mode::Serve)?;
                let value = &other["--serve=".len()..];
                inv.serve_port = Some(
                    value
                        .parse::<u16>()
                        .map_err(|_| format!("--serve port must be 0-65535, got {value}"))?,
                );
            }
            "--help" | "-h" if !passthrough_started => set_mode(&mut inv, Mode::Help)?,
            "--version" | "-V" if !passthrough_started => set_mode(&mut inv, Mode::Version)?,
            other if CORE_VALUE_OPTIONS.contains(&other) => {
                // A core option's value belongs to the core even when it looks like a wrapper flag:
                // `-p "--yolo"` is a task, not the wrapper's yolo switch.
                passthrough_started = true;
                inv.passthrough.push(other.to_string());
                if let Some(value) = args.get(index).filter(|value| value.as_str() != "--") {
                    inv.passthrough.push(value.clone());
                    index += 1;
                }
            }
            "--yolo" => inv.yolo = true,
            "--route" => {
                let Some(name) = args.get(index) else {
                    return Err("--route needs a route name (see --routes)".to_string());
                };
                if name.starts_with('-') {
                    // Do not swallow the next option as a route name (X F18).
                    return Err(format!("--route needs a route name, got the option {name}"));
                }
                inv.route = Some(name.clone());
                index += 1;
            }
            other if other.starts_with("--route=") => inv.route = Some(other["--route=".len()..].to_string()),
            "--" => {
                inv.passthrough.extend(args[index..].iter().cloned());
                break;
            }
            other => {
                passthrough_started = true;
                inv.passthrough.push(other.to_string());
            }
        }
    }
    Ok(inv)
}

fn here() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

/// An explicit core executable (`FREEHAND_BIN`): tests and side-by-side comparisons can still spawn a separate
/// `freehand`; without it the core CLI runs in-process (`freehand_cli::main_entry_with`), which is the unified
/// runtime the installer ships — there is no separate `freehand.exe` beside `freehand-rs.exe` any more.
fn freehand_override() -> Option<PathBuf> {
    let explicit = std::env::var_os("FREEHAND_BIN")?;
    core_override_target(Path::new(&explicit), std::env::current_exe().ok().as_deref())
}

/// The explicit core executable `FREEHAND_BIN` names, unless it is this very `freehand-rs.exe`.
fn core_override_target(path: &Path, current: Option<&Path>) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    // The desktop shell and tests point FREEHAND_BIN at freehand-rs.exe itself, and the runtime child inherits
    // that variable. Spawning it as the core executable would make freehand-rs relaunch `freehand-rs <same args>`
    // forever (a fork bomb: `freehand-rs web --background` re-spawning `freehand-rs web --background`). An
    // override that resolves to this very executable means the embedded core, never another process.
    let is_self = match (path.canonicalize(), current.and_then(|me| me.canonicalize().ok())) {
        (Ok(target), Some(me)) => target == me,
        _ => false,
    };
    (!is_self).then(|| path.to_path_buf())
}

/// Environment marker set on a subtask child (`freehand-agent::subtask`): the child already inherits the parent's
/// failover environment and must not pick the routing pool a second time. A cooling-down pool would stop the
/// child from starting, and a pool route would override the connection flags the parent passed.
pub const SUBTASK_CHILD_ENV: &str = "FREEHAND_SUBTASK_CHILD";

/// Whether this invocation runs a task (interactive, `-p`, or a bare opener) and therefore uses the routing pool.
///
/// A core subcommand (`web`, `sessions`, `login`, `models`, ...) is passed through untouched — also when a global
/// option comes before it (`freehand-rs --json sessions`): a cooling-down pool must not stop the web server or a
/// credential command, and `web` does not accept `--provider` flags. A subtask child is never routed again.
fn runs_task_with(passthrough: &[String], subtask_child: bool) -> bool {
    !subtask_child && freehand_cli::is_task_invocation(passthrough)
}

/// Core options whose next word is a value, never another option. This mirrors `freehand_cli`'s `VALUE_OPTIONS`
/// (plus the hidden `--harbor-root`): the wrapper must never claim a value that belongs to the core.
const CORE_VALUE_OPTIONS: &[&str] = &[
    "-p",
    "--print",
    "--model",
    "--effort",
    "--provider",
    "--api-base",
    "--api-key-env",
    "--harbor-root",
];

/// The four flags that already choose an endpoint on the command line ("explicit --provider/--api-base/
/// --api-key-env/--model flags do not use the pool", docs/26 section 10). When any of them is present the routing
/// pool must not be consulted at all: no pick, no route flags merged in, no failover env, and no outcome recorded
/// against a route that was not used. Values of other value-taking options (`-p "--provider"`) are skipped so a
/// task text that looks like a flag does not count.
fn explicit_route_flags(passthrough: &[String]) -> bool {
    const ROUTE_FLAGS: &[&str] = &["--provider", "--api-base", "--api-key-env", "--model"];
    let mut index = 0;
    while index < passthrough.len() {
        let arg = passthrough[index].as_str();
        if arg == "--" {
            return false;
        }
        if ROUTE_FLAGS
            .iter()
            .any(|flag| arg == *flag || arg.starts_with(&format!("{flag}=")))
        {
            return true;
        }
        index += if CORE_VALUE_OPTIONS.contains(&arg) { 2 } else { 1 };
    }
    false
}

/// What the routing pool contributes to one invocation.
#[derive(Debug, Clone, PartialEq)]
enum PoolRoute {
    /// The pool is not consulted at all: a core subcommand, a subtask child, or explicit endpoint flags.
    NotUsed,
    /// The pool is consulted and this route was selected.
    Route(Route),
    /// A run task needed the pool, routes exist, and none is available right now (cooling or out of budget).
    Exhausted,
}

/// Decide which routing-pool route (if any) this invocation uses. Pure, so the explicit-flag and subcommand
/// bypasses can be tested without spawning the embedded CLI.
fn pool_route_for(
    extras: &Extras,
    state: &RouterState,
    inv: &Invocation,
    subtask_child: bool,
    now: u64,
) -> Result<PoolRoute, String> {
    if !runs_task_with(&inv.passthrough, subtask_child) || explicit_route_flags(&inv.passthrough) {
        return Ok(PoolRoute::NotUsed);
    }
    match router::pick(extras, state, inv.route.as_deref(), now)? {
        Some(route) => Ok(PoolRoute::Route(route)),
        None if extras.routes.is_empty() => Ok(PoolRoute::NotUsed),
        None => Ok(PoolRoute::Exhausted),
    }
}
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Save a key by driving the core's own `freehand login <service> --key-env <env>` over a pipe: `auth.json` keeps
/// its upstream layout and permissions, and nothing here re-implements credential storage.
fn save_key(freehand: &Path, service: &str, env_name: &str, key: &str) -> Result<(), String> {
    let mut child = Command::new(freehand)
        .args(["login", service, "--key-env", env_name])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .map_err(|error| format!("could not start {}: {error}", freehand.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        writeln!(stdin, "{key}").map_err(|error| format!("could not pass the key to freehand: {error}"))?;
    }
    let status = child
        .wait()
        .map_err(|error| format!("freehand login failed: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("freehand login exited with {status}; the key was not saved"))
    }
}

/// Total bytes of the files under `dir` (for the `--clear-trace` receipt).
fn dir_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                total += meta.len();
            }
        }
    }
    total
}

/// Remove every trace directory under `root` (`freehand-rs --clear-trace`); returns `(directories, bytes freed)`.
fn clear_trace_dirs(root: &Path) -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return (0, 0);
    };
    let mut count = 0usize;
    let mut freed = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let bytes = dir_bytes(&path);
        if std::fs::remove_dir_all(&path).is_ok() {
            count += 1;
            freed += bytes;
        }
    }
    (count, freed)
}

fn help(out: &mut dyn Write) {
    let _ = writeln!(
        out,
        "freehand-rs {} — FreeHand-rs 统一运行时（内嵌 freehand 核心；核心命令、协议、文件格式保持不变）\n\
         \n\
         用法：freehand-rs [包装层开关] [freehand 核心参数...]\n\
         \n\
         可选层开关：\n\
         \x20 --setup          交互式向导：选提供商、填 API base/模型/密钥，保存密钥并写 extras.json\n\
         \x20 --doctor         本地自检：内嵌核心版本、auth.json、路由与密钥、审批门（不联网）\n\
         \x20 --routes         列出路由池及当前可用状态\n\
         \x20 --clear-trace    清空 $FREEHAND_HOME/trace 下的全部调用追踪目录\n\
         \x20 --report         本地统计：各路由调用/成功/失败/今日预算\n\
           --serve [PORT]   本地只读状态页（默认 http://127.0.0.1:8787/，不联网、不暴露密钥）
\n         \x20 --route NAME     本次强制使用指定路由\n\
         \x20 --yolo           本次跳过危险命令审批门（安全护栏，不是沙箱）\n\
         \x20 --help / --version\n\
         \n\
         其余参数由内嵌的 freehand 核心原样解析（统一运行时，不再需要单独的 freehand.exe），例如：\n\
         \x20 freehand-rs -p \"修复这个 bug\"\n\
         \x20 freehand-rs -p \"...\" --json\n\
         \x20 freehand-rs --provider openai-chat --api-base http://127.0.0.1:8000/v1 -p \"...\"\n\
         \n\
         配置文件：$FREEHAND_HOME/extras.json（状态：extras-state.json）。没有该文件时行为与纯 freehand 核心完全一致。",
        freehand_core::APP_VERSION
    );
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The shell hook invocation from the runtime: `freehand-rs -lc <command>` (see `gate`).
    if args.first().map(String::as_str) == Some("-lc") {
        return std::process::ExitCode::from(exit_status_u8(Some(gate::run(&args))));
    }
    // 0.2.1 background updates spawn this executable with an internal environment marker and no arguments. The
    // embedded core handles that entry before CLI parsing; the wrapper must not route it through the pool or gate.
    if internal_update_child() {
        let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        return std::process::ExitCode::from(freehand_cli::main_entry_with(raw));
    }
    let inv = match parse_args(&args) {
        Ok(inv) => inv,
        Err(error) => {
            eprintln!("freehand-rs: {error}");
            return std::process::ExitCode::from(2);
        }
    };

    // A subtask child (C9) must not be wrapped in the routing pool a second time by the embedded core.
    if std::env::var(SUBTASK_CHILD_ENV)
        .map(|value| value == "1")
        .unwrap_or(false)
    {
        std::env::remove_var("FREEHAND_EXTRAS_ROUTING");
        std::env::remove_var("FREEHAND_EXTRAS_PRIMARY");
        std::env::remove_var("FREEHAND_EXTRAS_ROUTE_FORCED");
    }
    let home = freehand_session::paths::home();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    match inv.mode.unwrap_or(Mode::Run) {
        Mode::Help => {
            help(&mut out);
            return std::process::ExitCode::SUCCESS;
        }
        Mode::Version => {
            let _ = writeln!(
                out,
                "freehand-rs {} (embedded freehand core {})",
                freehand_core::APP_VERSION,
                freehand_core::PRODUCT_VERSION
            );
            return std::process::ExitCode::SUCCESS;
        }
        Mode::Setup => {
            let stdin = std::io::stdin();
            let mut input = stdin.lock();
            let result = setup::run(&home, &mut input, &mut out, &mut |service, env_name, key| {
                match freehand_override() {
                    Some(freehand) => save_key(&freehand, service, env_name, key),
                    // The unified runtime saves the key through the same `auth::Store` that
                    // `freehand login --key-env` uses; no separate `freehand.exe` is needed.
                    None => freehand_cli::save_api_key_for(env_name, key),
                }
            });
            return match result {
                Ok(()) => std::process::ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("freehand-rs: {error}");
                    std::process::ExitCode::from(1)
                }
            };
        }
        Mode::Doctor => {
            return if report::doctor(&home, &mut out) {
                std::process::ExitCode::SUCCESS
            } else {
                std::process::ExitCode::from(1)
            };
        }
        Mode::Report => {
            report::report(&home, &mut out);
            return std::process::ExitCode::SUCCESS;
        }
        Mode::Routes => {
            report::list_routes(&home, &mut out);
            return std::process::ExitCode::SUCCESS;
        }
        Mode::Serve => {
            let port = inv.serve_port.unwrap_or_else(|| {
                std::env::var("FREEHAND_RS_SERVE_PORT")
                    .ok()
                    .and_then(|value| value.parse::<u16>().ok())
                    .unwrap_or(serve::DEFAULT_PORT)
            });
            drop(out);
            return match serve::run(&home, port) {
                Ok(()) => std::process::ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("freehand-rs: {error}");
                    std::process::ExitCode::from(1)
                }
            };
        }
        Mode::ClearTrace => {
            let root = home.join("trace");
            let (count, freed) = clear_trace_dirs(&root);
            let _ = writeln!(
                out,
                "cleared {count} trace directories ({freed} bytes) under {}",
                root.display()
            );
            return std::process::ExitCode::SUCCESS;
        }
        // The embedded core owns stdout from here on (ACP and `--json` events are written from worker threads);
        // the wrapper's lock must be released before `main_entry_with` starts, or those writes deadlock against
        // this thread waiting on the core (K-4 / docs/18).
        Mode::Run => drop(out),
    }

    let extras = match config::load(&home) {
        Ok(extras) => extras,
        Err(error) => {
            eprintln!("freehand-rs: {error}");
            return std::process::ExitCode::from(2);
        }
    };
    if !gate::mode_is_known(&extras.approval.mode) {
        eprintln!(
            "freehand-rs: unknown approval.mode `{}` in extras.json (expected deny, ask, yolo or off); refusing to start without a known gate mode",
            extras.approval.mode
        );
        return std::process::ExitCode::from(2);
    }
    let now = now_secs();
    let state = config::load_state(&home);
    // Only a run task (interactive, `-p`, or a bare opener) without explicit endpoint flags goes through the
    // routing pool. Core subcommands (`web`, `sessions`, `login`, `models`, ...) pass through untouched: a
    // cooling-down pool must not stop the web server or a credential command, and `web` does not accept
    // `--provider` flags. Explicit `--provider/--api-base/--api-key-env/--model` flags also bypass the pool
    // completely (Y-F1): the caller chose the endpoint, so a cooling or exhausted pool must neither refuse the run
    // nor contribute the remaining route flags, nor count the outcome against a route that was not used.
    let subtask_child = std::env::var(SUBTASK_CHILD_ENV)
        .map(|value| value == "1")
        .unwrap_or(false);
    let route = match pool_route_for(&extras, &state, &inv, subtask_child, now) {
        Ok(PoolRoute::Route(route)) => Some(route),
        Ok(PoolRoute::NotUsed) => None,
        Ok(PoolRoute::Exhausted) => {
            eprintln!(
                "freehand-rs: all routing-pool routes are cooling down or out of daily budget; run `freehand-rs --routes`"
            );
            return std::process::ExitCode::from(1);
        }
        Err(error) => {
            eprintln!("freehand-rs: {error}");
            return std::process::ExitCode::from(2);
        }
    };
    // Request-level failover lives in the core (freehand-agent::failover): when the pool selected a route, the
    // provider is an HTTP API (not Copilot) and the caller did not pin the endpoint (pool_route_for already
    // returned NotUsed for explicit flags), let the core re-read the plan per request so it can classify failures,
    // switch routes mid-task, cool them and count every attempt against the daily budget. The wrapper still passes
    // the primary route's flags so the session config (and its transcript API) is written from that route.
    //
    // 0.2.2.3: the non-failover path (Copilot, the only single-route case) used to pick from a stale snapshot and
    // record the outcome at exit, so two concurrent runs could both pass a `daily_budget` of 1 and a run that
    // crossed UTC midnight counted on its start day. Re-pick and reserve the attempt under the state lock.
    let mut reserved = false;
    let route = match route {
        Some(picked) if picked.provider == "copilot" => {
            match config::mutate_state_with(&home, config::StateBase::File, |state| {
                let at = now_secs();
                router::pick(&extras, state, inv.route.as_deref(), at)
                    .map(|chosen| chosen.inspect(|route| state.begin_attempt(route, at)))
            }) {
                Ok((_, Ok(Some(route)))) => {
                    reserved = true;
                    Some(route)
                }
                Ok((_, Ok(None))) => {
                    eprintln!(
                        "freehand-rs: all routing-pool routes are cooling down or out of daily budget; run `freehand-rs --routes`"
                    );
                    return std::process::ExitCode::from(1);
                }
                Ok((_, Err(error))) => {
                    eprintln!("freehand-rs: {error}");
                    return std::process::ExitCode::from(2);
                }
                Err(error) => {
                    eprintln!("freehand-rs: {error}");
                    return std::process::ExitCode::from(2);
                }
            }
        }
        other => other,
    };
    let failover = route
        .as_ref()
        .filter(|route| !extras.routes.is_empty() && route.provider != "copilot");
    let mut forwarded: Vec<String> = Vec::new();
    if let Some(route) = &route {
        forwarded.extend(router::route_flags(route, &inv.passthrough));
    }
    forwarded.extend(inv.passthrough.iter().cloned());

    // 0.2.2.2: `--yolo` is a command-line decision only. A child-writable environment variable must not turn the
    // gate off for a nested run (the gate itself already ignored it; the launcher trusted it before).
    let yolo = inv.yolo;
    let mut envs: Vec<(String, String)> = Vec::new();
    if let Some(primary) = failover {
        envs.push((
            "FREEHAND_EXTRAS_ROUTING".to_string(),
            config::config_path(&home).to_string_lossy().into_owned(),
        ));
        envs.push(("FREEHAND_EXTRAS_PRIMARY".to_string(), primary.name.clone()));
        if inv.route.is_some() {
            // An explicit --route NAME is used even while the route is cooling down or out of budget (F24).
            envs.push(("FREEHAND_EXTRAS_ROUTE_FORCED".to_string(), "1".to_string()));
        }
    }
    if inv.yolo {
        envs.push(("FREEHAND_EXTRAS_YOLO".to_string(), "1".to_string()));
    }
    if gate::enforces(&extras.approval) && !yolo {
        match gate::resolve_real_bash() {
            Some(_real) => {
                envs.push(("FREEHAND_BASH".to_string(), here().to_string_lossy().into_owned()));
                // The real shell path is resolved inside the gate process, never exported to the model (IT-1).
                // 0.2.2.2: hand the gate an immutable snapshot of the validated policy so rewriting extras.json
                // mid-session cannot disable the gate the launcher installed.
                let snapshot = freehand_core::gate::GatePolicy {
                    enabled: extras.approval.enabled,
                    mode: extras.approval.mode.clone(),
                    extra_patterns: extras.approval.extra_patterns.clone(),
                };
                envs.push((freehand_core::gate::GATE_POLICY_ENV.to_string(), snapshot.to_json()));
            }
            None => {
                eprintln!(
                    "freehand-rs: approval gate is enabled (mode {}) but no real shell was found; refusing to run without the gate",
                    extras.approval.mode
                );
                return std::process::ExitCode::from(127);
            }
        }
    }
    // The internal real-shell path is never part of the model child environment (IT-1).
    std::env::remove_var("FREEHAND_REAL_BASH");
    let code: Option<i32> = if let Some(freehand) = freehand_override() {
        // Explicit override (`FREEHAND_BIN`): tests and comparisons spawn that core executable instead.
        let mut command = Command::new(&freehand);
        command.args(&forwarded);
        for (key, value) in &envs {
            command.env(key, value);
        }
        match command.status() {
            Ok(status) => status.code(),
            Err(error) => {
                eprintln!("freehand-rs: could not start {}: {error}", freehand.display());
                return std::process::ExitCode::from(127);
            }
        }
    } else {
        // The unified runtime: run the embedded core CLI in this process. Environment variables are how the core
        // reads the failover plan and the approval gate, so they are set before the call exactly as a spawned
        // child would have received them.
        for (key, value) in &envs {
            std::env::set_var(key, value);
        }
        let args: Vec<std::ffi::OsString> = forwarded.iter().map(std::ffi::OsString::from).collect();
        Some(i32::from(freehand_cli::main_entry_with(args)))
    };
    // In failover mode the core already recorded every attempt (calls, ok/fail, status-derived cooldowns) against
    // the same state file; only the non-failover single-route path records the process outcome here.
    if failover.is_none() {
        if let (Some(route), Some(code)) = (&route, code) {
            let record = |state: &mut config::RouterState| {
                if reserved {
                    state.record_reserved(route, code == 0, now_secs());
                } else {
                    state.record(route, code == 0, now_secs());
                }
            };
            if let Err(error) = config::mutate_state(&home, record) {
                eprintln!("freehand-rs: could not record the route outcome: {error}");
            }
        }
    }

    std::process::ExitCode::from(exit_status_u8(code))
}

fn exit_status_u8(code: Option<i32>) -> u8 {
    // A relayed child status uses the core's mapping (`-1` -> 255, out of range -> 1); no code at all (a signal
    // ended the child) is a failure.
    code.map(freehand_core::exit_status_u8).unwrap_or(1)
}

/// Whether this process is a detached 0.2.1 update child. An empty marker is not an update request; strip it so the
/// embedded core (whose internal entry checks presence) sees the same "absent" state as the wrapper.
fn internal_update_child() -> bool {
    let mut child = false;
    for name in ["FREEHAND_MANAGED_UPDATE", "FREEHAND_PIP_UPDATE"] {
        match std::env::var_os(name) {
            Some(value) if value.is_empty() => std::env::remove_var(name),
            Some(_) => child = true,
            None => {}
        }
    }
    child
}

#[cfg(test)]
mod tests;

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

use freehand_routing::{config, router};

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
    let path = PathBuf::from(explicit);
    path.is_file().then_some(path)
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
fn runs_task(passthrough: &[String]) -> bool {
    let subtask_child = std::env::var(SUBTASK_CHILD_ENV)
        .map(|value| value == "1")
        .unwrap_or(false);
    runs_task_with(passthrough, subtask_child)
}

fn runs_task_with(passthrough: &[String], subtask_child: bool) -> bool {
    !subtask_child && freehand_cli::is_task_invocation(passthrough)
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
         \x20 --yolo           本次跳过危险命令审批门\n\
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
    // Only a run task (interactive, `-p`, or a bare opener) goes through the routing pool. Core subcommands
    // (`web`, `sessions`, `login`, `models`, ...) pass through untouched: a cooling-down pool must not stop the web
    // server or a credential command, and `web` does not accept `--provider` flags.
    let route = if runs_task(&inv.passthrough) {
        let route = match router::pick(&extras, &state, inv.route.as_deref(), now) {
            Ok(route) => route,
            Err(error) => {
                eprintln!("freehand-rs: {error}");
                return std::process::ExitCode::from(2);
            }
        };
        if !extras.routes.is_empty() && route.is_none() {
            eprintln!(
                "freehand-rs: all routing-pool routes are cooling down or out of daily budget; run `freehand-rs --routes`"
            );
            return std::process::ExitCode::from(1);
        }
        route
    } else {
        None
    };
    // Request-level failover lives in the core (freehand-agent::failover): when the pool has routes, no explicit
    // --provider/--model override was given, and the provider is an HTTP API (not Copilot), let the core re-read the
    // plan per request so it can classify failures, switch routes mid-task, cool them and count every attempt
    // against the daily budget. The wrapper still passes the primary route's flags so the session config (and its
    // transcript API) is written from that route.
    let has_explicit_route = inv.passthrough.iter().any(|arg| {
        ["--provider", "--api-base", "--api-key-env", "--model"]
            .iter()
            .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))
    });
    let failover = route
        .as_ref()
        .filter(|route| !extras.routes.is_empty() && !has_explicit_route && route.provider != "copilot");
    let mut forwarded: Vec<String> = Vec::new();
    if let Some(route) = &route {
        forwarded.extend(router::route_flags(route, &inv.passthrough));
    }
    forwarded.extend(inv.passthrough.iter().cloned());

    let yolo = inv.yolo
        || std::env::var("FREEHAND_EXTRAS_YOLO")
            .map(|value| value == "1")
            .unwrap_or(false);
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
            Some(real) => {
                envs.push(("FREEHAND_BASH".to_string(), here().to_string_lossy().into_owned()));
                envs.push(("FREEHAND_REAL_BASH".to_string(), real.to_string_lossy().into_owned()));
            }
            None => {
                eprintln!(
                    "freehand-rs: approval gate is enabled (mode {}) but no real shell was found (FREEHAND_REAL_BASH); refusing to run without the gate",
                    extras.approval.mode
                );
                return std::process::ExitCode::from(127);
            }
        }
    }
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
            if let Err(error) = config::mutate_state(&home, |state| state.record(route, code == 0, now)) {
                eprintln!("freehand-rs: could not record the route outcome: {error}");
            }
        }
    }

    std::process::ExitCode::from(exit_status_u8(code))
}

/// Map a 32-bit child status onto an 8-bit process exit without turning a failure into 0 (X F7): 256 used to
/// truncate to 0 and look like success.
fn exit_status_u8(code: Option<i32>) -> u8 {
    match code {
        Some(0) => 0,
        Some(code) if (1..=255).contains(&code) => code as u8,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn freehand_arguments_pass_through_untouched_and_in_order() {
        let inv = parse_args(&args(&["-p", "fix it", "--json", "--provider", "openai-chat"])).unwrap();
        assert_eq!(inv.mode, None);
        assert_eq!(
            inv.passthrough,
            args(&["-p", "fix it", "--json", "--provider", "openai-chat"])
        );
        assert!(!inv.yolo);
        assert_eq!(inv.route, None);
    }

    #[test]
    fn wrapper_flags_are_stripped_and_route_name_is_read_in_both_spellings() {
        let inv = parse_args(&args(&["--yolo", "--route", "gw", "-p", "x"])).unwrap();
        assert!(inv.yolo);
        assert_eq!(inv.route.as_deref(), Some("gw"));
        assert_eq!(inv.passthrough, args(&["-p", "x"]));
        let inv = parse_args(&args(&["--route=backup", "--report"])).unwrap();
        assert_eq!(inv.route.as_deref(), Some("backup"));
        assert_eq!(inv.mode, Some(Mode::Report));
        assert!(parse_args(&args(&["--route"])).is_err(), "--route needs a value");
    }

    #[test]
    fn serve_takes_an_optional_port_and_leaves_other_arguments_alone() {
        let inv = parse_args(&args(&["--serve"])).unwrap();
        assert_eq!(inv.mode, Some(Mode::Serve));
        assert_eq!(inv.serve_port, None);
        assert!(inv.passthrough.is_empty());
        let inv = parse_args(&args(&["--serve=9000"])).unwrap();
        assert_eq!(inv.serve_port, Some(9000));
        let inv = parse_args(&args(&["--serve", "9001", "-p", "hi"])).unwrap();
        assert_eq!(inv.serve_port, Some(9001));
        assert_eq!(inv.passthrough, args(&["-p", "hi"]));
        let inv = parse_args(&args(&["--serve", "-p", "hi"])).unwrap();
        assert_eq!(inv.serve_port, None, "-p is not a port");
        assert_eq!(inv.passthrough, args(&["-p", "hi"]));
        assert!(parse_args(&args(&["--serve=abc"])).is_err());
        assert!(parse_args(&args(&["--serve", "--report"])).is_err());
    }

    #[test]
    fn conflicting_modes_and_double_dash_are_handled() {
        assert!(parse_args(&args(&["--setup", "--doctor"])).is_err());
        let inv = parse_args(&args(&["-p", "--", "--yolo", "--route", "x"])).unwrap();
        assert!(!inv.yolo);
        assert_eq!(inv.passthrough, args(&["-p", "--yolo", "--route", "x"]));
    }

    #[test]
    fn the_help_lists_every_optional_switch_and_says_core_is_untouched() {
        let mut out = Vec::new();
        help(&mut out);
        let text = String::from_utf8(out).unwrap();
        for needle in [
            "--setup",
            "--doctor",
            "--routes",
            "--report",
            "--serve [PORT]",
            "--route NAME",
            "--yolo",
            "保持不变",
        ] {
            assert!(text.contains(needle), "help misses {needle}: {text}");
        }
    }

    #[test]
    fn clear_trace_is_a_mode_of_its_own() {
        let inv = parse_args(&args(&["--clear-trace"])).unwrap();
        assert_eq!(inv.mode, Some(Mode::ClearTrace));
        assert!(inv.passthrough.is_empty());
        assert!(
            parse_args(&args(&["--clear-trace", "--doctor"])).is_err(),
            "two modes at once are refused"
        );
    }

    #[test]
    fn core_subcommand_flags_are_passed_through_instead_of_being_claimed_by_the_wrapper() {
        // `web --serve` is the core's hidden daemon mode and `web --help` belongs to the core CLI: after the first
        // pass-through argument a mode-like flag must no longer switch the wrapper into its own mode.
        let inv = parse_args(&args(&["web", "--serve"])).unwrap();
        assert_eq!(inv.mode, None);
        assert_eq!(inv.passthrough, args(&["web", "--serve"]));
        let inv = parse_args(&args(&["web", "--help"])).unwrap();
        assert_eq!(inv.mode, None);
        assert_eq!(inv.passthrough, args(&["web", "--help"]));
        let inv = parse_args(&args(&["sessions", "--version"])).unwrap();
        assert_eq!(inv.mode, None);
        assert_eq!(inv.passthrough, args(&["sessions", "--version"]));
        // Wrapper-only switches still work after the pass-through arguments.
        let inv = parse_args(&args(&["-p", "x", "--yolo"])).unwrap();
        assert!(inv.yolo);
        assert_eq!(inv.passthrough, args(&["-p", "x"]));
    }

    #[test]
    fn only_run_tasks_go_through_the_routing_pool() {
        let task = |words: &[&str]| runs_task_with(&args(words), false);
        assert!(task(&[]), "interactive run");
        assert!(task(&["-p", "fix it"]));
        assert!(task(&["fix it"]), "bare opener");
        assert!(task(&["--json", "-p", "x"]));
        assert!(!task(&["web", "--serve"]));
        assert!(!task(&["sessions"]));
        assert!(!task(&["login", "openai"]));
        // A global option before the subcommand still describes a subcommand, not a task.
        assert!(!task(&["--json", "sessions"]));
        assert!(!task(&["--json", "web", "--help"]));
        assert!(!task(&["--model", "m", "sessions"]));
        // A subtask child inherits its parent's routing; picking the pool again could refuse to start it.
        assert!(!runs_task_with(&args(&["-p", "work"]), true));
        assert!(!runs_task_with(&args(&[]), true));
    }
}

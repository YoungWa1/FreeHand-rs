//! `freehand-rs superagent <command>` (§8.1): the productization subcommand family.
//!
//! Every command accepts `--dir <state dir>` (default `$FREEHAND_SUPERAGENT_STATE_DIR` or
//! `~/.freehand-superagent`). Read-only commands open the same SQLite database through the Engine.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::config;
use crate::doctor;
use crate::engine::Engine;
use crate::runtime::{Runtime, RuntimeOptions};

pub const USAGE: &str = "\
freehand-rs superagent <command> [options]

Commands:
  init [--repo owner/name] [--isolated] [--reseed] [--freehand-home <dir>]   pin the Worker home + write superagent.json
  run [--freehand-home <dir>] [--once] [--allow-no-gate]                      resident daemon (or one bounded pass)
  status [--json]                                                             0 ok / 1 not running / 2 degraded / 3 config
  tickets [--state open|ended] [--json]
  show <ticket-id> [--json]
  stop <ticket-id>                                                             revoke the Mandate and stop its Worker
  retry <ticket-id>
  reevaluate <trigger-id>
  stop-daemon                                                                  mark manually_stopped and stop the daemon
  restart [--respect-stop]
  doctor [--json]

Common options: --dir <state dir> (default $FREEHAND_SUPERAGENT_STATE_DIR or ~/.freehand-superagent)
";

#[derive(Debug, Default)]
pub struct Options {
    pub state_dir: Option<PathBuf>,
    pub freehand_home: Option<PathBuf>,
    pub json: bool,
    pub once: bool,
    pub allow_no_gate: bool,
    pub isolated: bool,
    pub reseed: bool,
    pub respect_stop: bool,
    pub repo: Option<String>,
    pub state_filter: Option<String>,
    pub positionals: Vec<String>,
}

fn next_value(args: &[String], index: &mut usize, name: &str) -> Result<String, String> {
    let Some(value) = args.get(*index) else {
        return Err(format!("{name} needs a value"));
    };
    *index += 1;
    if value.trim().is_empty() {
        return Err(format!("{name} needs a non-empty value"));
    }
    Ok(value.clone())
}

pub fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut opts = Options::default();
    let mut index = 0usize;
    while index < args.len() {
        let arg = args[index].as_str();
        index += 1;
        if arg == "--dir" {
            opts.state_dir = Some(PathBuf::from(next_value(args, &mut index, "--dir")?));
        } else if let Some(value) = arg.strip_prefix("--dir=") {
            if value.trim().is_empty() {
                return Err("--dir needs a non-empty value".to_string());
            }
            opts.state_dir = Some(PathBuf::from(value));
        } else if arg == "--freehand-home" {
            opts.freehand_home = Some(PathBuf::from(next_value(args, &mut index, "--freehand-home")?));
        } else if let Some(value) = arg.strip_prefix("--freehand-home=") {
            if value.trim().is_empty() {
                return Err("--freehand-home needs a non-empty value".to_string());
            }
            opts.freehand_home = Some(PathBuf::from(value));
        } else if arg == "--repo" {
            opts.repo = Some(next_value(args, &mut index, "--repo")?);
        } else if arg == "--state" {
            opts.state_filter = Some(next_value(args, &mut index, "--state")?);
        } else if arg == "--json" {
            opts.json = true;
        } else if arg == "--once" {
            opts.once = true;
        } else if arg == "--allow-no-gate" {
            opts.allow_no_gate = true;
        } else if arg == "--isolated" {
            opts.isolated = true;
        } else if arg == "--reseed" {
            opts.reseed = true;
        } else if arg == "--respect-stop" {
            opts.respect_stop = true;
        } else if arg.starts_with('-') {
            return Err(format!("unknown option {arg}"));
        } else {
            opts.positionals.push(arg.to_string());
        }
    }
    Ok(opts)
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

fn parse_or_exit(command: &str, args: &[String]) -> Result<Options, i32> {
    parse_options(args).map_err(|error| {
        eprintln!("freehand-rs superagent {command}: {error}");
        2
    })
}

fn state_dir(opts: &Options) -> PathBuf {
    config::state_dir_from(opts.state_dir.as_deref())
}

fn open_engine(state: &std::path::Path) -> Result<Arc<Engine>, String> {
    let cfg = config::load_config(state)?;
    let problems = config::validate(&cfg);
    if !problems.is_empty() {
        return Err(format!("invalid configuration: {}", problems.join("; ")));
    }
    Engine::open(state, cfg, now_secs())
}

/// Entry point called by `freehand-extras` for `freehand-rs superagent ...` (args exclude the literal).
pub fn run(args: &[String]) -> i32 {
    let Some(command) = args.first().map(String::as_str) else {
        print!("{USAGE}");
        return 2;
    };
    match command {
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            0
        }
        "init" => cmd_init(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "status" => cmd_status(&args[1..]),
        "tickets" => cmd_tickets(&args[1..]),
        "show" => cmd_show(&args[1..]),
        "stop" => cmd_stop(&args[1..]),
        "retry" => cmd_retry(&args[1..]),
        "reevaluate" => cmd_reevaluate(&args[1..]),
        "stop-daemon" => cmd_stop_daemon(&args[1..]),
        "restart" => cmd_restart(&args[1..]),
        "doctor" => cmd_doctor(&args[1..]),
        other => {
            eprintln!("freehand-rs: unknown superagent command `{other}`\n\n{USAGE}");
            2
        }
    }
}

fn cmd_init(args: &[String]) -> i32 {
    let opts = match parse_or_exit("init", args) {
        Ok(opts) => opts,
        Err(code) => return code,
    };
    let state = state_dir(&opts);
    match doctor::init(
        &state,
        opts.freehand_home.as_deref(),
        opts.repo.as_deref(),
        opts.isolated,
        opts.reseed,
        now_secs(),
    ) {
        Ok(report) => {
            if opts.json {
                println!(
                    "{}",
                    json!({
                        "stateDir": report.state_dir,
                        "freehandHome": report.freehand_home,
                        "homeSource": report.home_source,
                        "cliHome": report.cli_probe.describe(),
                        "desktopHome": report.desktop_probe.describe(),
                        "problems": report.problems,
                        "isolated": report.isolated,
                    })
                );
            } else {
                println!("state dir    : {}", report.state_dir.display());
                println!("CLI home     : {}", report.cli_probe.describe());
                println!("desktop home : {}", report.desktop_probe.describe());
                println!(
                    "Worker home  : {} (source={})",
                    report.freehand_home.display(),
                    report.home_source
                );
                println!("wrote        : {}", config::config_path(&report.state_dir).display());
                for problem in &report.problems {
                    eprintln!("problem: {problem}");
                }
                if report.problems.is_empty() {
                    println!("next: `freehand-rs superagent doctor` checks auth.json, extras.json, the gate, routes, trust and gh");
                }
            }
            if report.problems.is_empty() {
                0
            } else {
                3
            }
        }
        Err(error) => {
            eprintln!("freehand-rs superagent init: {error}");
            1
        }
    }
}

fn cmd_run(args: &[String]) -> i32 {
    let opts = match parse_or_exit("run", args) {
        Ok(opts) => opts,
        Err(code) => return code,
    };
    if let Some(extra) = opts.positionals.first() {
        eprintln!("freehand-rs superagent run: unexpected argument `{extra}`");
        return 2;
    }
    let state = state_dir(&opts);
    if let Err(error) = std::fs::create_dir_all(&state) {
        eprintln!("freehand-rs superagent run: cannot create {}: {error}", state.display());
        return 1;
    }
    let cfg = match config::load_config(&state) {
        Ok(cfg) => cfg,
        Err(error) => {
            eprintln!("freehand-rs superagent run: {error}");
            return 3;
        }
    };
    let problems = config::validate(&cfg);
    if !problems.is_empty() {
        eprintln!("freehand-rs superagent run: invalid configuration (exit 3):");
        for problem in &problems {
            eprintln!("  - {problem}");
        }
        return 3;
    }
    let (home, _source) = config::resolve_freehand_home(&cfg, opts.freehand_home.as_deref());
    if cfg.executor.approval != "yolo" {
        let gate = doctor::gate_info(&home);
        if let Some(problem) = gate.problem {
            if !opts.allow_no_gate {
                eprintln!("freehand-rs superagent run: refusing to start Workers without an enforcing approval gate (exit 3): {problem}");
                eprintln!(
                    "  fix: configure extras.json in the Worker home ({}), or pass --allow-no-gate",
                    home.display()
                );
                return 3;
            }
            eprintln!(
                "freehand-rs superagent run: warning: running without an enforcing gate (--allow-no-gate): {problem}"
            );
        }
    }
    if let Some(problem) = doctor::auth_problem(&home) {
        eprintln!("freehand-rs superagent run: warning: {problem}");
    }
    let Ok(instance_lock) = freehand_core::lock::try_acquire_path(&config::lock_path(&state)) else {
        eprintln!(
            "freehand-rs superagent run: another superagent daemon already holds {}",
            config::lock_path(&state).display()
        );
        return 1;
    };
    let options = RuntimeOptions {
        state_dir: state.clone(),
        freehand_home: home.clone(),
        worker_bin: None,
        assessor: None,
        clock: None,
        yolo: cfg.executor.approval == "yolo",
        panel: !opts.once,
    };
    let runtime = match Runtime::new(options) {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("freehand-rs superagent run: {error}");
            return 1;
        }
    };
    runtime.engine.set_manual_stop(false);
    let tokio_runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("freehand-rs superagent run: cannot start the async runtime: {error}");
            return 1;
        }
    };
    if opts.once {
        match tokio_runtime.block_on(runtime.run_once()) {
            Ok(ticks) => {
                println!("superagent: ran {ticks} tick(s) (--once)");
                0
            }
            Err(error) => {
                eprintln!("freehand-rs superagent run --once: {error}");
                1
            }
        }
    } else {
        println!(
            "superagent: daemon starting (state={}, Worker home={}); stop with Ctrl-C or `freehand-rs superagent stop-daemon`",
            state.display(),
            home.display()
        );
        let result = tokio_runtime.block_on(runtime.run());
        drop(instance_lock);
        match result {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("freehand-rs superagent run: {error}");
                1
            }
        }
    }
}

fn cmd_status(args: &[String]) -> i32 {
    let opts = match parse_or_exit("status", args) {
        Ok(opts) => opts,
        Err(code) => return code,
    };
    let state = state_dir(&opts);
    let (code, value) = doctor::status(&state, opts.freehand_home.as_deref(), now_secs());
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&value).unwrap_or_default());
    } else {
        let reason = match code {
            0 => "ok",
            1 => "not running or not answering",
            2 => "running but degraded",
            _ => "configuration not satisfied",
        };
        println!("status: {code} ({reason})");
        if let Some(problems) = value.get("problems").and_then(Value::as_array) {
            for problem in problems {
                println!("  problem: {}", problem.as_str().unwrap_or(""));
            }
        }
        if let Some(detail) = value.get("detail").and_then(Value::as_str) {
            println!("  detail: {detail}");
        }
        if let Some(daemon) = value.get("daemon") {
            println!(
                "  daemon: pid={} url={}",
                daemon.get("pid").cloned().unwrap_or(Value::Null),
                daemon.get("url").and_then(Value::as_str).unwrap_or("")
            );
        }
        println!(
            "  policyVersion={} approval={} openTickets={} runningWorkers={}",
            value.get("policyVersion").and_then(Value::as_str).unwrap_or(""),
            value.get("approval").and_then(Value::as_str).unwrap_or(""),
            value.get("openTickets").cloned().unwrap_or(Value::Null),
            value.get("runningWorkers").cloned().unwrap_or(Value::Null)
        );
        if let Some(health) = value.get("health").and_then(Value::as_array) {
            for item in health {
                println!(
                    "  health {}: {} {}",
                    item.get("name").and_then(Value::as_str).unwrap_or(""),
                    item.get("state").and_then(Value::as_str).unwrap_or(""),
                    item.get("detail").and_then(Value::as_str).unwrap_or("")
                );
            }
        }
    }
    code as i32
}

fn cmd_doctor(args: &[String]) -> i32 {
    let opts = match parse_or_exit("doctor", args) {
        Ok(opts) => opts,
        Err(code) => return code,
    };
    let state = state_dir(&opts);
    let report = doctor::doctor(&state, opts.freehand_home.as_deref(), now_secs());
    if opts.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report.to_json()).unwrap_or_default()
        );
    } else {
        print!("{}", report.to_text());
    }
    report.exit_code() as i32
}

fn short(value: &Value, limit: usize) -> String {
    let text = value.as_str().unwrap_or("");
    crate::model::truncate_utf8(text, limit).replace('\n', " ")
}

fn cmd_tickets(args: &[String]) -> i32 {
    let opts = match parse_or_exit("tickets", args) {
        Ok(opts) => opts,
        Err(code) => return code,
    };
    let state = state_dir(&opts);
    let filter = match opts.state_filter.as_deref() {
        None => None,
        Some("open") => Some("open"),
        Some("ended") => Some("ended"),
        Some(other) => {
            eprintln!("freehand-rs superagent tickets: --state must be open or ended (got `{other}`)");
            return 2;
        }
    };
    let engine = match open_engine(&state) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("freehand-rs superagent tickets: {error}");
            return 1;
        }
    };
    let tickets: Vec<Value> = engine
        .tickets_view()
        .into_iter()
        .filter(|ticket| {
            filter
                .map(|wanted| ticket.get("state").and_then(Value::as_str) == Some(wanted))
                .unwrap_or(true)
        })
        .collect();
    if opts.json {
        println!("{}", json!({"tickets": tickets}));
    } else if tickets.is_empty() {
        println!("no tickets");
    } else {
        for ticket in &tickets {
            let report = ticket
                .get("latestReport")
                .and_then(|report| report.get("status"))
                .and_then(Value::as_str)
                .unwrap_or("-");
            println!(
                "{}\t{}\t{}\treport={}\t{}",
                ticket.get("id").and_then(Value::as_str).unwrap_or(""),
                ticket.get("stage").and_then(Value::as_str).unwrap_or(""),
                ticket.get("state").and_then(Value::as_str).unwrap_or(""),
                report,
                short(ticket.get("title").unwrap_or(&Value::Null), 120),
            );
        }
    }
    0
}

fn cmd_show(args: &[String]) -> i32 {
    let opts = match parse_or_exit("show", args) {
        Ok(opts) => opts,
        Err(code) => return code,
    };
    let Some(id) = opts.positionals.first().cloned() else {
        eprintln!("usage: freehand-rs superagent show <ticket-id> [--json]");
        return 2;
    };
    let state = state_dir(&opts);
    let engine = match open_engine(&state) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("freehand-rs superagent show: {error}");
            return 1;
        }
    };
    let Some(view) = engine.ticket_view(&id) else {
        eprintln!("freehand-rs superagent show: no ticket {id}");
        return 1;
    };
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&view).unwrap_or_default());
        return 0;
    }
    let ticket = &view["ticket"];
    println!(
        "ticket {} — {}",
        ticket["id"].as_str().unwrap_or(""),
        ticket["title"].as_str().unwrap_or("")
    );
    println!(
        "  state={} stage={} outcome={} session={} workdir={}",
        ticket["state"].as_str().unwrap_or(""),
        ticket["stage"].as_str().unwrap_or(""),
        ticket["outcome"].as_str().unwrap_or("-"),
        ticket["sessionId"].as_str().unwrap_or("-"),
        ticket["workdir"].as_str().unwrap_or("")
    );
    let mandate = &view["mandate"];
    println!(
        "  mandate: strength={} basis={} policy={} sender={} rules={}",
        mandate["strength"].as_str().unwrap_or(""),
        mandate["basis"].as_str().unwrap_or(""),
        mandate["policy_version"].as_str().unwrap_or(""),
        mandate["sender"].as_str().unwrap_or(""),
        mandate["rules"]
            .as_array()
            .map(|rules| rules.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(","))
            .unwrap_or_default()
    );
    if let Some(report) = ticket.get("latestReport").filter(|report| !report.is_null()) {
        println!(
            "  latest report: {} (source={}, conflict={}) {}",
            report["status"].as_str().unwrap_or(""),
            report["source"].as_str().unwrap_or(""),
            report["conflict"],
            short(&report["summary"], 300)
        );
        if let Some(question) = report.get("question").and_then(Value::as_str) {
            println!("    question: {}", crate::model::truncate_utf8(question, 300));
        }
    }
    println!("  assignments:");
    for assignment in view["assignments"].as_array().into_iter().flatten() {
        println!(
            "    {} status={} pid={} endReason={}",
            assignment["id"].as_str().unwrap_or(""),
            assignment["status"].as_str().unwrap_or(""),
            assignment["pid"],
            assignment["endReason"].as_str().unwrap_or("-")
        );
    }
    println!("  inputs:");
    for input in view["inputs"].as_array().into_iter().flatten() {
        println!(
            "    {} kind={} human={} delivered={} body={}",
            input["id"].as_str().unwrap_or(""),
            input["kind"].as_str().unwrap_or(""),
            input["human"],
            input["deliveredAt"],
            short(&input["body"], 160)
        );
    }
    println!("  replies:");
    for reply in view["replies"].as_array().into_iter().flatten() {
        println!(
            "    {} purpose={} state={} attempts={} channel={} body={}",
            reply["id"].as_str().unwrap_or(""),
            reply["purpose"].as_str().unwrap_or(""),
            reply["state"].as_str().unwrap_or(""),
            reply["attempts"],
            reply["channel"].as_str().unwrap_or(""),
            short(&reply["body"], 160)
        );
    }
    println!("  subscriptions:");
    let subscriptions = view["subscriptions"].as_array().cloned().unwrap_or_default();
    if subscriptions.is_empty() {
        println!("    (none)");
    }
    for subscription in subscriptions {
        println!(
            "    {} kind={}",
            subscription["thread"].as_str().unwrap_or(""),
            subscription["kind"].as_str().unwrap_or("")
        );
    }
    0
}

fn positional_id(command: &str, args: &[String]) -> Result<(Options, String), i32> {
    let opts = parse_or_exit(command, args)?;
    let Some(id) = opts.positionals.first().cloned() else {
        eprintln!("usage: freehand-rs superagent {command} <id>");
        return Err(2);
    };
    Ok((opts, id))
}

fn cmd_stop(args: &[String]) -> i32 {
    let (opts, id) = match positional_id("stop", args) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let state = state_dir(&opts);
    let engine = match open_engine(&state) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("freehand-rs superagent stop: {error}");
            return 1;
        }
    };
    match engine.stop_ticket(&id, now_secs()) {
        Ok(()) => {
            println!("stopped ticket {id}");
            0
        }
        Err(error) => {
            eprintln!("freehand-rs superagent stop: {error}");
            1
        }
    }
}

fn cmd_retry(args: &[String]) -> i32 {
    let (opts, id) = match positional_id("retry", args) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let state = state_dir(&opts);
    let engine = match open_engine(&state) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("freehand-rs superagent retry: {error}");
            return 1;
        }
    };
    match engine.retry_ticket(&id, now_secs()) {
        Ok(assignment) => {
            println!("retry scheduled: ticket {id} assignment {assignment}");
            0
        }
        Err(error) => {
            eprintln!("freehand-rs superagent retry: {error}");
            1
        }
    }
}

fn cmd_reevaluate(args: &[String]) -> i32 {
    let (opts, id) = match positional_id("reevaluate", args) {
        Ok(value) => value,
        Err(code) => return code,
    };
    let state = state_dir(&opts);
    let engine = match open_engine(&state) {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("freehand-rs superagent reevaluate: {error}");
            return 1;
        }
    };
    match engine.reevaluate_trigger(&id, now_secs()) {
        Ok(outcome) => {
            println!("reevaluate {id}: {outcome}");
            0
        }
        Err(error) => {
            eprintln!("freehand-rs superagent reevaluate: {error}");
            1
        }
    }
}

fn cmd_stop_daemon(args: &[String]) -> i32 {
    let opts = match parse_or_exit("stop-daemon", args) {
        Ok(opts) => opts,
        Err(code) => return code,
    };
    let state = state_dir(&opts);
    match open_engine(&state) {
        Ok(engine) => engine.set_manual_stop(true),
        Err(_) => {
            if let Ok(store) = crate::store::Store::open(&config::db_path(&state)) {
                store.set_meta("manually_stopped", "1");
            }
        }
    }
    let Some(web) = config::read_web_state(&state) else {
        println!("superagent: no running daemon (no web.json)");
        return 0;
    };
    if web.pid > 0 {
        // `web.json` may be stale: after a reboot that pid can belong to an unrelated process tree (S-3).
        if crate::process_id::verify_pid(web.pid, web.pid_identity().as_ref()) {
            freehand_agent::bash::kill_tree(web.pid);
            println!("superagent: stopped daemon pid {}", web.pid);
        } else {
            println!(
                "superagent: pid {} in web.json is not the daemon this state directory started; removed web.json without killing it",
                web.pid
            );
        }
    }
    let _ = std::fs::remove_file(config::web_json_path(&state));
    0
}

fn strip_url_token(url: &str) -> String {
    url.split('?').next().unwrap_or(url).to_string()
}

fn cmd_restart(args: &[String]) -> i32 {
    let opts = match parse_or_exit("restart", args) {
        Ok(opts) => opts,
        Err(code) => return code,
    };
    if let Some(extra) = opts.positionals.first() {
        eprintln!("freehand-rs superagent restart: unexpected argument `{extra}`");
        return 2;
    }
    let state = state_dir(&opts);
    if opts.respect_stop {
        let stopped = open_engine(&state).map(|engine| engine.manual_stop()).unwrap_or(false);
        if stopped {
            println!("superagent: manually stopped; --respect-stop leaves it stopped");
            return 0;
        }
    }
    if let Some(web) = config::read_web_state(&state) {
        if web.pid > 0 {
            // Same identity check as `stop-daemon`: a recycled pid from a stale `web.json` is never killed.
            if crate::process_id::verify_pid(web.pid, web.pid_identity().as_ref()) {
                freehand_agent::bash::kill_tree(web.pid);
            } else {
                println!(
                    "superagent: pid {} in web.json is not the daemon this state directory started; restarting without killing it",
                    web.pid
                );
            }
        }
        let _ = std::fs::remove_file(config::web_json_path(&state));
        std::thread::sleep(Duration::from_millis(300));
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            eprintln!("freehand-rs superagent restart: cannot locate this executable: {error}");
            return 1;
        }
    };
    let mut command = std::process::Command::new(&exe);
    command
        .arg("superagent")
        .arg("run")
        .arg("--dir")
        .arg(&state)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!("freehand-rs superagent restart: cannot start the daemon: {error}");
            return 1;
        }
    };
    println!("superagent: restarting daemon (pid {})", child.id());
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        if let Some(web) = config::read_web_state(&state) {
            println!(
                "superagent: daemon pid {} is up; panel at {}",
                web.pid,
                strip_url_token(&web.url)
            );
            return 0;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!("freehand-rs superagent restart: the daemon did not write web.json within 20s");
    1
}

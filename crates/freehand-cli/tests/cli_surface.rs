//! The command surface `cli.py` promises: the fourteen top-level commands (`update` among them) and the
//! `first_message` preprocessing that lets `freehand "fix it"` open an interactive session.
//!
//! Every test runs the real binary against a throwaway `$FREEHAND_HOME`, so nothing here reads a developer's
//! `~/.freehand`. No test reaches a model or the network; none needs a terminal.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

mod common;

use common::*;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// `run_interactive`'s sentence for a pipe (`cli.run_interactive`), word for word.
const TERMINAL_NEEDED: &str = "The interactive session needs a terminal; use `freehand -p \"<task>\"` for scripts.\n";

struct Sandbox {
    base: PathBuf,
    home: PathBuf,
    work: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|age| age.as_nanos())
            .unwrap_or(0);
        let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "freehand-cli-surface-{name}-{}-{serial}-{nanos}",
            std::process::id()
        ));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        Sandbox { base, home, work }
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args)
            // `SystemRoot`-less children are fine; this only pins stdin. A `NUL` stdin is a character device, so
            // Python's `sys.stdin.isatty()` is true for it — which is exactly the upstream path a bare word takes
            // (prompt_toolkit then dies: exit 1). The pipe case has its own helper below.
            .stdin(std::process::Stdio::null())
            .output()
            .expect("the freehand binary runs")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_freehand"));
        command
            .env("FREEHAND_HOME", &self.home)
            .current_dir(&self.work)
            // A developer's own key must not change what these tests see.
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("FREEHAND_API_KEY")
            .args(args);
        command
    }

    /// A pipe on stdin (`sys.stdin.isatty()` false), which is the branch that answers the sentence with `2`.
    fn run_with_piped_stdin(&self, args: &[&str]) -> Output {
        self.command(args)
            .stdin(std::process::Stdio::piped())
            .output()
            .expect("the freehand binary runs")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn assert_exit(output: &Output, expected: i32) {
    assert_eq!(
        output.status.code(),
        Some(expected),
        "stdout: {}\nstderr: {}",
        stdout(output),
        stderr(output)
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// The 0.1.3 option surface (`cli.cmd_gc`, the captured `_tmp/help/*.txt`)

/// `--effort` and `--provider` are argparse choices: a value outside the list is exit 2 with its own sentence, not a
/// crash later on (`cli.cmd_gc`). `argparse` prints the whole usage block before the sentence, byte for byte as
/// Python 3.13 wraps it — captured from the upstream run, not written by hand.
#[test]
fn invalid_effort_and_provider_are_argparse_usage_errors() {
    const UPSTREAM_USAGE: &str = "usage: freehand [-h] [--version] [-p TASK] [--json] [-c] [--resume [SESSION]]
                [--fork] [--model SESSION_MODEL]
                [--effort {none,low,medium,high,xhigh,max,persistent}]
                [--provider {openai-responses,openai-chat,anthropic,copilot}]
                [--api-base API_BASE] [--api-key-env API_KEY_ENV]
                {login,logout,status,models,sessions,trace,skills,mcp,acp,web,stats,doctor,gc,update,check} ...\n";
    let sandbox = Sandbox::new("bad-choices");
    let output = sandbox.run(&["--effort", "bogus"]);
    assert_exit(&output, 2);
    assert_eq!(
        stderr(&output),
        format!(
            "{UPSTREAM_USAGE}freehand: error: argument --effort: invalid choice: 'bogus' \
             (choose from none, low, medium, high, xhigh, max, persistent)\n"
        )
    );
    let output = sandbox.run(&["--provider", "bogus"]);
    assert_exit(&output, 2);
    assert_eq!(
        stderr(&output),
        format!(
            "{UPSTREAM_USAGE}freehand: error: argument --provider: invalid choice: 'bogus' \
             (choose from openai-responses, openai-chat, anthropic, copilot)\n"
        )
    );
}

/// Every command's `--help` carries the flags 0.1.3 declares; hidden actions (`web --daemon`, `mcp _daemon`) follow
/// upstream's `argparse.SUPPRESS` and stay out of the options block.
#[test]
fn the_help_surface_has_the_upstream_flags() {
    let sandbox = Sandbox::new("help-flags");
    let help = |args: &[&str]| {
        let output = sandbox.run(args);
        assert_exit(&output, 0);
        stdout(&output)
    };
    let login = help(&["login", "--help"]);
    for flag in [
        "--key-env",
        "--default",
        "--region",
        "--resource",
        "--deployment",
        "--project",
        "--new-account",
        "--port",
        "--no-browser",
    ] {
        assert!(login.contains(flag), "login help is missing {flag}:\n{login}");
    }
    let sessions = help(&["sessions", "--help"]);
    for flag in ["--all", "--limit", "-o, --output", "--html", "-y, --yes"] {
        assert!(sessions.contains(flag), "sessions help is missing {flag}:\n{sessions}");
    }
    // `cli.main`: the positional is `choices=["list", "export", "rm"]`, so the screen has to name all three.
    // clap models them as subcommands, which is what makes the names appear in its command table.
    assert!(
        sessions.contains("Commands:"),
        "sessions help has no command table:\n{sessions}"
    );
    for action in ["list", "export", "rm"] {
        assert!(
            sessions.lines().any(|line| line.trim_start().starts_with(action)),
            "sessions help is missing the {action} action:\n{sessions}"
        );
    }
    let models = help(&["models", "--help"]);
    assert!(models.contains("--catalog-url"), "{models}");
    let trace = help(&["trace", "--help"]);
    assert!(trace.contains("-o, --output"), "{trace}");
    assert!(trace.contains("[ID]"), "{trace}");
    let mcp = help(&["mcp", "--help"]);
    assert!(mcp.contains("_daemon"), "{mcp}");
    let stats = help(&["stats", "--help"]);
    assert!(stats.contains("--days") && stats.contains("--by-model"), "{stats}");
    let gc = help(&["gc", "--help"]);
    assert!(gc.contains("--days"), "{gc}");
    let update = help(&["update", "--help"]);
    assert!(
        update.contains("--rollback") && update.contains("restore the previous managed installation"),
        "0.2.1 update declares --rollback:\n{update}"
    );
    let check = help(&["check", "--help"]);
    for flag in ["--provider", "--api-base", "--api-key-env", "--model", "--effort"] {
        assert!(check.contains(flag), "check help is missing {flag}:\n{check}");
    }
    let web = help(&["web", "--help"]);
    for flag in ["--port", "--no-open", "--background", "--json"] {
        assert!(web.contains(flag), "web help is missing {flag}:\n{web}");
    }
    assert!(!web.contains("--daemon"), "upstream hides --daemon:\n{web}");
    assert!(!web.contains("--stop"), "upstream has no --stop:\n{web}");
}

// ---------------------------------------------------------------------------------------------------------------------
// `update` (`cli.cmd_web`, acceptance L-1/L-2/L-3)

/// L-1: a binary built here runs from a source checkout, and `git pull` is the truthful advice.
#[test]
fn update_reports_the_source_checkout_and_asks_for_git_pull() {
    let sandbox = Sandbox::new("update-checkout");
    let output = sandbox.run(&["update"]);
    assert_exit(&output, 0);
    assert_eq!(stderr(&output), "", "a checkout update has nothing to report on stderr");
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let expected = format!(
        "Freehand {} runs from a source checkout at {}; update it with git pull.\n",
        freehand_core::PRODUCT_VERSION,
        checkout.display()
    );
    assert_eq!(stdout(&output), expected);
}

/// 0.2.1: `--rollback` without a managed `install.sh` installation is refused, not accepted silently.
#[test]
fn update_rollback_without_a_managed_installation_is_refused() {
    let sandbox = Sandbox::new("update-rollback");
    let output = sandbox.run(&["update", "--rollback"]);
    assert_exit(&output, 1);
    assert_eq!(
        stderr(&output),
        "Rollback requires a managed install.sh installation.\n"
    );
    assert_eq!(stdout(&output), "");
}

/// The upstream sentence is the whole answer for a bare word on a character-device stdin (exit 1: Python's
/// `isatty()` says yes, the interactive entry goes on and prompt_toolkit dies on the missing console).
#[test]
fn a_bare_word_opens_the_interactive_session_not_a_headless_task() {
    let sandbox = Sandbox::new("bare-word");
    let output = sandbox.run(&["fix it"]);
    assert_exit(&output, 1);
    assert_eq!(stderr(&output), TERMINAL_NEEDED);
    assert_eq!(stdout(&output), "");
    assert!(
        !sandbox.home.join("sessions").exists(),
        "a session must not be created before the terminal check"
    );
}

/// On a pipe `run_interactive`'s own terminal check answers first (`cli.run_interactive`): the sentence and `2`, not
/// the interactive entry. `fuzz-cli-07` records that exit for `export`.
#[test]
fn a_bare_word_on_a_pipe_exits_with_the_usage_code() {
    let sandbox = Sandbox::new("bare-word-pipe");
    let output = sandbox.run_with_piped_stdin(&["export"]);
    assert_exit(&output, 2);
    assert_eq!(stderr(&output), TERMINAL_NEEDED);
    assert_eq!(stdout(&output), "");
    assert!(!sandbox.home.join("sessions").exists());
}

/// `freehand help` is a first message, not the `help` subcommand clap would otherwise add.
#[test]
fn help_is_a_first_message_not_a_subcommand() {
    let sandbox = Sandbox::new("help");
    let output = sandbox.run(&["help"]);
    assert_exit(&output, 1);
    assert_eq!(stderr(&output), TERMINAL_NEEDED);
    assert_eq!(stdout(&output), "");
}

/// `--model`'s value is stepped over, so the word after it is still the opener.
#[test]
fn a_value_option_does_not_hide_the_opener() {
    let sandbox = Sandbox::new("value-option");
    let output = sandbox.run(&["--model", "m", "fix it"]);
    assert_exit(&output, 1);
    assert_eq!(stderr(&output), TERMINAL_NEEDED);
}

/// `cli.cmd_gc`: the task given both ways is a usage error, and the message names the opener the way
/// Python's `repr` does.
#[test]
fn giving_the_task_after_print_and_as_a_word_is_a_usage_error() {
    let sandbox = Sandbox::new("task-twice");
    let output = sandbox.run(&["-p", "x", "y"]);
    assert_exit(&output, 2);
    assert!(
        stderr(&output).contains("give the task once: after -p, or as 'y' without -p"),
        "stderr: {}",
        stderr(&output)
    );
    assert_eq!(stdout(&output), "");
}

/// The same conflict when the opener follows another option, which is where a `VALUE_OPTIONS` mistake shows up.
#[test]
fn the_usage_error_names_the_opener_after_other_options() {
    let sandbox = Sandbox::new("task-twice-options");
    let output = sandbox.run(&["--model", "m", "-p", "x", "fix it"]);
    assert_exit(&output, 2);
    assert!(
        stderr(&output).contains("give the task once: after -p, or as 'fix it' without -p"),
        "stderr: {}",
        stderr(&output)
    );
}

// ---------------------------------------------------------------------------------------------------------------------
// The fourteen names (`cli.cmd_doctor.row`, acceptance A-M4-06)

/// The `Commands:` block of `--help`, in order, is upstream's list: `update` is a command and `version` is only
/// the `--version` option.
#[test]
fn the_help_lists_the_fifteen_upstream_commands_in_order() {
    let sandbox = Sandbox::new("help-names");
    let output = sandbox.run(&["--help"]);
    assert_exit(&output, 0);
    let text = stdout(&output);
    let names = commands_section(&text);
    assert_eq!(
        names,
        vec![
            "login", "logout", "status", "models", "sessions", "trace", "skills", "mcp", "acp", "web", "stats",
            "doctor", "gc", "update", "check",
        ],
        "help output:\n{text}"
    );
    assert!(
        !names.iter().any(|name| name == "help"),
        "clap's help subcommand is not upstream"
    );
    assert!(
        !names.iter().any(|name| name == "version"),
        "`version` is not a command upstream"
    );
}

fn commands_section(help: &str) -> Vec<String> {
    let mut lines = help.lines().skip_while(|line| line.trim() != "Commands:");
    lines.next();
    let mut names = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            break;
        }
        if let Some(first) = line.split_whitespace().next() {
            names.push(first.to_string());
        }
    }
    names
}

/// `cli._proxy_display`: version has a long flag only, as argparse declared it without a short one.
#[test]
fn the_version_flag_prints_the_version_and_has_no_short_form() {
    let sandbox = Sandbox::new("version-flag");
    let output = sandbox.run(&["--version"]);
    assert_exit(&output, 0);
    assert_eq!(
        stdout(&output),
        format!("freehand {}\n", freehand_core::PRODUCT_VERSION)
    );
    let output = sandbox.run(&["-V"]);
    assert_exit(&output, 2);

    // `argparse` fires the version action even when an unknown option came before it.
    let output = sandbox.run(&["--days", "mcp list", "--version"]);
    assert_exit(&output, 0);
    assert_eq!(
        stdout(&output),
        format!("freehand {}\n", freehand_core::PRODUCT_VERSION)
    );
    assert_eq!(stderr(&output), "");
}

/// `cli.cmd_stats`: both spellings fork the session; the alias must be on the option surface.
#[test]
fn fork_session_is_an_alias_of_fork() {
    let sandbox = Sandbox::new("fork-alias");
    let output = sandbox.run(&["--help"]);
    assert_exit(&output, 0);
    assert!(stdout(&output).contains("--fork-session"), "{}", stdout(&output));
}

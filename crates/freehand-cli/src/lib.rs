//! The `freehand` command.
//!
//! Ported from `cli.py`, whose command surface is a compatibility contract: scripts call `freehand -p` and parse
//! `--json`, and the desktop shell runs `freehand web --background` and reads the first line. A command that exists
//! upstream but not here breaks someone's script, so the surface is enumerated in full and every arm either works or
//! says plainly that it does not yet.

use std::ffi::OsString;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand};

use freehand_core::PRODUCT_VERSION;

use auth::LoginArgs;

mod acp;
mod auth;
mod diagnostics;
mod headless;
mod live;
mod tui;
mod update;

/// Whether stdin is a terminal: a piped run is headless, whatever else was passed.
fn stdin_is_terminal() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal()
}

/// Python's `sys.stdin.isatty()` on Windows, which is not Rust's [`IsTerminal`]: the C runtime says "yes" for any
/// character device, and `NUL` (what a `DEVNULL` stdin is) is one of them, while `IsTerminal` only recognises a
/// console. `run_interactive` (`cli.run_interactive`) turns on exactly that answer: a pipe gets the "needs a terminal"
/// sentence and exit 2, while a character device goes on into prompt_toolkit and dies there (upstream's recorded
/// exit 1). Reproducing the distinction keeps both recorded exits.
#[cfg(windows)]
fn stdin_is_python_tty() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(kind: u32) -> *mut std::ffi::c_void;
        fn GetFileType(handle: *mut std::ffi::c_void) -> u32;
    }
    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const FILE_TYPE_CHAR: u32 = 0x0002;
    // SAFETY: both calls only read the process's standard-input handle; the handle is never closed here.
    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE);
        !handle.is_null() && handle != (-1isize as *mut std::ffi::c_void) && GetFileType(handle) == FILE_TYPE_CHAR
    }
}

#[cfg(not(windows))]
fn stdin_is_python_tty() -> bool {
    stdin_is_terminal()
}
mod copilot;
mod mcp;
mod service;
mod sessions;
mod skills;
mod trace;
mod usercommands;
mod web;

/// `cli.cmd_stats`: the global `--effort` levels, in argparse's order (the order the error message and `--help` use).
pub const EFFORTS: [&str; 6] = ["none", "low", "medium", "high", "xhigh", "max"];

/// `providers.PROVIDERS`: the four names, in insertion order. The runtime resolves them through
/// `freehand_providers::provider::Provider`; this literal keeps clap's `--provider` choices identical to that table.
pub const PROVIDER_CHOICES: [&str; 4] = ["openai-responses", "openai-chat", "anthropic", "copilot"];

/// `cli.main`: `check --effort` offers three levels, not the global six.
pub const CHECK_EFFORTS: [&str; 3] = ["low", "medium", "high"];

/// `cli.GOOGLE_SERVICES` / `cli.GOOGLE_SERVICES` / `cli.GOOGLE_SERVICES`: the service names the three commands accept, in argparse's
/// declaration order (`KEY_SERVICES` then `GOOGLE_SERVICES`, which is the order the generated usage list has).
const KEY_SERVICE_NAMES: &[&str] = &[
    "openai",
    "anthropic",
    "openrouter",
    "aimlapi",
    "gemini",
    "deepseek",
    "kimi",
    "kimi-cn",
    "qwen",
    "qwen-cn",
    "zai",
    "zhipu",
    "minimax",
    "minimax-cn",
    "xai",
    "groq",
    "mistral",
    "bedrock",
    "bedrock-openai",
    "azure",
    "azure-claude",
];
const GOOGLE_SERVICE_NAMES: &[&str] = &["vertex", "vertex-claude"];

/// `argparse`'s usage value for each service positional, verbatim from the captured 0.1.3 `--help`.
#[allow(dead_code)] // the verbatim argparse usage string, kept beside the choices it documents
const LOGIN_SERVICE_CHOICES: &str = "chatgpt,copilot,openai,anthropic,openrouter,aimlapi,gemini,deepseek,kimi,kimi-cn,qwen,qwen-cn,zai,zhipu,minimax,minimax-cn,xai,groq,mistral,bedrock,bedrock-openai,azure,azure-claude,vertex,vertex-claude";
#[allow(dead_code)]
const LOGOUT_SERVICE_CHOICES: &str = "chatgpt,copilot,openai,anthropic,openrouter,aimlapi,gemini,deepseek,kimi,kimi-cn,qwen,qwen-cn,zai,zhipu,minimax,minimax-cn,xai,groq,mistral,bedrock,bedrock-openai,azure,azure-claude";
#[allow(dead_code)]
const CHECK_SERVICE_CHOICES: &str = "openai,anthropic,openrouter,aimlapi,gemini,deepseek,kimi,kimi-cn,qwen,qwen-cn,zai,zhipu,minimax,minimax-cn,xai,groq,mistral,bedrock,bedrock-openai,azure,azure-claude";

/// `cli.first_message` `VALUE_OPTIONS`: the options whose next word is their value. `first_message` must step over that
/// word, or `freehand --model m "fix it"` would take `m` for the session's opener.
const VALUE_OPTIONS: &[&str] = &[
    "-p",
    "--print",
    "--model",
    "--effort",
    "--provider",
    "--api-base",
    "--api-key-env",
    "--harbor-root",
];

/// `argparse`'s "invalid choice" sentence (`cli.VALUE_OPTIONS` and every `choices=` declaration): the program and the
/// argument name precede it, and the choices are listed the way Python 3.13 prints them (no quotes, `, ` between).
fn invalid_choice(argument: &str, value: &str, choices: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let names: Vec<String> = choices.into_iter().map(|name| name.as_ref().to_string()).collect();
    format!(
        "argument {argument}: invalid choice: {} (choose from {})",
        python_repr(value),
        names.join(", ")
    )
}

/// Print an `argparse`-shaped usage error to standard error and return the exit code `argparse` uses for it (`2`).
fn usage_error(program: &str, message: &str) -> i32 {
    eprintln!("{program}: error: {message}");
    2
}

/// `freehand --help`'s usage block, byte for byte as Python 3.13's `argparse` wraps it (`cli.cmd_gc`).
///
/// `argparse` prints this block before every error it raises, including a bad `choices=` value; this port rejects
/// those itself after clap has parsed, so the block has to be printed explicitly to keep the two streams equal.
const ROOT_USAGE: &str = "usage: freehand [-h] [--version] [-p TASK] [--json] [-c] [--resume [SESSION]]
                [--fork] [--model SESSION_MODEL]
                [--effort {none,low,medium,high,xhigh,max}]
                [--provider {openai-responses,openai-chat,anthropic,copilot}]
                [--api-base API_BASE] [--api-key-env API_KEY_ENV]
                {login,logout,status,models,sessions,trace,skills,mcp,acp,web,stats,doctor,gc,update,check} ...";

/// [`usage_error`] for the two global `choices=` flags: `argparse`'s usage block, then its error line.
fn root_choice_error(message: &str) -> i32 {
    eprintln!("{ROOT_USAGE}");
    usage_error("freehand", message)
}

/// `--version`, `-h/--help` and every parse error travel through clap; the scan keeps `argparse`'s precedence for
/// `--version` after an unknown option.
fn version_requested(argv: &[OsString], commands: &[String]) -> bool {
    let mut i = 0;
    while i < argv.len() {
        let owned = argv[i].to_string_lossy();
        let arg: &str = &owned;
        if arg == "--" || arg == "--help" || arg == "-h" {
            return false;
        }
        if arg == "--version" {
            return true;
        }
        if arg.starts_with('-') {
            i += if VALUE_OPTIONS.contains(&arg) { 2 } else { 1 };
            if arg == "--resume" && i < argv.len() {
                let next = argv[i].to_string_lossy();
                let next: &str = &next;
                if !next.starts_with('-') && !commands.iter().any(|command| command == next) {
                    i += 1;
                }
            }
            continue;
        }
        if commands.iter().any(|command| command == arg) {
            return false;
        }
        // An opener was lifted by `first_message` before this scan; any later bare word is a value or a command
        // argument, never another top-level flag upstream would act on.
        return false;
    }
    false
}

/// The command line as `freehand --help` shows it.
#[derive(Debug, Parser)]
#[command(
    name = "freehand",
    // `cli.cmd_gc` prints `__version__`; the workspace package now carries the same 0.1.3, and the runtime
    // constant stays the single source so `CARGO_PKG_VERSION` and `--version` cannot drift apart.
    version = PRODUCT_VERSION,
    about = "An agent harness that leaves the decisions to the model. Run without a command for an interactive session in the current directory.",
    // `cli.py`'s argparse has neither of these, and either one would put a word on the command surface upstream
    // does not have: `freehand help` is a first message there, and version has only the long flag.
    disable_help_subcommand = true,
    disable_version_flag = true
)]
pub struct Cli {
    /// show program's version number and exit
    #[arg(long, action = clap::ArgAction::Version)]
    pub version: (),

    /// run TASK without the interactive UI; activity goes to stderr, the final summary to stdout. `-p -` reads TASK from standard input
    #[arg(short = 'p', long = "print", value_name = "TASK")]
    pub task: Option<String>,

    /// with -p: print one JSON event per line on stdout (text, tool_start, tool_end, context_edit, ..., then result)
    #[arg(long)]
    pub json: bool,

    /// continue the most recent session in this directory (with -p: TASK is its next message)
    #[arg(short = 'c', long = "continue")]
    pub continue_: bool,

    /// resume a session by ID, or pick one from this directory
    #[arg(long, value_name = "SESSION", num_args = 0..=1, default_missing_value = "")]
    pub resume: Option<String>,

    /// with --resume or -c: go on in a copy of the session, leaving it as it was
    #[arg(long, visible_alias = "fork-session")]
    pub fork: bool,

    /// model for this session
    #[arg(long, value_name = "SESSION_MODEL")]
    pub model: Option<String>,

    /// reasoning effort for this session, among those the model takes (none: thinking off)
    #[arg(long, value_name = "{none,low,medium,high,xhigh,max}")]
    pub effort: Option<String>,

    /// the model API: OpenAI Responses (default; ChatGPT sign-in or OPENAI_API_KEY), Anthropic (ANTHROPIC_API_KEY), Copilot (official SDK), or OpenAI-compatible Chat Completions (--api-base)
    #[arg(long, value_name = "{openai-responses,openai-chat,anthropic,copilot}")]
    pub provider: Option<String>,

    /// API base URL, e.g. https://openrouter.ai/api/v1 for --provider openai-chat
    #[arg(long, value_name = "API_BASE")]
    pub api_base: Option<String>,

    /// environment variable that holds the API key
    #[arg(long, value_name = "API_KEY_ENV")]
    pub api_key_env: Option<String>,

    /// run a headless task inside this existing session directory (Harbor/container harnesses)
    #[arg(long = "harbor-root", value_name = "DIR", num_args = 1, hide = true)]
    pub harbor_root: Option<String>,

    /// Internal: the child half of `freehand web --background` (it writes `web.json` and serves); not for people.
    #[arg(long, global = true, hide = true)]
    pub serve: bool,

    #[command(subcommand)]
    pub command: Option<Command>,

    /// The interactive session's opener, lifted off argv before clap sees it (`cli.cmd_check`). clap never parses
    /// this; it is a seam for the interactive entry and is not a headless task.
    #[arg(skip)]
    pub first_message: Option<String>,
}

/// The fourteen top-level commands of `cli.py`.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Continue with ChatGPT (your ChatGPT plan), or save an API key: `login openai`, `login anthropic`, or sign in with `login copilot`
    Login {
        /// chatgpt (the default) signs in through the browser; openai and anthropic ask for an API key; vertex and vertex-claude use the Google Cloud sign-in
        #[arg(value_name = "SERVICE")]
        service: Option<String>,
        /// save a key under this variable's name instead, for a gateway or another service that config.json names with "api_key_env"
        #[arg(long = "key-env", value_name = "NAME")]
        key_env: Option<String>,
        /// make this the provider of new sessions
        #[arg(long = "default")]
        default: bool,
        /// the region of a regional service (bedrock: default AWS_REGION or us-east-1)
        #[arg(long, value_name = "REGION")]
        region: Option<String>,
        /// the resource name in an Azure service's address (azure, azure-claude)
        #[arg(long, value_name = "RESOURCE")]
        resource: Option<String>,
        /// the deployment name an Azure service calls the model by
        #[arg(long, value_name = "DEPLOYMENT")]
        deployment: Option<String>,
        /// the Google Cloud project of a Vertex AI service (default GOOGLE_CLOUD_PROJECT)
        #[arg(long, value_name = "PROJECT")]
        project: Option<String>,
        /// register another ChatGPT account
        #[arg(long = "new-account")]
        new_account: bool,
        /// local callback port (default 1455)
        #[arg(long, value_name = "PORT", default_value_t = auth::DEFAULT_PORT)]
        port: u16,
        /// print the sign-in link instead of opening a browser
        #[arg(long = "no-browser")]
        no_browser: bool,
        /// copilot: agree, without being asked, that the GitHub sign-in is kept in a file under Freehand's home instead of the system keychain
        #[arg(long = "allow-plaintext")]
        allow_plaintext: bool,
    },
    /// revoke and remove the ChatGPT sign-in, or remove a saved API key
    Logout {
        #[arg(value_name = "SERVICE")]
        service: Option<String>,
        /// remove the key saved under this variable's name
        #[arg(long = "key-env", value_name = "NAME")]
        key_env: Option<String>,
    },
    /// show the sign-in and which API keys are there
    Status,
    /// list the models you can use, or sync pricing/context windows
    Models {
        /// default: the provider of new sessions
        #[arg(long, value_name = "{openai-responses,openai-chat,anthropic,copilot}")]
        provider: Option<String>,
        /// refresh models.json context windows and pricing from the model catalog (models.dev)
        #[arg(long)]
        sync: bool,
        /// override the catalog JSON URL for --sync
        #[arg(long = "catalog-url", value_name = "CATALOG_URL")]
        catalog_url: Option<String>,
    },
    /// list, export or delete sessions
    Sessions {
        #[command(flatten)]
        flags: SessionsFlags,
        #[command(subcommand)]
        action: Option<SessionsCommand>,
    },
    /// what each model call of a session was sent and got back
    Trace {
        /// session ID (a unique prefix; default: the latest session here)
        #[arg(value_name = "ID")]
        id: Option<String>,
        /// print request N exactly as it was sent (JSON)
        #[arg(long, value_name = "REQUEST")]
        request: Option<String>,
        /// rebuild every request and check it against its hash
        #[arg(long)]
        verify: bool,
        /// --request: write to this file instead of stdout
        #[arg(short = 'o', long = "output", value_name = "OUTPUT")]
        output: Option<String>,
    },
    /// list the skills a session here is told about
    Skills,
    /// MCP servers: list, add, remove; `tools` and `call` reach one from a command
    Mcp {
        // Optional: the command on its own lists the servers, the way upstream's parser defaults it.
        #[command(subcommand)]
        action: Option<McpAction>,
    },
    /// ACP v1 agent over stdio for editors and other clients
    Acp,
    /// the interface in a browser window, served to this machine only
    Web {
        /// port on 127.0.0.1 (default: any free one)
        #[arg(long, value_name = "PORT", default_value_t = 0)]
        port: u16,
        /// print the address instead of opening a browser
        #[arg(long = "no-open")]
        no_open: bool,
        /// for the desktop app: use the server running in the background, or start one that outlives the app, and print its address as one JSON line
        #[arg(long)]
        background: bool,
        /// the background server itself (`cli.main`, hidden there too)
        #[arg(long, hide = true)]
        daemon: bool,
        /// print the address as one JSON line and open nothing (what the desktop app uses)
        #[arg(long)]
        json: bool,
        /// Local extension, not in upstream: stop the background server named in `web.json`. Kept hidden so the
        /// visible command surface stays upstream's.
        #[arg(long, hide = true)]
        stop: bool,
    },
    /// token use: Freehand, and Codex and Claude Code from their local logs
    Stats {
        /// period in days (default 7)
        #[arg(long, value_name = "DAYS", default_value_t = 7.0)]
        days: f64,
        /// one row per tool and model
        #[arg(long = "by-model")]
        by_model: bool,
    },
    /// offline environment and security self-check (no API calls)
    Doctor,
    /// reclaim disk space under ~/.freehand (old trash, orphan traces, snapshots)
    Gc {
        /// clean trash and outputs older than this many days (default 30)
        #[arg(long, value_name = "DAYS", default_value_t = 30.0)]
        days: f64,
        /// show what would be removed without deleting anything
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
    /// upgrade Freehand with the tool that installed it (uv, pipx or pip)
    Update,
    /// live check of a provider or sign-in with a tiny agent run
    Check {
        /// service preset (e.g. gemini, deepseek)
        #[arg(value_name = "SERVICE")]
        service: Option<String>,
        #[arg(long, value_name = "{openai-responses,openai-chat,anthropic,copilot}")]
        provider: Option<String>,
        /// API base URL
        #[arg(long, value_name = "API_BASE")]
        api_base: Option<String>,
        /// environment variable holding the API key
        #[arg(long, value_name = "API_KEY_ENV")]
        api_key_env: Option<String>,
        /// model slug (default: preset model, or gpt-6.1-sol on ChatGPT)
        #[arg(long, value_name = "MODEL")]
        model: Option<String>,
        /// reasoning effort (default low)
        #[arg(long, value_name = "{low,medium,high}", default_value = "low")]
        effort: String,
    },
}

/// The flags `sessions`' three actions read (`cli.main`).
#[derive(Debug, Clone, Default)]
pub struct SessionsArgs {
    pub action: Option<String>,
    pub id: Option<String>,
    pub all: bool,
    pub limit: usize,
    pub output: Option<String>,
    pub html: bool,
    pub yes: bool,
}

/// What `check` reads (`cli.main`).
#[derive(Debug, Clone)]
pub struct CheckArgs {
    pub service: Option<String>,
    pub provider: Option<String>,
    pub api_base: Option<String>,
    pub api_key_env: Option<String>,
    pub model: Option<String>,
    pub effort: String,
}

/// The three `sessions` actions (`cli.main`: `action` positional, `choices=["list", "export", "rm"]`,
/// default `list`). Clap models the choices as subcommands so its help prints the command table the way
/// `argparse`'s positional-metavar screen does; the flags stay on the parent (`global`) because upstream accepts
/// them before or after the action.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct SessionsFlags {
    /// list sessions from every directory
    #[arg(long, global = true)]
    pub all: bool,
    #[arg(long, global = true, value_name = "LIMIT", default_value_t = 30)]
    pub limit: usize,
    /// export: write to this file instead of stdout (.html for a web page)
    #[arg(short = 'o', long = "output", global = true, value_name = "OUTPUT")]
    pub output: Option<String>,
    /// export: a self-contained web page instead of Markdown
    #[arg(long, global = true)]
    pub html: bool,
    /// rm: do not ask
    #[arg(short = 'y', long = "yes", global = true)]
    pub yes: bool,
}

/// The three action names of `sessions` (`cli.main`); the work is [`sessions::run`]'s.
#[derive(Debug, Subcommand)]
pub enum SessionsCommand {
    /// list the sessions
    List {
        /// session ID (a unique prefix is enough)
        #[arg(value_name = "ID")]
        id: Option<String>,
    },
    /// export a session as Markdown or a web page
    Export {
        /// session ID (a unique prefix is enough)
        #[arg(value_name = "ID")]
        id: Option<String>,
    },
    /// delete a session
    Rm {
        /// session ID (a unique prefix is enough)
        #[arg(value_name = "ID")]
        id: Option<String>,
    },
}

/// The action and ID a [`Command::Sessions`] run asked for: clap's subcommand, or `list` for a bare `sessions`.
fn sessions_choice(action: Option<SessionsCommand>) -> (Option<String>, Option<String>) {
    let (name, id) = match action {
        None => ("list", None),
        Some(SessionsCommand::List { id }) => ("list", id),
        Some(SessionsCommand::Export { id }) => ("export", id),
        Some(SessionsCommand::Rm { id }) => ("rm", id),
    };
    (Some(name.to_string()), id)
}

/// `mcp`'s six actions (`cli.main`). The shapes are the upstream flags, not a convenience subset: a server is
/// started either by a command (which may have arguments, so `--` hands the rest over untouched) or by a URL, and
/// `call` takes its JSON from the third positional or from standard input when that positional is `-`.
#[derive(Debug, Subcommand)]
pub enum McpAction {
    /// the servers in config.json
    List,
    /// add a server: `add NAME -- COMMAND [ARGS...]` or `add NAME --url URL`
    Add {
        #[arg(value_name = "NAME")]
        name: String,
        /// a server reached over HTTP
        #[arg(long, value_name = "URL")]
        url: Option<String>,
        /// a header for --url; ${VAR} is taken from the environment at each call; may be repeated
        #[arg(long = "header", value_name = "NAME=VALUE")]
        header: Vec<String>,
        /// a variable for the server's process; ${VAR} is taken from the environment at each call; may be repeated
        #[arg(long = "env", value_name = "NAME=VALUE")]
        env: Vec<String>,
        /// keep a stdio server running in the background across calls (idle timeout 5 min)
        #[arg(long)]
        persistent: bool,
        /// after `--`: the command that starts the server
        #[arg(
            value_name = "COMMAND",
            num_args = 0..,
            trailing_var_arg = true,
            allow_hyphen_values = true
        )]
        argv: Vec<String>,
    },
    /// remove a server
    Remove {
        #[arg(value_name = "NAME")]
        name: String,
    },
    /// ==SUPPRESS==
    #[command(name = "_daemon")]
    Daemon {
        #[arg(value_name = "NAME")]
        name: String,
    },
    /// a server's tools; with a tool's name, its description and input schema
    Tools {
        #[arg(value_name = "NAME")]
        name: String,
        #[arg(value_name = "TOOL")]
        tool: Option<String>,
        /// every tool with its schema, as JSON
        #[arg(long)]
        json: bool,
        /// seconds to wait for the server (default 120)
        #[arg(long, value_name = "TIMEOUT", default_value_t = 120.0)]
        timeout: f64,
    },
    /// call a tool: `call NAME TOOL '{"key": "value"}'` (`-` reads the JSON from stdin)
    Call {
        #[arg(value_name = "NAME")]
        name: String,
        #[arg(value_name = "TOOL")]
        tool: String,
        /// the arguments as JSON; `-` reads them from standard input
        #[arg(value_name = "ARGUMENTS", default_value = "{}", allow_hyphen_values = true)]
        arguments: String,
        /// the arguments as JSON, as a flag rather than a positional
        #[arg(long = "args", value_name = "JSON")]
        args: Option<String>,
        /// seconds to wait for the server (default 120)
        #[arg(long, value_name = "TIMEOUT", default_value_t = 120.0)]
        timeout: f64,
    },
}

/// Run the core CLI under a fresh Tokio runtime and return its process exit code.
///
/// `freehand-rs.exe` (the unified runtime shipped by the installer) calls this in-process; the `freehand` binary
/// is a thin wrapper around it for development, tests, parity and upstream comparison.
pub fn main_entry() -> u8 {
    main_entry_with(std::env::args_os().skip(1).collect())
}

/// Run the core CLI on explicit arguments (without argv[0]) under a fresh Tokio runtime; returns the exit code.
pub fn main_entry_with(args: Vec<OsString>) -> u8 {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("the core runtime")
        .block_on(run_cli(args))
}

/// Run the core CLI with explicit arguments (without argv[0]); returns the process exit code.
pub async fn run_cli(args: Vec<OsString>) -> u8 {
    // `cli.main`: the opener is taken off argv *before* parsing, so clap never sees a bare word it would
    // reject as an unknown subcommand.
    let commands = command_names();
    let (rest, opener) = first_message(args, &commands);
    if version_requested(&rest, &commands) {
        println!("freehand {PRODUCT_VERSION}");
        return 0;
    }
    let mut cli = match Cli::try_parse_from(std::iter::once(OsString::from("freehand")).chain(rest)) {
        Ok(cli) => cli,
        Err(error) => {
            // `--help` and `--version` travel back through the same channel; clap says which by not asking for
            // stderr. Their exit code stays 0, every parse error's 2.
            let code = if error.use_stderr() { 2 } else { 0 };
            let _ = error.print();
            return code;
        }
    };
    cli.first_message = opener;
    // `cli.main`: the task was given twice (`-p` and a bare word). This is a usage error before anything
    // reads settings, so a broken `config.json` cannot mask it with a different message.
    if let (Some(opener), Some(_)) = (cli.first_message.as_deref(), cli.task.as_deref()) {
        let mut command = Cli::command();
        let message = format!("give the task once: after -p, or as {} without -p", python_repr(opener));
        let _ = command.error(ErrorKind::ArgumentConflict, message).print();
        return 2;
    }
    let code = match run(cli).await {
        Ok(code) => code,
        Err(message) => {
            eprintln!("{message}");
            1
        }
    };
    code as u8
}

/// Whether `name` is one of the core CLI's subcommands (`web`, `sessions`, `login`, ... — hidden ones included).
pub fn is_subcommand(name: &str) -> bool {
    Cli::command()
        .get_subcommands()
        .any(|command| command.get_name() == name)
}

/// Whether the core CLI reads `args` (without argv[0]) as a task run — interactive, `-p`, or a bare opener — rather
/// than as a subcommand.
///
/// Global options may come before the subcommand (`--json sessions`), so the scan stops at the first word that is
/// not an option; value-taking options are stepped over exactly as `first_message` steps over them. `--resume`'s
/// optional session ID is skipped only when it cannot be a subcommand, the same way `first_message` treats it.
pub fn is_task_invocation(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            return true;
        }
        if arg.starts_with('-') {
            // A help/version request is not a task (C7): `--json --help` must reach the core CLI instead of being
            // stopped by a cooling-down routing pool. The next word of a value option is never reached here.
            if matches!(arg, "--help" | "-h" | "--version" | "-V") {
                return false;
            }
            i += if VALUE_OPTIONS.contains(&arg) { 2 } else { 1 };
            if arg == "--resume" && i < args.len() {
                let next = args[i].as_str();
                if !next.starts_with('-') && !is_subcommand(next) {
                    i += 1;
                }
            }
            continue;
        }
        return !is_subcommand(arg);
    }
    true
}

/// Save an API key for `env_name` into `auth.json` without the interactive `login` prompt.
///
/// `freehand login <service> --key-env <env_name>` with the key on stdin writes exactly this through `Store`;
/// `freehand-rs --setup` calls it in-process, so setting up keys needs no separate `freehand.exe`.
pub fn save_api_key_for(env_name: &str, key: &str) -> Result<(), String> {
    auth::Store::new()
        .set_api_key(env_name, Some(key))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// The subcommand names `first_message` must not lift out of argv. Taken from clap rather than a second hand-written
/// list, so the set cannot drift from what actually parses; `help` is clap's own addition and upstream has none.
fn command_names() -> Vec<String> {
    Cli::command()
        .get_subcommands()
        .filter(|command| !command.is_hide_set())
        .filter(|command| command.get_name() != "help")
        .map(|command| command.get_name().to_string())
        .collect()
}

/// `cli.first_message` `first_message`: a first word that is not a subcommand is the interactive session's first
/// message, and is removed from argv (only that one word).
fn first_message(argv: Vec<OsString>, commands: &[String]) -> (Vec<OsString>, Option<String>) {
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].to_string_lossy().into_owned();
        if arg == "--" {
            // `cli.first_message`: everything after `--` belongs to whatever command took the `--`; scan nothing.
            return (argv, None);
        }
        if arg.starts_with('-') {
            // `cli.first_message`: a value option's next word is its value, not a candidate message. Membership, not
            // a prefix test: `--model=m` is not in the set upstream either.
            i += if VALUE_OPTIONS.contains(&arg.as_str()) { 2 } else { 1 };
            if arg == "--resume" && i < argv.len() {
                let next = argv[i].to_string_lossy();
                if !next.starts_with('-') && !commands.iter().any(|command| command == next.as_ref()) {
                    // `--resume`'s optional session ID, but only when it cannot be a subcommand.
                    i += 1;
                }
            }
            continue;
        }
        if commands.iter().any(|command| command == &arg) {
            // A subcommand takes the rest of argv; there is no opener to extract.
            return (argv, None);
        }
        let message = arg;
        let mut rest = argv;
        rest.remove(i);
        return (rest, Some(message));
    }
    (argv, None)
}

/// Python's `repr` for the strings that reach the `give the task once` message: single quotes unless the word
/// contains one and no double quote, with the escapes Python would emit. Non-ASCII is left as is, which differs
/// from `repr` only for unprintable code points.
fn python_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch == quote => {
                out.push('\\');
                out.push(ch);
            }
            ch => out.push(ch),
        }
    }
    out.push(quote);
    out
}

async fn run(cli: Cli) -> Result<i32, String> {
    // The hidden `--serve` is how `--background` starts its child: same executable, no visible command.
    if cli.serve {
        return web::serve_child().await;
    }
    // `cli.main`: the settings are read before any command but `web`, and a broken file stops the run with
    // its own message and `2`. Commands that only read display data do the same upstream.
    if cli.command.is_some() && !matches!(cli.command, Some(Command::Web { .. })) {
        if let Err(message) = read_settings_problem() {
            eprintln!("{message}");
            return Ok(2);
        }
    }
    // `cli.cmd_stats`: the two global choices, rejected the way argparse rejects them (exit 2, its sentence).
    if let Some(effort) = cli.effort.as_deref() {
        if !EFFORTS.contains(&effort) {
            return Ok(root_choice_error(&invalid_choice("--effort", effort, EFFORTS)));
        }
    }
    if let Some(provider) = cli.provider.as_deref() {
        if !PROVIDER_CHOICES.contains(&provider) {
            return Ok(root_choice_error(&invalid_choice(
                "--provider",
                provider,
                PROVIDER_CHOICES,
            )));
        }
    }
    match cli.command {
        Some(Command::Sessions { flags, action }) => {
            let (action, id) = sessions_choice(action);
            sessions::run(SessionsArgs {
                action,
                id,
                all: flags.all,
                limit: flags.limit,
                output: flags.output,
                html: flags.html,
                yes: flags.yes,
            })
        }
        Some(Command::Models {
            provider,
            sync,
            catalog_url,
        }) => {
            if let Some(provider) = provider.as_deref() {
                if !PROVIDER_CHOICES.contains(&provider) {
                    return Ok(usage_error(
                        "freehand models",
                        &invalid_choice("--provider", provider, PROVIDER_CHOICES),
                    ));
                }
            }
            diagnostics::models(provider, sync, catalog_url)
        }
        Some(Command::Doctor) => diagnostics::doctor(),
        Some(Command::Check {
            service,
            provider,
            api_base,
            api_key_env,
            model,
            effort,
        }) => {
            let known: Vec<&str> = KEY_SERVICE_NAMES
                .iter()
                .chain(GOOGLE_SERVICE_NAMES.iter())
                .copied()
                .collect();
            if let Some(service) = service.as_deref() {
                if !known.contains(&service) {
                    return Ok(usage_error(
                        "freehand check",
                        &invalid_choice("service", service, KEY_SERVICE_NAMES.iter().copied()),
                    ));
                }
            }
            if let Some(provider) = provider.as_deref() {
                if !PROVIDER_CHOICES.contains(&provider) {
                    return Ok(usage_error(
                        "freehand check",
                        &invalid_choice("--provider", provider, PROVIDER_CHOICES),
                    ));
                }
            }
            if !CHECK_EFFORTS.contains(&effort.as_str()) {
                return Ok(usage_error(
                    "freehand check",
                    &invalid_choice("--effort", &effort, CHECK_EFFORTS),
                ));
            }
            diagnostics::check(CheckArgs {
                service,
                provider,
                api_base,
                api_key_env,
                model,
                effort,
            })
            .await
        }
        Some(Command::Gc { days, dry_run }) => diagnostics::gc(days, dry_run),
        Some(Command::Stats { days, by_model }) => diagnostics::stats(days, by_model),
        Some(Command::Skills) => skills::run(),
        Some(Command::Mcp { action }) => mcp::run(action.unwrap_or(McpAction::List)),
        Some(Command::Trace {
            id,
            request,
            verify,
            output,
        }) => trace::run(id, request, verify, output),
        Some(Command::Status) => auth::status(),
        Some(Command::Login {
            service,
            key_env,
            default,
            region,
            resource,
            deployment,
            project,
            new_account,
            port,
            no_browser,
            allow_plaintext,
        }) => {
            if let Some(service) = service.as_deref() {
                let mut names: Vec<&str> = vec!["chatgpt", "copilot"];
                names.extend(KEY_SERVICE_NAMES.iter().copied());
                names.extend(GOOGLE_SERVICE_NAMES.iter().copied());
                if !names.contains(&service) {
                    return Ok(usage_error(
                        "freehand login",
                        &invalid_choice("service", service, names),
                    ));
                }
            }
            let args = LoginArgs {
                service,
                key_env,
                default,
                region,
                resource,
                deployment,
                project,
                new_account,
                port,
                no_browser,
                allow_plaintext,
            };
            // The sign-in waits on a browser for up to ten minutes (`oauth.py`'s timeout) and on a key prompt for as
            // long as the person takes; it is synchronous on purpose, so it belongs on the blocking pool, not on an
            // async worker thread.
            tokio::task::spawn_blocking(move || auth::login(&args))
                .await
                .map_err(|error| format!("the sign-in task panicked: {error}"))?
        }
        Some(Command::Logout { service, key_env }) => {
            if let Some(service) = service.as_deref() {
                let mut names: Vec<&str> = vec!["chatgpt", "copilot"];
                names.extend(KEY_SERVICE_NAMES.iter().copied());
                if !names.contains(&service) {
                    return Ok(usage_error(
                        "freehand logout",
                        &invalid_choice("service", service, names),
                    ));
                }
            }
            auth::logout(service.as_deref(), key_env.as_deref())
        }
        Some(Command::Web {
            port,
            no_open,
            background,
            daemon,
            json,
            stop,
        }) => web::run(port, no_open, background, daemon, json, stop).await,
        Some(Command::Acp) => {
            // ACP owns stdin/stdout and builds its own runtime per prompt; run it off the CLI's async runtime.
            match std::thread::spawn(|| acp::run(serde_json::Map::new())).join() {
                Ok(result) => result,
                Err(_) => Err("the ACP server thread panicked".to_string()),
            }
        }
        Some(Command::Update) => {
            // The installer waits on a child process for as long as the installer takes; `update.rs` is synchronous
            // on purpose (`cli._dir_bytes`), so it runs on the blocking pool instead of parking an async worker.
            tokio::task::spawn_blocking(update::run)
                .await
                .map_err(|error| format!("the update task panicked: {error}"))?
        }
        None => {
            // `cli.main`: the model/effort/provider checks run before anything reads settings, and a headless
            // or interactive run follows.
            let overrides = interactive_overrides(&cli);
            // `cli.main`: Chat Completions has no address of its own, so both must be given.
            if cli.provider.as_deref() == Some("openai-chat")
                && !(cli.api_base.as_deref().is_some_and(|value| !value.is_empty())
                    && cli.model.as_deref().is_some_and(|value| !value.is_empty()))
            {
                eprintln!(
                    "--provider openai-chat needs --api-base and --model (for example --api-base https://openrouter.ai/api/v1 --model <model id> --api-key-env OPENROUTER_API_KEY)."
                );
                return Ok(2);
            }
            let cwd =
                std::env::current_dir().map_err(|error| format!("could not read the working directory: {error}"))?;
            if let Some(effort) = cli.effort.as_deref() {
                // `cli.main`: only for a session this run would start; a resumed session keeps its own.
                if !(cli.continue_ || cli.resume.is_some()) {
                    if let Some(problem) = headless::effort_problem(&cwd, &overrides) {
                        let _ = effort;
                        eprintln!("{problem}");
                        return Ok(2);
                    }
                }
            }
            // `cli.run_interactive`: `first_message` lifts a bare opener out of argv and `run_interactive` opens with
            // `if not sys.stdin.isatty(): … return 2` (`cli.run_interactive`). A pipe is exactly that branch, so a bare
            // word on a pipe is the sentence and `2` — the same answer `headless::run` gives for a missing task.
            // A character device (`NUL` from `Stdio::null()`, or a console) is `isatty() == True` upstream, so the
            // interactive entry goes on into prompt_toolkit and dies there: the recorded upstream exit is `1`.
            // This build has no console to start, so it prints the same sentence and keeps that exit code.
            if cli.task.is_some() || cli.json || !stdin_is_python_tty() {
                return headless::run(headless::Options {
                    task: cli.task,
                    json: cli.json,
                    model: cli.model,
                    effort: cli.effort,
                    provider: cli.provider,
                    api_base: cli.api_base,
                    api_key_env: cli.api_key_env,
                    session_dir: cli.harbor_root.map(std::path::PathBuf::from),
                    cont: cli.continue_,
                    resume: cli.resume,
                    fork: cli.fork,
                })
                .await;
            }
            if !stdin_is_terminal() {
                // No console output to draw an interactive session on: stop before creating a session, with the
                // exit code the failing upstream interactive entry produces.
                eprintln!("{}", headless::TERMINAL_NEEDED);
                return Ok(1);
            }
            // `run_interactive` (`cli.run_interactive`): the terminal check already happened above, so this is the
            // interactive session itself. `cli.first_message` is what `first_message` lifted out of argv.
            tui::run_interactive(
                &cwd,
                &live::StartOptions {
                    first: cli.first_message,
                    resume: cli.resume,
                    cont: cli.continue_,
                    fork: cli.fork,
                    overrides,
                },
            )
        }
    }
}

/// `cli.main`: `session.read_settings()` raises `SettingsError` for a `config.json` that cannot be used, and
/// the command stops with `2` rather than going on with the defaults (and writing over the file).
fn read_settings_problem() -> Result<(), String> {
    let path = freehand_session::paths::settings_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("{} cannot be read ({error}).", path.display())),
    };
    let data: serde_json::Value = match serde_json::from_str(&text) {
        Ok(data) => data,
        Err(error) => {
            return Err(format!(
            "{} is not valid JSON (line {}, column {}: {}). Fix it, or move the file away to start from the defaults.",
            path.display(),
            error.line(),
            error.column(),
            error
        ))
        }
    };
    if !data.is_object() {
        return Err(format!(
            "{} must hold a JSON object ({{...}}), not {}. Fix it, or move the file away to start from the defaults.",
            path.display(),
            py_type_name(&data)
        ));
    }
    Ok(())
}

fn py_type_name(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "NoneType",
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(number) if number.is_f64() => "float",
        serde_json::Value::Number(_) => "int",
        serde_json::Value::String(_) => "str",
        serde_json::Value::Array(_) => "list",
        serde_json::Value::Object(_) => "dict",
    }
}

/// The five `--model/--effort/--provider/--api-base/--api-key-env` values as `config.json` spells them, keeping only
/// the ones actually given (`cli.main`: `if v`, so `--api-base ""` is dropped).
fn interactive_overrides(cli: &Cli) -> serde_json::Map<String, serde_json::Value> {
    let mut overrides = serde_json::Map::new();
    let mut put = |key: &str, value: &Option<String>| {
        if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
            overrides.insert(key.to_string(), serde_json::Value::String(value.clone()));
        }
    };
    put("model", &cli.model);
    put("reasoning_effort", &cli.effort);
    put("provider", &cli.provider);
    put("api_base", &cli.api_base);
    put("api_key_env", &cli.api_key_env);
    overrides
}

#[cfg(test)]
#[allow(dead_code)] // the command-surface table reads it; kept beside the enum it names
fn command_name(command: &Command) -> &'static str {
    match command {
        Command::Login { .. } => "login",
        Command::Logout { .. } => "logout",
        Command::Status => "status",
        Command::Models { .. } => "models",
        Command::Sessions { .. } => "sessions",
        Command::Trace { .. } => "trace",
        Command::Skills => "skills",
        Command::Mcp { .. } => "mcp",
        Command::Web { .. } => "web",
        Command::Stats { .. } => "stats",
        Command::Doctor => "doctor",
        Command::Gc { .. } => "gc",
        Command::Acp => "acp",
        Command::Update => "update",
        Command::Check { .. } => "check",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cli.cmd_gc`: the fourteen command names are the compatibility surface, so they are pinned here.
    #[test]
    fn every_command_keeps_its_upstream_name() {
        let commands = vec![
            "login", "logout", "status", "models", "sessions", "trace", "skills", "mcp", "acp", "web", "stats",
            "doctor", "gc", "update", "check",
        ];
        assert_eq!(command_names(), commands);
    }

    /// `first_message` (`cli.first_message`) and the six cases upstream pinned in `test_fullscreen.test_a_task_after_freehand_is_the_first_message`.
    #[test]
    fn a_first_word_that_is_not_a_command_becomes_the_opener() {
        let commands = command_names();
        let cases: Vec<(Vec<&str>, Vec<&str>, Option<&str>)> = vec![
            (vec!["fix it"], vec![], Some("fix it")),
            (vec!["--model", "m", "fix it"], vec!["--model", "m"], Some("fix it")),
            (vec!["-c", "go on"], vec!["-c"], Some("go on")),
            (vec!["sessions", "--all"], vec!["sessions", "--all"], None),
            (vec!["--resume", "2026"], vec!["--resume", "2026"], None),
            (vec!["-p", "task"], vec!["-p", "task"], None),
            // `--resume`'s optional id is only eaten when it cannot be a command.
            (vec!["--resume", "sessions"], vec!["--resume", "sessions"], None),
            // `--model=m` is not in `VALUE_OPTIONS`, so only the flag is stepped over.
            (vec!["--model=m", "fix it"], vec!["--model=m"], Some("fix it")),
            // `--` stops the scan; nothing is removed.
            (vec!["--", "fix it"], vec!["--", "fix it"], None),
            // Everything is an option: no opener.
            (vec!["--json"], vec!["--json"], None),
        ];
        for (argv, expected_rest, expected_first) in cases {
            let argv: Vec<OsString> = argv.into_iter().map(OsString::from).collect();
            let (rest, first) = first_message(argv.clone(), &commands);
            assert_eq!(
                rest,
                expected_rest.into_iter().map(OsString::from).collect::<Vec<_>>(),
                "rest for {argv:?}"
            );
            assert_eq!(first.as_deref(), expected_first, "first for {argv:?}");
        }
    }

    /// `freehand help` is a first message upstream; clap's own `help` subcommand must not leak into the contract.
    #[test]
    fn the_command_set_is_the_fourteen_upstream_names() {
        assert_eq!(
            command_names(),
            vec![
                "login", "logout", "status", "models", "sessions", "trace", "skills", "mcp", "acp", "web", "stats",
                "doctor", "gc", "update", "check",
            ]
        );
    }

    #[test]
    fn version_is_acted_on_before_unknown_options_are_reported() {
        let commands = command_names();
        let argv = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(version_requested(&argv(&["--version"]), &commands));
        assert!(version_requested(&argv(&["--days", "--version"]), &commands));
        assert!(!version_requested(&argv(&["-p", "--version"]), &commands));
        assert!(!version_requested(&argv(&["--model", "--version"]), &commands));
        assert!(!version_requested(&argv(&["doctor", "--version"]), &commands));
        assert!(!version_requested(&argv(&["--", "--version"]), &commands));
        assert!(!version_requested(&argv(&["--help", "--version"]), &commands));
    }

    #[test]
    fn fork_session_parses_as_the_fork_flag() {
        let cli = Cli::try_parse_from(["freehand", "--fork-session"]).unwrap();
        assert!(cli.fork);
    }

    #[test]
    fn a_message_in_the_usage_error_is_quoted_the_way_python_repr_quotes_it() {
        assert_eq!(python_repr("y"), "'y'");
        assert_eq!(python_repr("fix it"), "'fix it'");
        assert_eq!(python_repr("don't"), "\"don't\"");
        assert_eq!(python_repr("line\nbreak"), "'line\\nbreak'");
    }

    /// `cli.main`: `mcp`'s six actions, `_daemon` among them (argparse `SUPPRESS`ed but still a parser).
    #[test]
    fn every_mcp_action_is_constructible() {
        let actions = vec![
            (McpAction::List, "list"),
            (
                McpAction::Add {
                    name: "server".into(),
                    url: None,
                    header: Vec::new(),
                    env: Vec::new(),
                    persistent: false,
                    argv: vec!["cmd".into()],
                },
                "add",
            ),
            (McpAction::Remove { name: "server".into() }, "remove"),
            (McpAction::Daemon { name: "server".into() }, "_daemon"),
            (
                McpAction::Tools {
                    name: "server".into(),
                    tool: None,
                    json: false,
                    timeout: 120.0,
                },
                "tools",
            ),
            (
                McpAction::Call {
                    name: "server".into(),
                    tool: "tool".into(),
                    arguments: "{}".into(),
                    args: None,
                    timeout: 120.0,
                },
                "call",
            ),
        ];
        for (action, expected) in actions {
            let spelled = match action {
                McpAction::List => "list",
                McpAction::Add { .. } => "add",
                McpAction::Remove { .. } => "remove",
                McpAction::Daemon { .. } => "_daemon",
                McpAction::Tools { .. } => "tools",
                McpAction::Call { .. } => "call",
            };
            assert_eq!(spelled, expected);
        }
        // `_daemon` parses through the full command line, the way `mcp.py` starts it.
        assert!(matches!(
            Cli::try_parse_from(["freehand", "mcp", "_daemon", "server"])
                .unwrap()
                .command,
            Some(Command::Mcp {
                action: Some(McpAction::Daemon { .. })
            })
        ));
    }

    /// `cli.main`: every `sessions` flag is on the parser and lands where the command reads it.
    #[test]
    fn sessions_takes_the_upstream_flags() {
        let cli = Cli::try_parse_from([
            "freehand", "sessions", "list", "--all", "--limit", "5", "-o", "out.md", "--html", "-y",
        ])
        .unwrap();
        let Some(Command::Sessions { flags, action }) = cli.command else {
            panic!("sessions parsed");
        };
        let (action, id) = sessions_choice(action);
        assert_eq!(action.as_deref(), Some("list"));
        assert_eq!(id, None);
        assert!(flags.all);
        assert_eq!(flags.limit, 5);
        assert_eq!(flags.output.as_deref(), Some("out.md"));
        assert!(flags.html);
        assert!(flags.yes);
        // The default action and limit.
        let cli = Cli::try_parse_from(["freehand", "sessions"]).unwrap();
        let Some(Command::Sessions { flags, action }) = cli.command else {
            panic!("sessions parsed");
        };
        let (action, id) = sessions_choice(action);
        assert_eq!(action.as_deref(), Some("list"));
        assert_eq!(id, None);
        assert_eq!(flags.limit, 30);
    }

    /// `cli.update_command`: login's nine flags.
    #[test]
    fn login_takes_the_nine_upstream_flags() {
        let cli = Cli::try_parse_from([
            "freehand",
            "login",
            "azure",
            "--key-env",
            "K",
            "--default",
            "--region",
            "us-east-1",
            "--resource",
            "res",
            "--deployment",
            "dep",
            "--project",
            "proj",
            "--new-account",
            "--port",
            "1456",
            "--no-browser",
        ])
        .unwrap();
        let Some(Command::Login {
            service,
            key_env,
            default,
            region,
            resource,
            deployment,
            project,
            new_account,
            port,
            no_browser,
            allow_plaintext: _,
        }) = cli.command
        else {
            panic!("login parsed");
        };
        assert_eq!(service.as_deref(), Some("azure"));
        assert_eq!(key_env.as_deref(), Some("K"));
        assert!(default);
        assert_eq!(region.as_deref(), Some("us-east-1"));
        assert_eq!(resource.as_deref(), Some("res"));
        assert_eq!(deployment.as_deref(), Some("dep"));
        assert_eq!(project.as_deref(), Some("proj"));
        assert!(new_account);
        assert_eq!(port, 1456);
        assert!(no_browser);
        let cli = Cli::try_parse_from(["freehand", "login"]).unwrap();
        let Some(Command::Login { service, port, .. }) = cli.command else {
            panic!("login parsed");
        };
        assert_eq!(service, None);
        assert_eq!(port, auth::DEFAULT_PORT);
    }

    /// `cli.main`: web's flags, including the hidden `--daemon`.
    #[test]
    fn web_takes_port_no_open_background_json_and_daemon() {
        let cli = Cli::try_parse_from([
            "freehand",
            "web",
            "--port",
            "8080",
            "--no-open",
            "--background",
            "--json",
        ])
        .unwrap();
        let Some(Command::Web {
            port,
            no_open,
            background,
            json,
            ..
        }) = cli.command
        else {
            panic!("web parsed");
        };
        assert_eq!(port, 8080);
        assert!(no_open);
        assert!(background);
        assert!(json);
        assert!(matches!(
            Cli::try_parse_from(["freehand", "web", "--daemon"]).unwrap().command,
            Some(Command::Web { daemon: true, .. })
        ));
    }

    /// `cli.main`: stats and gc carry their period flags.
    #[test]
    fn stats_and_gc_take_their_day_flags() {
        let cli = Cli::try_parse_from(["freehand", "stats", "--days", "3", "--by-model"]).unwrap();
        let Some(Command::Stats { days, by_model }) = cli.command else {
            panic!("stats parsed");
        };
        assert_eq!(days, 3.0);
        assert!(by_model);
        let cli = Cli::try_parse_from(["freehand", "gc", "--days", "2.5", "--dry-run"]).unwrap();
        let Some(Command::Gc { days, dry_run }) = cli.command else {
            panic!("gc parsed");
        };
        assert_eq!(days, 2.5);
        assert!(dry_run);
    }

    /// `cli.main`: `check`'s service positional and five flags.
    #[test]
    fn check_takes_its_service_and_flags() {
        let cli = Cli::try_parse_from([
            "freehand",
            "check",
            "gemini",
            "--provider",
            "openai-chat",
            "--api-base",
            "http://127.0.0.1",
            "--api-key-env",
            "K",
            "--model",
            "m",
            "--effort",
            "medium",
        ])
        .unwrap();
        let Some(Command::Check {
            service,
            provider,
            api_base,
            api_key_env,
            model,
            effort,
        }) = cli.command
        else {
            panic!("check parsed");
        };
        assert_eq!(service.as_deref(), Some("gemini"));
        assert_eq!(provider.as_deref(), Some("openai-chat"));
        assert_eq!(api_base.as_deref(), Some("http://127.0.0.1"));
        assert_eq!(api_key_env.as_deref(), Some("K"));
        assert_eq!(model.as_deref(), Some("m"));
        assert_eq!(effort, "medium");
        let cli = Cli::try_parse_from(["freehand", "check"]).unwrap();
        let Some(Command::Check { effort, .. }) = cli.command else {
            panic!("check parsed");
        };
        assert_eq!(effort, "low");
    }

    #[test]
    fn a_task_is_told_apart_from_a_subcommand_even_after_global_options() {
        let words = |items: &[&str]| items.iter().map(|item| item.to_string()).collect::<Vec<_>>();
        assert!(is_task_invocation(&words(&[])), "interactive run");
        assert!(is_task_invocation(&words(&["-p", "fix it"])));
        assert!(is_task_invocation(&words(&["fix it"])), "bare opener");
        assert!(
            is_task_invocation(&words(&["-p", "web"])),
            "the opener is not a subcommand"
        );
        assert!(is_task_invocation(&words(&["--resume", "abc"])), "a resumed task");
        assert!(!is_task_invocation(&words(&["sessions"])));
        assert!(!is_task_invocation(&words(&["web", "--help"])));
        // A global option before the subcommand does not turn the subcommand into a task, and an option's value is
        // never mistaken for one either.
        assert!(!is_task_invocation(&words(&["--json", "sessions"])));
        assert!(!is_task_invocation(&words(&["--json", "web", "--help"])));
        assert!(!is_task_invocation(&words(&["--model", "m", "sessions"])));
        assert!(!is_task_invocation(&words(&["--resume", "abc", "sessions"])));
        assert!(
            !is_task_invocation(&words(&["--resume", "sessions"])),
            "the word is the subcommand, not an id"
        );
    }
}

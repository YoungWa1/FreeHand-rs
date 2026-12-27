//! The slash commands.
//!
//! Ported from `ui.py`'s command handling (`handle`/`command`, `ui.COMMAND_GROUPS`) and its command table
//! (`COMMAND_GROUPS`, `ui.COMMAND_GROUPS`). `A-M5-02` checks all 23 of them and the text each prints.
//!
//! Nothing here reads a file, writes one, starts an editor or reaches the network. Every command reads and changes
//! the session through the injected [`Session`], which the interface implements over the real session and the tests
//! over a fake one. That keeps the text testable on its own: `/diff` does not need a snapshot, `/model` does not need
//! a service, and a test can say what the session holds without building one.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use crate::ask::{Answer, Interaction, Question, Tabs};

/// A command as the parser sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// The command itself, lower case as written (`/model`), with an alias already resolved (`/exit` -> `/quit`).
    pub name: String,
    /// What follows the first space, trimmed, as `ui.py` passes it (`ui.Interactive.command`). Quotes are left as typed:
    /// upstream does not unquote, so `/rename "a b"` gives the title `"a b"`.
    pub args: String,
    /// The line as it was typed, with the alias resolved: what goes back in the input when a command is unknown.
    pub raw: String,
}

impl Command {
    /// The arguments with shell quoting honoured (`"a b"` -> `a b`). `None` for an unbalanced quote.
    ///
    /// Commands do not use this: upstream takes the rest of the line verbatim, and the text it prints has to match.
    /// It is here for a caller that wants words rather than the line.
    pub fn arguments(&self) -> Option<Vec<String>> {
        let mut words = Vec::new();
        let mut word = String::new();
        let mut started = false;
        let mut quote: Option<char> = None;
        let mut chars = self.args.chars();
        while let Some(c) = chars.next() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), '\\') => {
                    let next = chars.next()?;
                    word.push(next);
                    started = true;
                }
                (Some(_), c) => {
                    word.push(c);
                    started = true;
                }
                (None, '"') | (None, '\'') => {
                    quote = Some(c);
                    started = true;
                }
                (None, '\\') => {
                    let next = chars.next()?;
                    word.push(next);
                    started = true;
                }
                (None, c) if c.is_whitespace() => {
                    if started {
                        words.push(std::mem::take(&mut word));
                        started = false;
                    }
                }
                (None, c) => {
                    word.push(c);
                    started = true;
                }
            }
        }
        if quote.is_some() {
            return None;
        }
        if started {
            words.push(word);
        }
        Some(words)
    }
}

/// What a submitted line turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// One of the 23 commands.
    Command(Command),
    /// It has the shape of a command (`/[a-z0-9_-]+`, `ui.Interactive.command`) but is not one: `ui.py` prints
    /// *No command …* and puts the line back in the input.
    Unknown(Command),
    /// An ordinary message: a literal one (a leading space, `ui.Interactive.command`), a `!` shell line, a line that is not a
    /// slash command at all, or a name with capitals, which upstream does not treat as a command either.
    Message,
}

/// Parse a submitted line: `Some` when it is one of the 23 commands (aliases resolved), `None` otherwise.
pub fn parse(line: &str) -> Option<Command> {
    match parse_input(line) {
        Input::Command(command) => Some(command),
        _ => None,
    }
}

/// Parse a submitted line into what it is: a command, a near miss, or a message.
pub fn parse_input(line: &str) -> Input {
    let stripped = line.trim();
    let literal = line.starts_with(char::is_whitespace);
    if literal || stripped.is_empty() || stripped.starts_with('!') {
        return Input::Message;
    }
    let first = stripped.split_whitespace().next().unwrap_or("");
    let (name, raw) = match alias(first) {
        Some(name) => (name, format!("{}{}", name, &stripped[first.len()..])),
        None => (first, stripped.to_string()),
    };
    if raw.starts_with('/') && is_command(name) {
        return Input::Command(Command::new(name, &raw));
    }
    if looks_like_a_command(name) {
        return Input::Unknown(Command::new(name, &raw));
    }
    Input::Message
}

impl Command {
    fn new(name: &str, raw: &str) -> Command {
        let args = raw.split_once(' ').map_or("", |(_, rest)| rest).trim().to_string();
        Command {
            name: name.to_string(),
            args,
            raw: raw.to_string(),
        }
    }
}

fn alias(cmd: &str) -> Option<&'static str> {
    match cmd {
        "/exit" => Some("/quit"),
        "/clear" => Some("/new"),
        "/branch" => Some("/fork"),
        _ => None,
    }
}

/// `/[a-z0-9_-]+`, the shape `ui.Interactive.command` gives a mistyped command (a known command has its own check first).
fn looks_like_a_command(s: &str) -> bool {
    match s.strip_prefix('/') {
        Some(rest) => {
            !rest.is_empty()
                && rest
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        }
        None => false,
    }
}

/// The text a command prints, and whether the interface should keep running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub lines: Vec<String>,
    /// `/quit` (`ui.Interactive.command`): the main loop breaks.
    pub quit: bool,
    /// The line put back in the input, as `ui.py`'s `self.prefill` does for an unknown command (`ui.Interactive.command`).
    pub prefill: Option<String>,
    /// The command stopped at a picker: the interface shows the question and re-runs the same line with the answer.
    ///
    /// `lines` is everything the command printed up to the question, so the replay can skip what is already on screen.
    pub pending: bool,
}

impl Outcome {
    fn say(lines: Vec<String>) -> Outcome {
        Outcome {
            lines,
            quit: false,
            prefill: None,
            pending: false,
        }
    }

    fn one(line: String) -> Outcome {
        Outcome::say(vec![line])
    }

    /// The command asked something the interface has not answered (`Session::ask` returned `None`).
    fn waiting() -> Outcome {
        Outcome {
            lines: Vec::new(),
            quit: false,
            prefill: None,
            pending: true,
        }
    }

    /// [`Outcome::waiting`] carrying the rows already printed before the question.
    fn asked(mut self, lines: Vec<String>) -> Outcome {
        self.lines = lines;
        self
    }
}

/// The commands that run while the model is busy (`BUSY_OK`, `ui.Interactive.BUSY_OK`); everything else waits.
pub const BUSY_OK: [&str; 11] = [
    "/help",
    "/status",
    "/usage",
    "/thinking",
    "/theme",
    "/skills",
    "/diff",
    "/copy",
    "/quit",
    "/vim",
    "/mouse",
];

/// Whether `name` is one of the 11 commands that run during a turn (`BUSY_OK`).
pub fn runs_while_busy(name: &str) -> bool {
    BUSY_OK.contains(&name)
}

// ---------------------------------------------------------------------------------------------------------------------
// The command table (`ui.Interactive.command`): 23 commands in the order `/` lists them, with the `/help` line for each.
// ---------------------------------------------------------------------------------------------------------------------

pub const COMMAND_GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "Conversation",
        &[
            (
                "/diff",
                "file changes since your last message (/diff all: since the first; /diff PATH: one file)",
            ),
            ("/undo", "put the files back as they were before your last message"),
            (
                "/copy",
                "copy the model's last reply (/copy 2: the one before it; /copy code: a code block in it)",
            ),
            (
                "/fork",
                "copy this conversation into a new session and go on there (also /branch)",
            ),
            ("/context", "open the model's editable transcript in $EDITOR"),
            (
                "/thinking",
                "show the model's reasoning summaries (full) or leave them out",
            ),
            (
                "/export",
                "save this session as a web page (or Markdown: /export notes.md)",
            ),
        ],
    ),
    (
        "Session",
        &[
            ("/new", "start a new session in this directory"),
            (
                "/resume",
                "switch to an earlier session (ctrl+a: every folder's; ctrl+r renames, ctrl+d deletes)",
            ),
            ("/rename", "give this session a title"),
            ("/status", "model, credentials, context and cost of this session"),
            ("/quit", "leave (Ctrl-D also works)"),
        ],
    ),
    (
        "Model",
        &[
            ("/model", "switch the model"),
            ("/effort", "reasoning effort, among those the model takes"),
            (
                "/usage",
                "this session's tokens and cost (and your ChatGPT plan's page)",
            ),
        ],
    ),
    (
        "Setup",
        &[
            ("/login", "sign in with ChatGPT, or save an OpenAI or Anthropic API key"),
            ("/logout", "remove the ChatGPT sign-in or a saved API key"),
            ("/mcp", "your MCP servers and their tools"),
            ("/skills", "the skills a new session here is told about"),
            ("/theme", "dark or light colours, or auto (the terminal's)"),
            ("/vim", "vim keys in the input, or back to the usual ones"),
            (
                "/mouse",
                "turn mouse capture off (the terminal selects) or back on (wheel scrolls, drag copies)",
            ),
            ("/help", "commands and keys"),
        ],
    ),
];

/// `EFFORTS` (`ui.EFFORTS`): offered for a model whose levels are not known (`modelmetadata.DEFAULT_EFFORTS`).
///
/// A model's own levels come from [`Session::model_efforts`]; this table is only the fallback the session reports
/// when it knows nothing (a gateway, say), which is what upstream's constant documents.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const THINKING: [&str; 3] = ["titles", "full", "off"];
const DIFF_LINES: usize = 400;
const USAGE_URL: &str = "https://chatgpt.com/settings/usage";
const GATEWAY_DOC: &str = "https://github.com/microsoft/FreeHand/blob/main/docs/gateway.md";

/// The 23 names, in menu order.
pub fn command_names() -> Vec<&'static str> {
    COMMAND_GROUPS
        .iter()
        .flat_map(|(_, group)| group.iter().map(|(name, _)| *name))
        .collect()
}

fn is_command(name: &str) -> bool {
    // `/rewind` is the Esc-Esc command (`ui.Interactive.command`); it is not listed in `/help` because it is a key first.
    name == "/rewind" || command_names().contains(&name)
}

/// The interface language, injected where the interface would read `documentElement.lang`.
///
/// The terminal has one language today. `web/i18n.js` says so on its first line — *"UI chrome only. Messages, code,
/// paths, terminal output and model/provider diagnostics are never translated"* — and it runs in the web page, not
/// in the terminal, so the commands print the English `ui.py` prints whatever this says. The hook is here so that a
/// terminal that does learn another language is a table, not a rewrite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    En,
    Zh,
}

fn localized(lang: Language, english: String) -> String {
    match lang {
        // Same text on purpose: the terminal's messages are not translated upstream (`web/i18n.js:1`).
        Language::En | Language::Zh => english,
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// What a command may read and change. Every method has a default, so a test only spells out what its command reads.
// ---------------------------------------------------------------------------------------------------------------------

/// A choice in a picker: the row's title and its dim description (`ui.py`'s `select` rows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub detail: String,
}

impl Choice {
    pub fn new(label: impl Into<String>, detail: impl Into<String>) -> Choice {
        Choice {
            label: label.into(),
            detail: detail.into(),
        }
    }
}

/// One model of another saved connection (`ui.Interactive.other_connection_models`'s `(cid, name, model)`), which
/// `/model` puts under that connection's tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionModel {
    /// The connection's id in the saved settings.
    pub connection: String,
    /// The connection's name: its tab in `/model`.
    pub name: String,
    /// The model that connection lists.
    pub model: String,
}

/// One file in `/diff`: its status (`A`/`M`/`D`, as `snapshots.diff` gives it), its path, and its line counts
/// (`None` for a binary file, which `/diff` prints as `binary`, `ui.Interactive.status`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub status: char,
    pub path: String,
    pub added: Option<u64>,
    pub removed: Option<u64>,
}

/// What `/diff` has to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffState {
    /// Checkpoints are off; the reason is `snapshots.disabled` (`ui.Interactive.diff`).
    Disabled(String),
    /// No message has recorded the files yet (`ui.Interactive.diff`).
    NoEntries,
    Compared(DiffReport),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffReport {
    pub files: Vec<FileChange>,
    /// The unified diff.
    pub patch: String,
    /// The label of the checkpoint compared against (`tui.fit(label_text(base), 50)` upstream).
    pub label: String,
    /// How many checkpoints the session holds; `/diff` says "your first message" only when there is more than one.
    pub entries: usize,
}

/// What `/undo` would put back (`snapshots.changes_since`, `ui.Interactive.diff`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoState {
    Disabled(String),
    /// No message has recorded the files yet.
    Nothing,
    /// Recorded, but nothing has changed since.
    NoChanges {
        label: String,
    },
    Changes {
        label: String,
        /// (status, path) for each file, as `snapshots.changes_since` gives it.
        files: Vec<(char, String)>,
    },
}

/// `/fork` (`session.fork`, `ui.Interactive.fork`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fork {
    pub new: String,
    pub old: String,
    /// Why the copy could not be made; `None` when it was. The command prints a refusal rather than a success line.
    pub problem: Option<String>,
}

fn fork(session: &mut dyn Session) -> Outcome {
    match session.fork() {
        None => Outcome::one("Nothing to fork yet: send a message first.".to_string()),
        Some(fork) if fork.problem.is_some() => {
            Outcome::one(format!("/fork failed, {}", fork.problem.unwrap_or_default()))
        }
        Some(fork) => Outcome::one(format!(
            "Forked into {}; the conversation goes on here. {} is kept as it was: /resume or freehand --resume {}.",
            fork.new, fork.old, fork.old
        )),
    }
}

/// Where `/resume` went (`ui.Interactive.resume`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resumed {
    /// The folder the session works in, already shortened as `/status` shows it.
    pub path: String,
    /// It works in another folder now: commands and `@` files are from there.
    pub moved: bool,
}

/// A row of `/resume`'s list (`session_rows`, `ui.session_rows`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub title: String,
    pub detail: String,
}

/// A skill `/skills` lists (`session.skills`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
}

/// An MCP server `/mcp` lists (`mcp.servers`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub description: String,
}

/// A tool of an MCP server (`tools/list`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpTool {
    pub name: String,
    pub description: String,
}

/// A credential `/logout` can remove (`ui.Interactive.logout`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credential {
    ChatGpt { email: String },
    ApiKey { label: String, name: String },
}

impl Credential {
    fn label(&self) -> String {
        match self {
            Credential::ChatGpt { .. } => "ChatGPT sign-in".to_string(),
            Credential::ApiKey { label, .. } => label.clone(),
        }
    }

    fn detail(&self) -> String {
        match self {
            Credential::ChatGpt { email } => email.clone(),
            Credential::ApiKey { name, .. } => format!("saved as {name}"),
        }
    }
}

/// What `/logout` removed, one entry per credential (`ui.Interactive.logout`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removed {
    ChatGpt {
        done: bool,
        revoked: bool,
    },
    ApiKey {
        label: String,
        /// The environment variable still set, when it is: the key stays in use (`ui.Interactive.command`).
        env_name: Option<String>,
    },
}

/// Which credentials `/logout` removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogoutPick {
    One(usize),
    All,
}

/// What `/login` ended with (`ui.Interactive.login`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginResult {
    ChatGpt {
        email: String,
        first: bool,
        lines: Vec<String>,
    },
    KeySaved {
        label: String,
        path: String,
        /// The environment variable already set; it comes first, the saved key is used when it is not (`ui.Interactive.command`).
        env_name: Option<String>,
    },
    /// No key was typed: nothing was saved (`ui.Interactive.command`).
    NoKey,
    /// A gateway or a local server: named in the settings file, not signed in here.
    Gateway {
        settings_path: String,
    },
    /// Nothing to sign requests with yet.
    NothingYet,
    Failed(String),
    /// Output captured from a sign-in that another module performs (the Copilot device flow); printed as it is.
    Lines {
        lines: Vec<String>,
        failed: bool,
    },
    Cancelled,
    /// The sign-in needs another question (a secret for the key, a second service list): the interface asks it and
    /// re-runs the command, exactly as [`Session::ask`] does for a picker (`ui.Interactive.command`).
    Asked,
    /// The sign-in is running in the background (F32): the interface keeps drawing and polls [`Session::poll_login`]
    /// for streamed lines and the final result.
    Pending {
        lines: Vec<String>,
    },
}

/// One update from a background sign-in (F32).
#[derive(Debug)]
pub enum LoginUpdate {
    /// Lines to print as they arrive (the browser URL, the Copilot device code, progress).
    Lines(Vec<String>),
    /// The sign-in finished; the result is rendered exactly like a synchronous one and credentials are adopted.
    Done(LoginResult),
}

/// One message a rewind can go back before (`ui.Interactive.command`): its first line, when it was sent, how many files the
/// turn changed, and whether the transcript can still be cut before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindPoint {
    pub first: String,
    pub when: String,
    pub files: usize,
    pub can_talk: bool,
}

/// The session's numbers and names, as `/status` and `/usage` print them (`ui.Interactive.status`, `2400-2408`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    pub model: String,
    pub effort: String,
    pub provider: String,
    /// `plan_text(agent)`: how the session signs its requests.
    pub plan: String,
    /// `credentials()`: every credential Freehand could use, by name (`ui.plan_text`).
    pub credentials: Vec<String>,
    pub context_used: u64,
    pub context_window: Option<u64>,
    pub model_calls: u64,
    pub tool_calls: u64,
    pub transcript_edits: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    /// `cost_text(agent)`: `$0.12`, or `≈$0.12 at API prices` on a plan; empty when unknown.
    pub cost: String,
    pub mcp_servers: usize,
    pub skills: usize,
    pub session_path: String,
    /// `meta["auth"]`: `"chatgpt"` adds the plan's usage page to `/usage`.
    pub auth: String,
}

/// What a command may read and change about the session.
///
/// The interface implements this over the real session; a test implements it over a fake. Every method has a
/// default, so a test writes only the ones its command reads. Nothing here is I/O in itself, but an implementation
/// is where the I/O happens (`/export` writes a file, `/login` opens a browser) — the command layer only decides
/// what to print.
pub trait Session {
    fn language(&self) -> Language {
        Language::En
    }

    /// How wide the screen is, for `/help`'s key grid (`ui.Interactive.help`).
    fn width(&self) -> usize {
        80
    }

    /// The folder `@file` completion indexes (`tui._modal`: `inputs.FileIndex(self.cwd)`). `None` is an interface
    /// with no project behind it, which shows no file menu at all.
    fn files_root(&self) -> Option<PathBuf> {
        None
    }

    /// `cfg["image_max_bytes"]`, which bounds both a pasted image and one named in the message.
    fn image_max_bytes(&self) -> usize {
        4_000_000
    }

    // ---- the model -----------------------------------------------------------------------------------------------

    fn model(&self) -> String {
        String::new()
    }

    fn set_model(&mut self, _name: &str) {}

    /// The models the service lists; empty when it cannot be asked (`ui.Interactive.models`).
    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    /// `ui.Interactive.other_connection_models`: the models the *other* saved connections list, each with the id and
    /// the name of the connection it belongs to. Empty when this build cannot reach another connection, which leaves
    /// `/model` the one list it always was.
    fn other_connection_models(&self) -> Vec<ConnectionModel> {
        Vec::new()
    }

    /// The name of the connection this session is on, which `/model` draws as its first tab
    /// (`session.load_settings()["connections"][connection_id]["name"]`). Empty means "This connection".
    fn connection_name(&self) -> String {
        String::new()
    }

    /// `session.models_cache().get("models")`: the synced catalog, read once per picker for the reference prices
    /// `/model` prints beside each name. `None` when nothing was synced, which leaves the rows without a price.
    fn model_catalog(&self) -> Option<serde_json::Map<String, serde_json::Value>> {
        None
    }

    /// `ui.Interactive.switch_connection`: start this session — which must not have been used yet — on another saved
    /// connection's model. `Ok` is the lines to print, `Err` the sentence to show.
    fn switch_connection(&mut self, _connection: &str, _model: &str) -> Result<Vec<String>, String> {
        Err("This build cannot switch to another connection.".to_string())
    }

    /// `ui.Interactive.move_connection`: continue this conversation on another saved connection's model, leaving the
    /// default for new sessions alone. `Ok` is the lines to print, `Err` the sentence to show.
    fn move_connection(&mut self, _connection: &str, _name: &str, _model: &str) -> Result<Vec<String>, String> {
        Err("This build cannot switch to another connection.".to_string())
    }

    /// Switch APIs for a gateway (`Agent.switch_api`, `ui.Interactive.models`): the API's name when it did, `Err` with
    /// what to say when the transcript cannot be converted.
    fn switch_api(&mut self, _name: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// After a sign-in, whether this session can use the credential (`ui.Deferred.changed`): `None` when nothing
    /// changed, otherwise the line to print.
    fn adopt_credentials(&mut self) -> Option<String> {
        None
    }

    /// `rewind()`'s list (`ui.Interactive.messages`): messages from newest-last, with the files each turn changed.
    fn rewind_points(&self) -> Vec<RewindPoint> {
        Vec::new()
    }

    /// Restore code and/or conversation to before point *index* (`ui.Deferred.changed`). `Err("conflict")` means the
    /// files changed since the checkpoint and the interface must ask about overwriting them. Returns the message
    /// that goes back into the input and the lines to print.
    fn rewind_apply(
        &mut self,
        _index: usize,
        _code: bool,
        _talk: bool,
        _force: bool,
    ) -> Result<(String, Vec<String>), String> {
        Err("nothing to rewind".to_string())
    }

    /// `!command` in the terminal (`ui.Interactive.command`, `control.shell`): run it in the person's shell and return the
    /// lines to print. Errors are the sentence to show, not a panic.
    /// Ctrl+G (`ui.Interactive.command`): open the current input in `$VISUAL`/`$EDITOR` and take the file back. `Ok(None)` is a
    /// driver with no editor; `Err` is the sentence to flash.
    fn edit_input(&mut self, _text: &str, _cursor: usize) -> Result<Option<String>, String> {
        Err("$EDITOR is not started by this build yet".to_string())
    }

    fn shell(&mut self, _command: &str, _share: bool) -> Result<Vec<String>, String> {
        Err("this interface cannot run shell commands".to_string())
    }

    fn has_items(&self) -> bool {
        false
    }

    fn effort(&self) -> String {
        String::new()
    }

    fn set_effort(&mut self, _value: &str) {}

    /// The reasoning efforts to offer for the model at the service (`session.model_efforts(self.agent.cfg)`,
    /// `ui.Interactive.credentials`, `session.model_efforts`): the levels the service publishes, or the fallback table for a model whose
    /// levels are not known. Empty when the model's reasoning effort cannot be set.
    ///
    /// The session knows its model, its `api_base` and the metadata cache; keeping this off the process environment is
    /// what lets a test fake answer it. The default is upstream's own fallback, so a session that has not been wired
    /// to the metadata yet behaves like an unknown model rather than claiming nothing can be set.
    fn model_efforts(&self) -> Vec<String> {
        EFFORTS.iter().map(|level| (*level).to_string()).collect()
    }

    fn thinking(&self) -> String {
        "titles".to_string()
    }

    fn set_thinking(&mut self, _mode: &str) {}

    fn theme(&self) -> String {
        "auto".to_string()
    }

    fn set_theme(&mut self, _name: &str) {}

    fn vim(&self) -> bool {
        false
    }

    fn set_vim(&mut self, _on: bool) {}

    fn mouse(&self) -> bool {
        false
    }

    fn set_mouse(&mut self, _on: bool) {}

    // ---- the session ---------------------------------------------------------------------------------------------

    /// The session's directory name (`self.dir.name`).
    fn session_name(&self) -> String {
        String::new()
    }

    fn rename(&mut self, _title: &str) {}

    /// A new session in this folder; its name (`session.create`).
    fn new_session(&mut self) -> String {
        String::new()
    }

    /// Save the session as a web page (or Markdown); the path it was saved to (`ui.Interactive.command`).
    fn export(&mut self, _path: Option<&str>) -> Result<String, String> {
        Ok(String::new())
    }

    /// Copy this conversation into a new session; `None` when there is nothing to fork yet (`ui.Interactive.fork`).
    fn fork(&mut self) -> Option<Fork> {
        None
    }

    /// Open the editable transcript; `Some(true)` when it was changed, `Some(false)` when it came back the same,
    /// `Err` when the editor could not be started (`ui.Deferred.changed`).
    fn edit_context(&mut self) -> Result<bool, String> {
        Ok(false)
    }

    fn diff(&mut self, _all: bool, _path: Option<&str>) -> DiffState {
        DiffState::NoEntries
    }

    /// What `/undo` would put back.
    fn undo(&mut self) -> UndoState {
        UndoState::Nothing
    }

    /// Put the files back; the paths it restored (`snapshots.undo`, `ui.Interactive.undo`).
    fn restore(&mut self) -> Vec<String> {
        Vec::new()
    }

    /// Ask the person to pick a row (`select`); `None` when they cancelled.
    ///
    /// This is the fake-friendly spelling: it never blocks, and the production session overrides [`Session::ask`]
    /// instead. [`Session::ask`]'s default adapts this method so a test only spells out one of the two.
    fn choose(&mut self, _prompt: &str, _choices: &[Choice]) -> Option<usize> {
        None
    }

    /// Put a modal question in front of the person: `Some` answer, or `None` when the interface has not answered yet.
    ///
    /// The production session stores the question and returns `None` the first time; the interface then draws it and
    /// re-runs the command with the answer queued. The default adapts [`Session::choose`] and never blocks, which is
    /// what makes the command tables testable without a terminal.
    fn ask(&mut self, question: Question) -> Option<Answer> {
        match question {
            Question::Select { title, choices, .. } => self.choose(&title, &choices).map(Answer::Picked),
            Question::Secret { .. } | Question::Text { .. } => None,
        }
    }

    /// The interaction the interface answers through; `None` for a session with no modal interface behind it.
    fn interaction(&self) -> Option<Arc<Interaction>> {
        None
    }

    /// A cleared screen to draw after a session switch (`/new`, `/resume`, `/fork`): the new session's history as
    /// renderer events, plus a closing notice (`start_over`, `ui.Interactive.start_over`). `None` when nothing switched.
    fn take_screen_reset(&mut self) -> Option<crate::app::ScreenReset> {
        None
    }

    /// The model's replies, oldest first (`ui.Interactive.replies`).
    fn replies(&self) -> Vec<String> {
        Vec::new()
    }

    /// Put text on the clipboard: a helper when there is one, else OSC 52 on stdout (`tui.OSC`).
    ///
    /// The default is the real chain on purpose: every session, including the terminal driver's live one, gets
    /// working `/copy` without overriding anything. The helper is best effort, so `/copy` never fails on it.
    fn clipboard(&mut self, text: &str) {
        crate::clipboard::copy_to_stdout(text);
    }

    fn sessions(&self) -> Vec<SessionRow> {
        Vec::new()
    }

    fn resume(&mut self, _index: usize) -> Option<Resumed> {
        None
    }

    fn skills(&self) -> Vec<Skill> {
        Vec::new()
    }

    /// The `/` menu's message commands — the person's own, the project's (trusted), the skills by name, `/init`
    /// and `/review` — as `("/name", description)` (`ui.Interactive.menu_commands`). The skill entries also appear in
    /// [`Session::skills`], which drives inline completion.
    fn message_commands(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// The user's status-line command output, shown on one row above the footer (`hooks.StatusLineCommand.line`).
    fn status_line_text(&self) -> Option<String> {
        None
    }

    /// Expand a submitted message before the model sees it (`usercommands.expand`/`expand_inline`): a leading
    /// `/skill` (or personal command) becomes its text, and `/skill` mentions inside a message gain their notes.
    /// `None` when the message is not expanded (an unknown command keeps its near-miss message).
    fn expand_message(&mut self, _text: &str) -> Option<String> {
        None
    }

    fn mcp_servers(&self) -> Vec<McpServer> {
        Vec::new()
    }

    fn mcp_tools(&mut self, _name: &str) -> Result<Vec<McpTool>, String> {
        Ok(Vec::new())
    }

    fn status(&self) -> Status {
        Status::default()
    }

    /// Every credential Freehand could use, by name, for `/status` (`ui.Interactive.status`).
    fn credentials(&self) -> Vec<String> {
        Vec::new()
    }

    /// The credentials `/logout` can remove.
    fn removable_credentials(&self) -> Vec<Credential> {
        Vec::new()
    }

    fn logout(&mut self, _pick: LogoutPick) -> Vec<Removed> {
        Vec::new()
    }

    /// `session.credentials_problem(...) is not None`.
    fn credentials_problem(&self) -> bool {
        false
    }

    /// Sign in; the result decides what is printed (`ui.Renderer.result`).
    fn login(&mut self, _pick: usize) -> LoginResult {
        LoginResult::Cancelled
    }

    /// A background sign-in's next update, or `None` when nothing is pending or nothing new arrived (F32).
    fn poll_login(&mut self) -> Option<LoginUpdate> {
        None
    }

    /// Whether a background sign-in is still running; the driver ticks and redraws while it is (F32).
    fn login_pending(&self) -> bool {
        false
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Running a command.
// ---------------------------------------------------------------------------------------------------------------------

/// The text an unknown command prints (`ui.Interactive.command`), and the line to put back in the input.
pub fn unknown(command: &Command, session: &mut dyn Session) -> Outcome {
    let lang = session.language();
    let meant = match close_match(&command.name) {
        Some(near) => format!(" Did you mean {near}?"),
        None => String::new(),
    };
    Outcome {
        lines: vec![localized(
            lang,
            format!(
                "No command {}.{} /help lists them; a space first sends it to the model.",
                command.name, meant
            ),
        )],
        quit: false,
        prefill: Some(command.raw.clone()),
        pending: false,
    }
}

/// Run one command against the session. An unknown name prints the near-miss message rather than nothing.
pub fn run(command: &Command, session: &mut dyn Session) -> Outcome {
    let lang = session.language();
    let outcome = dispatch(command, session);
    Outcome {
        lines: outcome.lines.iter().map(|line| localized(lang, line.clone())).collect(),
        quit: outcome.quit,
        prefill: outcome.prefill,
        pending: outcome.pending,
    }
}

/// Parse and run a line: `None` when it is an ordinary message.
pub fn run_line(line: &str, session: &mut dyn Session) -> Option<Outcome> {
    match parse_input(line) {
        Input::Command(command) => Some(run(&command, session)),
        Input::Unknown(command) => Some(unknown(&command, session)),
        Input::Message => None,
    }
}

/// Ask one question: `Err` stops the command so the interface can show it (`Outcome::lines` stays with the caller).
fn ask(session: &mut dyn Session, question: Question) -> Result<Answer, Outcome> {
    session.ask(question).ok_or_else(Outcome::waiting)
}

/// Ask a list question; `Ok(None)` is Esc (`tui.select` returning `None`), `Err` is "the interface must ask first".
fn select(session: &mut dyn Session, question: Question) -> Result<Option<usize>, Outcome> {
    match ask(session, question)? {
        Answer::Picked(index) => Ok(Some(index)),
        _ => Ok(None),
    }
}

/// The same select with the subtitle and first row `ui.py` passes (`select(..., initial=)`).
fn select_at(
    session: &mut dyn Session,
    title: &str,
    choices: &[Choice],
    initial: usize,
) -> Result<Option<usize>, Outcome> {
    select(session, Question::select_at(title, "", choices, initial))
}

/// The same picker with filtering off, for the lists `ui.py` passes `filterable=False` (`/effort`, `/thinking`).
fn select_unfiltered(
    session: &mut dyn Session,
    title: &str,
    choices: &[Choice],
    initial: usize,
) -> Result<Option<usize>, Outcome> {
    select(
        session,
        Question::Select {
            title: title.to_string(),
            subtitle: String::new(),
            choices: choices.to_vec(),
            initial,
            filterable: false,
            tabs: None,
            empty: String::new(),
        },
    )
}

fn dispatch(command: &Command, session: &mut dyn Session) -> Outcome {
    let arg = command.args.as_str();
    match command.name.as_str() {
        "/quit" => Outcome {
            lines: Vec::new(),
            quit: true,
            prefill: None,
            pending: false,
        },
        "/diff" => diff(arg, session),
        "/undo" => undo(session),
        "/copy" => copy(arg, session),
        "/fork" => fork(session),
        "/context" => context(session),
        "/rewind" => rewind(session),
        "/thinking" => thinking(arg, session),
        "/export" => export(arg, session),
        "/new" => Outcome::one(format!("New session {}", session.new_session())),
        "/resume" => resume(session),
        "/rename" => rename(arg, session),
        "/status" => status(session),
        "/model" => model(arg, session),
        "/effort" => effort(arg, session),
        "/usage" => usage(session),
        "/login" => login(session),
        "/logout" => logout(session),
        "/mcp" => mcp(arg, session),
        "/skills" => skills(session),
        "/theme" => theme(arg, session),
        "/vim" => vim(arg, session),
        "/mouse" => mouse(arg, session),
        "/help" => Outcome::say(help(session)),
        _ => unknown(command, session),
    }
}

mod conversation;
use conversation::*;
mod session_commands;
use session_commands::*;
mod model;
pub use model::*;
mod setup;
pub use setup::*;
mod helpers;
pub use helpers::*;

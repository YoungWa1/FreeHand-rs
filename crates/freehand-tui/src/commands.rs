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

use crate::ask::{Answer, Interaction, Question};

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

// ---- Conversation ---------------------------------------------------------------------------------------------------

fn diff(arg: &str, session: &mut dyn Session) -> Outcome {
    let every = arg == "all" || arg.starts_with("all ");
    let path = if every { arg[3..].trim() } else { arg };
    let path = if path.is_empty() { None } else { Some(path) };
    match session.diff(every, path) {
        DiffState::Disabled(reason) => Outcome::one(reason.replace("undo is off", "there are no file checkpoints")),
        DiffState::NoEntries => {
            Outcome::one("Nothing to compare with yet: the files are recorded when you send a message.".to_string())
        }
        DiffState::Compared(report) => {
            let which = if every && report.entries > 1 {
                "your first message"
            } else {
                "your last message"
            };
            let mut since = format!("since {which}, “{}”", report.label);
            if !every && report.entries > 1 {
                since.push_str(" (/diff all: the whole session)");
            }
            if report.files.is_empty() {
                return Outcome::one(match path {
                    Some(p) => format!("No file changes {since} in {p}."),
                    None => format!("No file changes {since}."),
                });
            }
            Outcome::say(diff_lines(&report, &since))
        }
    }
}

fn diff_lines(report: &DiffReport, since: &str) -> Vec<String> {
    let added_total: u64 = report.files.iter().filter_map(|f| f.added).sum();
    let removed_total: u64 = report.files.iter().filter_map(|f| f.removed).sum();
    let mut out = Vec::new();
    out.push(format!(
        "{} file{} changed {} · +{} −{}",
        report.files.len(),
        if report.files.len() == 1 { "" } else { "s" },
        since,
        added_total,
        removed_total,
    ));

    // A row per file: `A/M/D | path | +n | −m`, binary files saying `binary` (`ui.Interactive.start_over`).
    let cells: Vec<(String, String, String, String)> = report
        .files
        .iter()
        .map(|f| {
            let added = match f.added {
                Some(0) | None => String::new(),
                Some(n) => format!("+{n}"),
            };
            let removed = match f.removed {
                Some(0) | None => String::new(),
                Some(n) => format!("−{n}"),
            };
            let (added, removed) = match (f.added, f.removed) {
                (None, _) | (_, None) => ("binary".to_string(), String::new()),
                _ => (added, removed),
            };
            (f.status.to_string(), f.path.clone(), added, removed)
        })
        .collect();
    let mark_w = cells.iter().map(|c| c.0.chars().count()).max().unwrap_or(1);
    let path_w = cells.iter().map(|c| c.1.chars().count()).max().unwrap_or(0);
    let add_w = cells.iter().map(|c| c.2.chars().count()).max().unwrap_or(0);
    let rem_w = cells.iter().map(|c| c.3.chars().count()).max().unwrap_or(0);
    for (mark, path, added, removed) in cells {
        let line = format!(
            "{:<mark_w$}  {:<path_w$}  {:>add_w$}  {:>rem_w$}",
            mark, path, added, removed
        );
        out.push(line.trim_end().to_string());
    }

    // The diff itself (`ui.DIFF_LINES`): a file header keeps its path, and the lines that only say how a patch
    // was written are left out; past `DIFF_LINES` it says how to narrow it.
    let lines: Vec<&str> = report.patch.lines().collect();
    let marked = lines
        .iter()
        .filter(|line| matches!(line.chars().next(), Some('+') | Some('-') | Some(' ') | Some('@')))
        .count();
    let mut shown = 0usize;
    for line in &lines {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            out.push(String::new());
            out.push(rest.rsplit_once(" b/").map_or(rest, |(_, path)| path).to_string());
            continue;
        }
        if line.starts_with("index ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("new file mode")
            || line.starts_with("deleted file mode")
            || line.starts_with("old mode")
            || line.starts_with("new mode")
            || line.starts_with("similarity index")
        {
            continue;
        }
        shown += 1;
        if shown > DIFF_LINES {
            let left = marked.saturating_sub(DIFF_LINES).max(1);
            out.push(format!(
                "… about {left} more lines · /diff PATH shows one file or folder"
            ));
            break;
        }
        out.push((*line).to_string());
    }
    out
}

fn undo(session: &mut dyn Session) -> Outcome {
    match session.undo() {
        UndoState::Disabled(reason) => Outcome::one(reason),
        UndoState::Nothing => Outcome::one("Nothing to undo in this session.".to_string()),
        UndoState::NoChanges { label } => Outcome::one(format!(
            "No file changes since before “{label}”. /undo again to go further back."
        )),
        UndoState::Changes { label, files } => {
            let names = |status: char| match status {
                'A' => "remove (added)",
                'M' => "restore",
                'D' => "restore (deleted)",
                _ => "",
            };
            let mut lines = vec![format!("Restore the files to how they were before “{label}”:")];
            for (status, path) in files.iter().take(30) {
                let what = match names(*status) {
                    "" => status.to_string(),
                    named => named.to_string(),
                };
                lines.push(format!("  {:<18}{}", what, path));
            }
            if files.len() > 30 {
                lines.push(format!("  … {} more", files.len() - 30));
            }
            // "No, keep them" first: Enter by habit must not put files back (`ui.Interactive.undo`).
            let answers = [
                Choice::new("No, keep them", ""),
                Choice::new("Yes, restore these files", ""),
            ];
            let pick = match select(session, Question::confirm("Undo these changes?", &answers)) {
                Ok(pick) => pick,
                Err(out) => return out.asked(lines),
            };
            if pick != Some(1) {
                lines.push("Kept.".to_string());
                return Outcome::say(lines);
            }
            let done = session.restore().len();
            lines.push(format!(
                "Undone: {} file{} restored. The model will be told with your next message.",
                done,
                if done == 1 { "" } else { "s" }
            ));
            Outcome::say(lines)
        }
    }
}

fn copy(arg: &str, session: &mut dyn Session) -> Outcome {
    let (what, rest) = arg.split_once(' ').map_or((arg, ""), |(a, b)| (a, b.trim()));
    let code = what == "code";
    let nth = if code { rest } else { what };
    if !nth.is_empty() && !nth.chars().all(|c| c.is_ascii_digit()) {
        return Outcome::one("Use /copy, /copy N (the Nth reply from the end) or /copy code.".to_string());
    }
    let n: usize = if nth.is_empty() { 1 } else { nth.parse().unwrap_or(1) };
    let replies = session.replies();
    if replies.is_empty() {
        return Outcome::one("No reply to copy yet.".to_string());
    }
    if n == 0 || n > replies.len() {
        return Outcome::one(format!(
            "There {} {} {} to copy from.",
            if replies.len() == 1 { "is" } else { "are" },
            replies.len(),
            if replies.len() == 1 { "reply" } else { "replies" }
        ));
    }
    let mut text = replies[replies.len() - n].clone();
    let mut which = if n == 1 {
        "last reply".to_string()
    } else {
        format!("reply {n} from the end")
    };
    if code {
        let blocks = code_blocks(&text);
        if blocks.is_empty() {
            return Outcome::one(format!("No code block in the model's {which}."));
        }
        let mut pick = 0usize;
        if blocks.len() > 1 {
            let rows: Vec<Choice> = blocks
                .iter()
                .map(|(lang, body)| {
                    let first = body.trim().lines().next().unwrap_or("");
                    Choice::new(
                        fit(first, 70),
                        format!(
                            "{} · {} lines",
                            if lang.is_empty() { "text" } else { lang.as_str() },
                            body.matches('\n').count() + 1
                        ),
                    )
                })
                .collect();
            match select(session, Question::select("Copy which code block?", &rows)) {
                Ok(Some(i)) => pick = i,
                Ok(None) => return Outcome::say(Vec::new()),
                Err(out) => return out,
            }
        }
        text = blocks[pick].1.clone();
        which = format!("code block from the {which}");
    }
    let characters = text.chars().count();
    session.clipboard(&text);
    Outcome::one(format!(
        "Copied the model's {which} ({} characters).",
        commas(characters as u64)
    ))
}

/// The fenced code blocks of a reply, as (language, code) (`ui.Renderer.reply`).
fn code_blocks(text: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let indent = line.len() - line.trim_start_matches(' ').len();
        let opener = if indent <= 3 {
            line.trim_start()
                .strip_prefix("```")
                .or_else(|| line.trim_start().strip_prefix("~~~"))
        } else {
            None
        };
        let Some(rest) = opener else {
            i += 1;
            continue;
        };
        let fence = if line.trim_start().starts_with("```") {
            "```"
        } else {
            "~~~"
        };
        let lang = rest.trim().to_string();
        let mut body = Vec::new();
        let mut j = i + 1;
        let mut closed = false;
        while j < lines.len() {
            let close = lines[j];
            let close_indent = close.len() - close.trim_start_matches(' ').len();
            let trimmed = close.trim_start();
            if close_indent <= 3 && trimmed.starts_with(fence) && trimmed[fence.len()..].trim().is_empty() {
                closed = true;
                break;
            }
            body.push(lines[j]);
            j += 1;
        }
        if closed {
            blocks.push((lang, body.join("\n")));
        }
        i = j + 1;
    }
    blocks
}

/// Esc Esc / `/rewind` (`ui.Interactive.messages`): pick one of the person's messages, choose conversation/files/both, and
/// put the message back in the input. The session does the restore; this is the picker and the conflict question.
fn rewind(session: &mut dyn Session) -> Outcome {
    let points = session.rewind_points();
    if points.is_empty() {
        return Outcome::one("Nothing to rewind yet.".to_string());
    }
    let rows: Vec<Choice> = points
        .iter()
        .map(|point| Choice::new(point.first.clone(), point.when.clone()))
        .collect();
    let pick = match select_at(session, "Rewind", &rows, rows.len().saturating_sub(1)) {
        Ok(Some(index)) => index,
        Ok(None) => return Outcome::say(Vec::new()),
        Err(out) => return out,
    };
    let point = &points[pick];
    let files = format!("{} file{}", point.files, if point.files == 1 { "" } else { "s" });
    let mut options: Vec<Choice> = Vec::new();
    if point.files > 0 && point.can_talk {
        options.push(Choice::new(
            "Restore code and conversation",
            format!("{files} and everything from this message on"),
        ));
    }
    if point.can_talk {
        options.push(Choice::new("Restore conversation", "keep the files as they are"));
    }
    if point.files > 0 {
        options.push(Choice::new("Restore code", format!("{files}; keep the conversation")));
    }
    if options.is_empty() {
        return Outcome::one(
            "Nothing to restore: the files have not changed since, and a context edit took this message out of              the transcript."
                .to_string(),
        );
    }
    options.push(Choice::new("Never mind", ""));
    let choice = match select_unfiltered(session, &format!("Rewind to before “{}”", point.first), &options, 0) {
        Ok(Some(index)) => index,
        Ok(None) => return Outcome::say(Vec::new()),
        Err(out) => return out,
    };
    let label = options[choice].label.clone();
    if label == "Never mind" {
        return Outcome::say(Vec::new());
    }
    let code = label.contains("code");
    let talk = label.contains("conversation");
    let mut force = false;
    loop {
        match session.rewind_apply(pick, code, talk, force) {
            Ok((text, lines)) => {
                let mut outcome = Outcome::say(lines);
                outcome.prefill = Some(text);
                return outcome;
            }
            Err(reason) if reason == "conflict" && !force => {
                let rows = [
                    Choice::new("No, keep my changes", "nothing is restored"),
                    Choice::new("Yes, overwrite them", "/undo right after puts them back"),
                ];
                match session.ask(Question::confirm("Overwrite those changes too?", &rows)) {
                    None => return Outcome::waiting(),
                    Some(Answer::Picked(1)) => {
                        force = true;
                        continue;
                    }
                    Some(_) => return Outcome::say(Vec::new()),
                }
            }
            Err(reason) => {
                return Outcome::one(format!("The files could not be restored: {reason}"));
            }
        }
    }
}

fn context(session: &mut dyn Session) -> Outcome {
    match session.edit_context() {
        Ok(true) => Outcome::one(
            "Your edits are sent with the next message (an invalid edit is reported and ignored).".to_string(),
        ),
        Ok(false) => Outcome::one("The context is unchanged.".to_string()),
        Err(reason) => Outcome::one(format!("/context failed, {reason}")),
    }
}

fn thinking(arg: &str, session: &mut dyn Session) -> Outcome {
    let mode = if arg.is_empty() {
        let about = [
            (
                "titles",
                "not in the conversation (the default; -p prints one line per step)",
            ),
            ("full", "each step's whole summary in the conversation"),
            ("off", "nothing anywhere"),
        ];
        let current = session.thinking();
        let rows: Vec<Choice> = about.iter().map(|(mode, detail)| Choice::new(*mode, *detail)).collect();
        match select(session, Question::select_at("Reasoning summaries", "", &rows, 0)) {
            Ok(Some(i)) => about[i].0.to_string(),
            Ok(None) => current,
            Err(out) => return out,
        }
    } else {
        arg.to_string()
    };
    let mut lines = Vec::new();
    let mode = if THINKING.contains(&mode.as_str()) {
        session.set_thinking(&mode);
        mode
    } else {
        lines.push(format!("use one of: {}", THINKING.join(", ")));
        session.thinking()
    };
    lines.push(format!(
        "Reasoning summaries: {mode} (the full text is always kept in the transcript)"
    ));
    Outcome::say(lines)
}

fn export(arg: &str, session: &mut dyn Session) -> Outcome {
    match session.export(if arg.is_empty() { None } else { Some(arg) }) {
        Ok(path) => Outcome::one(format!("Saved {path}")),
        Err(reason) => Outcome::one(format!("/export failed, {reason}")),
    }
}

// ---- Session --------------------------------------------------------------------------------------------------------

fn resume(session: &mut dyn Session) -> Outcome {
    let found = session.sessions();
    if found.is_empty() {
        return Outcome::one("No earlier sessions.".to_string());
    }
    let rows: Vec<Choice> = found
        .iter()
        .map(|row| Choice::new(row.title.clone(), row.detail.clone()))
        .collect();
    let pick = match select(session, Question::select("Resume a session", &rows)) {
        Ok(Some(pick)) => pick,
        Ok(None) => return Outcome::say(Vec::new()),
        Err(out) => return out,
    };
    match session.resume(pick) {
        Some(resumed) if resumed.moved => Outcome::one(format!(
            "This session works in {}: commands and @ files are from there now.",
            resumed.path
        )),
        _ => Outcome::say(Vec::new()),
    }
}

fn rename(arg: &str, session: &mut dyn Session) -> Outcome {
    if arg.is_empty() {
        return Outcome::one("Usage: /rename <title>".to_string());
    }
    session.rename(arg);
    Outcome::one(format!("Renamed: {arg}"))
}

fn status(session: &dyn Session) -> Outcome {
    let status = session.status();
    let row = |label: &str, value: &str| format!("{label:<12}   {value}");
    let cached = if status.input_tokens > 0 {
        format!(
            " ({:.0}% cached)",
            100.0 * status.cached_tokens as f64 / status.input_tokens as f64
        )
    } else {
        String::new()
    };
    let context = match status.context_window {
        Some(window) if window > 0 => format!(
            "{} tokens of {} ({:.0}%)",
            commas(status.context_used),
            commas(window),
            100.0 * status.context_used as f64 / window as f64
        ),
        _ => format!("{} tokens", commas(status.context_used)),
    };
    let credentials = if status.credentials.is_empty() {
        "none: /login".to_string()
    } else {
        status.credentials.join(" · ")
    };
    let mut tokens = format!(
        "in {}{cached} · out {}",
        commas(status.input_tokens),
        commas(status.output_tokens)
    );
    if !status.cost.is_empty() {
        write!(tokens, " · {}", status.cost).unwrap();
    }
    Outcome::say(vec![
        row(
            "Model",
            &format!(
                "{} · {} · {}",
                status.model,
                status.effort,
                if status.provider.is_empty() {
                    "openai-responses"
                } else {
                    status.provider.as_str()
                }
            ),
        ),
        row("Account", &status.plan),
        row("Credentials", &credentials),
        row("Context", &context),
        row(
            "This session",
            &format!(
                "model calls {} · tool calls {} · context edits {}",
                status.model_calls, status.tool_calls, status.transcript_edits
            ),
        ),
        row("Tokens", &tokens),
        row(
            "Extras",
            &format!(
                "{} MCP server{} (/mcp) · {} skill{} (/skills)",
                status.mcp_servers,
                if status.mcp_servers == 1 { "" } else { "s" },
                status.skills,
                if status.skills == 1 { "" } else { "s" }
            ),
        ),
        row("Session", &status.session_path),
    ])
}

// ---- Model ----------------------------------------------------------------------------------------------------------

fn model(arg: &str, session: &mut dyn Session) -> Outcome {
    let current = session.model();
    let mut arg = arg.to_string();
    if arg.is_empty() {
        let models = session.models();
        if models.is_empty() {
            return Outcome::one("/model NAME switches to another model.".to_string());
        }
        let rows: Vec<Choice> = models
            .iter()
            .map(|name| Choice::new(name.clone(), if *name == current { "current" } else { "" }))
            .collect();
        let initial = models.iter().position(|name| *name == current).unwrap_or(0);
        arg = match select_at(session, "Model", &rows, initial) {
            Ok(Some(i)) => models[i].clone(),
            Ok(None) => String::new(),
            Err(out) => return out,
        };
    } else if arg != current {
        // A typo taken as it is would be saved and the next call would fail (`ui.Interactive.put_back`).
        let known = session.models();
        if !known.is_empty() && !known.contains(&arg) {
            let close = close_matches(&arg, &known, 3, 0.4);
            let mut rows: Vec<Choice> = close.iter().map(|m| Choice::new(*m, "")).collect();
            rows.push(Choice::new(format!("Use {arg} anyway"), "the service did not list it"));
            rows.push(Choice::new(format!("Keep {current}"), ""));
            let prompt = format!("{arg} is not a model this service lists");
            arg = match select(session, Question::select(&prompt, &rows)) {
                Ok(Some(i)) if i < close.len() => close[i].to_string(),
                Ok(Some(i)) if i == close.len() => arg,
                Ok(_) => String::new(),
                Err(out) => return out,
            };
        }
    }
    let mut lines = Vec::new();
    if !arg.is_empty() {
        let before = session.effort();
        let switched = match session.switch_api(&arg) {
            Ok(Some(api)) => {
                if session.has_items() {
                    lines.push(format!(
                        "Switched to the {api} API; the transcript was converted and earlier reasoning left out."
                    ));
                }
                session.set_model(&arg);
                true
            }
            Ok(None) => {
                session.set_model(&arg);
                true
            }
            Err(reason) => {
                lines.push(reason);
                false
            }
        };
        if switched {
            // `session.model_changes`: an effort the new model does not take becomes the
            // nearest one it does. The per-model defaults that go with it are the session's own (`set_model`), so
            // this only fits the offered list the session reports for the model it now holds.
            let offered = session.model_efforts();
            let fitted = fit_effort(&session.effort(), &offered);
            if fitted != session.effort() {
                session.set_effort(&fitted);
            }
            if session.effort() != before && !offered.is_empty() {
                lines.push(format!(
                    "Reasoning effort: {} \u{2192} {} ({arg} takes {})",
                    effort_label(&before, &offered),
                    effort_label(&session.effort(), &offered),
                    efforts_text(&offered)
                ));
            }
        }
    }
    lines.push(format!("Model: {}", session.model()));
    Outcome::say(lines)
}

fn effort(arg: &str, session: &mut dyn Session) -> Outcome {
    let offered = session.model_efforts();
    let model = session.model();
    if offered.is_empty() {
        return Outcome::one(format!("The reasoning effort of {model} cannot be set."));
    }
    let mut value = arg.to_string();
    // The names the picker shows: "off" is thinking off and, on a model that only turns thinking on or off, "on"
    // is its high level (`ui.Interactive.credentials`).
    if value == "off" || (value == "on" && offer_is_toggle(&offered)) {
        value = if value == "off" {
            "none".to_string()
        } else {
            "high".to_string()
        };
    }
    if value.is_empty() {
        let current = session.effort();
        let rows: Vec<Choice> = offered
            .iter()
            .map(|effort| {
                Choice::new(
                    effort_label(effort, &offered),
                    if *effort == current { "current" } else { "" },
                )
            })
            .collect();
        let initial = offered.iter().position(|effort| *effort == current).unwrap_or(0);
        // `ui.Interactive.credentials`: the effort picker does not filter.
        match select_unfiltered(session, "Reasoning effort", &rows, initial) {
            Ok(Some(i)) => value = offered[i].clone(),
            Ok(None) => value.clear(),
            Err(out) => return out,
        }
    }
    let mut lines = Vec::new();
    if offered.contains(&value) {
        session.set_effort(&value);
    } else if !value.is_empty() {
        lines.push(format!("{model} takes the effort {}", efforts_text(&offered)));
    }
    lines.push(format!(
        "Reasoning effort: {}",
        effort_label(&session.effort(), &offered)
    ));
    Outcome::say(lines)
}

/// `session.fit_effort`: the offered level nearest to *effort*, a higher one on a tie;
/// thinking is never turned off in its place. An empty offered list constrains nothing.
fn fit_effort(effort: &str, offered: &[String]) -> String {
    let fitted = freehand_session::models::fit_effort(&serde_json::Value::String(effort.to_string()), offered);
    match fitted {
        serde_json::Value::String(level) => level,
        // `fit_effort` only returns its input (a string) when nothing constrains it.
        _ => effort.to_string(),
    }
}

/// Whether `offered` is the model that only turns thinking on or off (`offered == ["none", "high"]`).
fn offer_is_toggle(offered: &[String]) -> bool {
    offered.len() == 2 && offered[0] == "none" && offered[1] == "high"
}

/// `effort_label` (`ui.effort_label`): how a level is called. "none" is thinking off, and a model that only turns
/// thinking on or off has "off"/"on".
pub fn effort_label(effort: &str, offered: &[String]) -> String {
    if effort == "none" {
        return "off".to_string();
    }
    if offer_is_toggle(offered) && effort == "high" {
        return "on".to_string();
    }
    effort.to_string()
}

/// `efforts_text` (`ui.efforts_text`): `"low"`, `"low or medium"`, `"low, medium or high"`.
pub fn efforts_text(offered: &[String]) -> String {
    let names: Vec<String> = offered.iter().map(|effort| effort_label(effort, offered)).collect();
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => String::new(),
    }
}

fn usage(session: &dyn Session) -> Outcome {
    let status = session.status();
    let cached = if status.input_tokens > 0 {
        format!(
            " ({:.0}% cached)",
            100.0 * status.cached_tokens as f64 / status.input_tokens as f64
        )
    } else {
        String::new()
    };
    let cost = if status.cost.is_empty() {
        String::new()
    } else {
        format!(" · {}", status.cost)
    };
    let mut lines = vec![format!(
        "This session: {} model call{} · in {}{cached} · out {}{cost}",
        status.model_calls,
        if status.model_calls == 1 { "" } else { "s" },
        commas(status.input_tokens),
        commas(status.output_tokens)
    )];
    if status.auth == "chatgpt" {
        lines.push(format!("Your ChatGPT plan's usage: {USAGE_URL}"));
    }
    Outcome::say(lines)
}

// ---- Setup ----------------------------------------------------------------------------------------------------------

fn login(session: &mut dyn Session) -> Outcome {
    let missing = session.credentials_problem();
    let rows = [
        Choice::new("Continue with ChatGPT", "your Plus or Pro plan; opens the browser"),
        Choice::new("Paste an OpenAI API key", "kept in auth.json, never shown"),
        Choice::new("Paste an Anthropic API key", "for Claude models; kept the same way"),
        Choice::new(
            "Another service: OpenRouter, DeepSeek, Gemini…",
            "paste its API key; or a gateway or local server",
        ),
        Choice::new(
            "Continue with GitHub Copilot",
            "your Copilot subscription; requires the optional official SDK",
        ),
    ];
    let prompt = if missing { "Set up Freehand" } else { "Sign in" };
    let pick = match select(session, Question::select(prompt, &rows)) {
        Ok(Some(pick)) => pick,
        Ok(None) => {
            return if missing {
                Outcome::one("Nothing to sign requests with yet: /login brings the choices back.".to_string())
            } else {
                Outcome::say(Vec::new())
            }
        }
        Err(out) => return out,
    };
    let result = session.login(pick);
    if let LoginResult::Pending { lines } = result {
        // Started in the background (F32): the UI keeps running; `App::pump` polls for lines and the result.
        return Outcome::say(lines);
    }
    login_finished(session, result)
}

/// Render a finished sign-in exactly as [`login`] does and adopt the new credential (F32: shared by the
/// synchronous path and the background result delivered through [`Session::poll_login`]).
pub fn login_finished(session: &mut dyn Session, result: LoginResult) -> Outcome {
    let missing = session.credentials_problem();
    let outcome = match result {
        LoginResult::ChatGpt { email, first, lines: sign_in } => {
            let mut lines = sign_in;
            lines.push(format!("Signed in with ChatGPT as {email}."));
            if first {
                lines.push(format!(
                    "You're using your ChatGPT plan — Freehand's requests count toward your ChatGPT plan usage. Manage usage: {USAGE_URL}"
                ));
            }
            Outcome::say(lines)
        }
        LoginResult::KeySaved { label, path, env_name } => {
            let mut lines = vec![format!("{label} API key saved in {path}.")];
            if let Some(name) = env_name {
                lines.push(format!(
                    "{name} is set in the environment and comes first; the saved key is used when it is not."
                ));
            }
            Outcome::say(lines)
        }
        LoginResult::NoKey => Outcome::one("No key given; nothing was saved.".to_string()),
        LoginResult::Gateway { settings_path } => Outcome::say(vec![format!(
            "A gateway (LiteLLM, OpenRouter) or a local server (Ollama, vLLM) is named in {settings_path}: \"api_base\" and \"provider\", or \"gateway\" for one that serves several model families. `freehand login --key-env NAME` saves its key."
        ), format!("How to: docs/gateway.md · {GATEWAY_DOC}")]),
        LoginResult::NothingYet => Outcome::one(
            "Nothing to sign requests with yet: /login brings the choices back.".to_string(),
        ),
        LoginResult::Failed(reason) => Outcome::one(format!("Sign-in failed: {reason}")),
        LoginResult::Lines { lines, failed: _ } => Outcome::say(lines),
        LoginResult::Asked => Outcome::waiting(),
        LoginResult::Pending { lines } => Outcome::say(lines),
        LoginResult::Cancelled => {
            if missing {
                Outcome::one(
                    "Nothing to sign requests with yet: /login brings the choices back.".to_string(),
                )
            } else {
                Outcome::say(Vec::new())
            }
        }
    };
    if let Some(line) = session.adopt_credentials() {
        let mut said = outcome.lines;
        said.push(line);
        return Outcome::say(said);
    }
    outcome
}

fn logout(session: &mut dyn Session) -> Outcome {
    let found = session.removable_credentials();
    if found.is_empty() {
        let mut line = "Nothing to remove: no ChatGPT sign-in and no saved API key.".to_string();
        if !session.credentials().is_empty() {
            line.push_str(" A key in the environment is not Freehand's to remove.");
        }
        return Outcome::one(line);
    }
    let pick = if found.len() == 1 {
        LogoutPick::One(0)
    } else {
        let mut rows: Vec<Choice> = found.iter().map(|c| Choice::new(c.label(), c.detail())).collect();
        rows.push(Choice::new("All of them", "the sign-in and every saved key"));
        let pick = match select(session, Question::select("Remove which credential?", &rows)) {
            Ok(pick) => pick,
            Err(out) => return out,
        };
        match pick {
            Some(i) if i == found.len() => LogoutPick::All,
            Some(i) => LogoutPick::One(i),
            None => return Outcome::say(Vec::new()),
        }
    };
    let mut lines = Vec::new();
    for removed in session.logout(pick) {
        match removed {
            Removed::ChatGpt { done, revoked } => lines.push(
                if done && revoked {
                    "Signed out of ChatGPT."
                } else if done {
                    "Signed out of ChatGPT here; revocation was not confirmed."
                } else {
                    "Still revoking the ChatGPT sign-in in the background."
                }
                .to_string(),
            ),
            Removed::ApiKey { label, env_name } => {
                let mut line = format!("Removed the saved {label}.");
                if let Some(name) = env_name {
                    line.push_str(&format!(" {name} is still set in the environment and stays in use."));
                }
                lines.push(line);
            }
        }
    }
    if session.credentials_problem() {
        lines.push("This session has nothing to sign requests with now: /login.".to_string());
    }
    Outcome::say(lines)
}

fn mcp(arg: &str, session: &mut dyn Session) -> Outcome {
    let known = session.mcp_servers();
    if known.is_empty() {
        return Outcome::one(
            "No MCP servers. Add one from a shell: `freehand mcp add NAME -- COMMAND [ARGS...]` or `freehand mcp add NAME --url URL`."
                .to_string(),
        );
    }
    let names: Vec<&str> = known.iter().map(|s| s.name.as_str()).collect();
    if !arg.is_empty() && !names.contains(&arg) {
        return Outcome::one(format!(
            "No MCP server is called {}; there are: {}.",
            python_repr(arg),
            names.join(", ")
        ));
    }
    let mut name = arg.to_string();
    if name.is_empty() {
        let rows: Vec<Choice> = known
            .iter()
            .map(|s| Choice::new(s.name.clone(), s.description.clone()))
            .collect();
        match select(session, Question::select("MCP servers", &rows)) {
            Ok(Some(i)) => name = known[i].name.clone(),
            Ok(None) => return Outcome::say(Vec::new()),
            Err(out) => return out,
        }
    }
    let description = known
        .iter()
        .find(|s| s.name == name)
        .map(|s| s.description.clone())
        .unwrap_or_default();
    match session.mcp_tools(&name) {
        Err(reason) => Outcome::one(format!("{name}: {reason}")),
        Ok(tools) => {
            let mut lines = vec![format!(
                "{name} · {description} · {} tool{}",
                tools.len(),
                if tools.len() == 1 { "" } else { "s" }
            )];
            let name_w = tools.iter().map(|t| t.name.chars().count()).max().unwrap_or(0);
            for tool in &tools {
                let first = tool.description.trim().lines().next().unwrap_or("");
                lines.push(format!("{:<name_w$}  {}", tool.name, first));
            }
            Outcome::say(lines)
        }
    }
}

fn skills(session: &dyn Session) -> Outcome {
    let found = session.skills();
    if found.is_empty() {
        return Outcome::one("No skills: `freehand skills` says where they go.".to_string());
    }
    let name_w = found.iter().map(|s| s.name.chars().count()).max().unwrap_or(0);
    Outcome::say(
        found
            .iter()
            .map(|skill| format!("{:<name_w$}  {}", skill.name, skill.description))
            .collect(),
    )
}

fn theme(arg: &str, session: &mut dyn Session) -> Outcome {
    let mut lines = Vec::new();
    let mut value = arg.to_string();
    if value.is_empty() {
        let current = if crate::theme::THEMES.contains(&session.theme().as_str()) {
            session.theme()
        } else {
            "auto".to_string()
        };
        let about = "follow terminal appearance; /theme auto refreshes the background";
        let rows: Vec<Choice> = crate::theme::THEMES
            .iter()
            .map(|name| {
                let detail = if *name == current {
                    format!("current · {about}")
                } else if *name == "auto" {
                    about.to_string()
                } else {
                    String::new()
                };
                Choice::new(*name, detail)
            })
            .collect();
        let initial = crate::theme::THEMES.iter().position(|t| *t == current).unwrap_or(0);
        value = match select_at(session, "Theme", &rows, initial) {
            Ok(Some(i)) => crate::theme::THEMES[i].to_string(),
            Ok(None) => String::new(),
            Err(out) => return out,
        };
    }
    if crate::theme::THEMES.contains(&value.as_str()) {
        session.set_theme(&value);
    } else if !value.is_empty() {
        lines.push(format!("/theme takes one of: {}", crate::theme::THEMES.join(", ")));
    }
    let shown = if crate::theme::THEMES.contains(&session.theme().as_str()) {
        session.theme()
    } else {
        "auto".to_string()
    };
    lines.push(format!("Theme: {shown}"));
    Outcome::say(lines)
}

fn vim(arg: &str, session: &mut dyn Session) -> Outcome {
    let on = if arg == "on" || arg == "off" {
        arg == "on"
    } else {
        !session.vim()
    };
    session.set_vim(on);
    Outcome::one(if on {
        "Vim keys in the input: Esc for normal mode (Esc there stops the model), i to type again. /vim turns them off."
    } else {
        "The usual keys in the input again."
    }.to_string())
}

fn mouse(arg: &str, session: &mut dyn Session) -> Outcome {
    let on = if arg == "on" || arg == "off" {
        arg == "on"
    } else {
        !session.mouse()
    };
    session.set_mouse(on);
    Outcome::one(if on {
        "Mouse on: the wheel scrolls the conversation and a drag copies (Option-drag selects as the terminal does). /mouse turns it off."
    } else {
        "Mouse off: select and copy as the terminal does; PgUp and PgDn scroll. /mouse turns it on."
    }.to_string())
}

/// `/help`: the commands by what they are for, then the keys in as many columns as the width takes
/// (`ui.Interactive.help`, keys from `tui.SHORTCUTS` with the two `ui.py` adds at `2173`).
fn help(session: &dyn Session) -> Vec<String> {
    let mut out = Vec::new();
    let name_w = COMMAND_GROUPS
        .iter()
        .flat_map(|(_, group)| group.iter())
        .map(|(name, _)| name.chars().count() + 2)
        .max()
        .unwrap_or(0);
    for (n, (title, group)) in COMMAND_GROUPS.iter().enumerate() {
        if n > 0 {
            out.push(String::new());
        }
        out.push((*title).to_string());
        for (name, about) in *group {
            out.push(format!("{:<name_w$}  {}", format!("  {name}"), about));
        }
    }

    let mut keys: Vec<(&str, &str)> = SHORTCUTS.to_vec();
    keys.push(("\\ enter", "new line"));
    keys.push(("?", "these keys"));
    let key_w = keys.iter().map(|(k, _)| k.chars().count()).max().unwrap_or(0);
    let what_w = keys.iter().map(|(_, w)| w.chars().count()).max().unwrap_or(0);
    let room = session.width().saturating_sub(4);
    let cols = ((room + 2) / (key_w + what_w + 4)).clamp(1, 3);
    let rows = keys.len().div_ceil(cols);

    out.push(String::new());
    out.push("Keys".to_string());
    for r in 0..rows {
        let mut line = String::from("  ");
        for c in 0..cols {
            let i = c * rows + r;
            let (key, what) = keys.get(i).copied().unwrap_or(("", ""));
            write!(line, "{key:<key_w$}  {what:<what_w$}  ").unwrap();
        }
        out.push(line.trim_end().to_string());
    }
    out
}

const SHORTCUTS: &[(&str, &str)] = &[
    ("/", "commands"),
    ("@", "mention a file"),
    ("!", "shell command"),
    ("enter", "send"),
    ("alt+enter", "new line"),
    ("↑ ↓", "history"),
    ("ctrl+r", "search history"),
    ("ctrl+g", "edit in $EDITOR"),
    ("alt+p", "switch model"),
    ("esc", "stop the model"),
    ("esc esc", "rewind, or clear"),
    ("ctrl+o", "command output"),
    ("ctrl+v", "paste an image"),
    ("pgup pgdn", "scroll"),
    ("ctrl+f", "search"),
    ("alt+↑ ↓", "your messages"),
    ("ctrl+l", "redraw"),
    ("ctrl+d", "quit"),
];

// ---------------------------------------------------------------------------------------------------------------------
// Small helpers (the shapes `ui.py` gets from rich and difflib).
// ---------------------------------------------------------------------------------------------------------------------

/// Python's `{:,}`: three digits a group, a comma between (`1066` -> `1,066`).
pub fn commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Cut to *width* display cells, ending in an ellipsis (X E7). Delegates to the layout helper so CJK/emoji
/// text is measured in cells, not characters.
fn fit(text: &str, width: usize) -> String {
    crate::layout::fit(text, width)
}

/// Python's `repr` of a string, as `f"No MCP server is called {arg!r}"` uses it: single quotes, escaped.
fn python_repr(text: &str) -> String {
    if !text.contains('\'') {
        return format!("'{text}'");
    }
    if !text.contains('"') {
        return format!("\"{text}\"");
    }
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// The closest of the 23 names (`difflib.get_close_matches(cmd, ..., n=1)`, cutoff 0.6).
fn close_match(cmd: &str) -> Option<&'static str> {
    let names = menu_names();
    names
        .into_iter()
        .map(|name| (similarity(cmd, name), name))
        .filter(|(score, _)| *score > 0.6)
        .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap())
        .map(|(_, name)| name)
}

/// Up to *n* names at least *cutoff* similar, best first (`difflib.get_close_matches`).
fn close_matches<'a>(word: &str, candidates: &'a [String], n: usize, cutoff: f64) -> Vec<&'a str> {
    let mut scored: Vec<(f64, usize, &str)> = candidates
        .iter()
        .enumerate()
        .map(|(i, candidate)| (similarity(word, candidate), i, candidate.as_str()))
        .filter(|(score, _, _)| *score >= cutoff)
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then(a.1.cmp(&b.1)));
    scored.into_iter().take(n).map(|(_, _, name)| name).collect()
}

/// The names the `/` menu lists, aliases included so `/exit` is suggested too (`menu_commands`).
fn menu_names() -> Vec<&'static str> {
    let mut names = command_names();
    names.extend(["/exit", "/clear", "/branch"]);
    names
}

/// `difflib.SequenceMatcher.ratio()`: twice the longest common subsequence over the two lengths.
fn similarity(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut best = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        let mut previous = 0;
        for j in 1..=b.len() {
            let old = best[j];
            best[j] = if a[i - 1] == b[j - 1] {
                previous + 1
            } else {
                best[j].max(best[j - 1])
            };
            previous = old;
        }
    }
    let matches = best[b.len()] as f64;
    2.0 * matches / (a.len() + b.len()) as f64
}

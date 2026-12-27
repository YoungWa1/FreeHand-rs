//! `superagent.json`, state-directory and FreeHand-home resolution, and the panel's `web.json` (§2.5, §5.1, §7.1).
//!
//! Two directories exist and must not be confused: the SuperAgent state directory
//! (`$FREEHAND_SUPERAGENT_STATE_DIR`, default `~/.freehand-superagent`) owns the SQLite database, the lock,
//! `superagent.json`, `work/`, `reports/`, `gh/`, `spool/`, logs and the panel token; the Worker's
//! `FREEHAND_HOME` is the user's FreeHand configuration directory and holds `config.json`/`auth.json`/
//! `extras.json`/`sessions/` (§2.5 priority table). `executor.freehandHome` pins the chosen home explicitly.

use std::env;
use std::path::{Path, PathBuf};

use freehand_core::fsutil;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{canonical_json, sha256_hex, AcceptMode};
use crate::policy::{policy_version, PolicyConfig};

pub const STATE_DIR_ENV: &str = "FREEHAND_SUPERAGENT_STATE_DIR";
pub const HOME_ENV: &str = "FREEHAND_HOME";
pub const DEFAULT_STATE_DIR: &str = ".freehand-superagent";
pub const DEFAULT_PANEL_PORT: u16 = 0;
pub const MAX_WORKERS_CAP: usize = 8;
pub const TIMEOUT_CAP_SECONDS: u64 = 4 * 3600;
pub const POLL_MIN_SECONDS: u64 = 15;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct EvalConfig {
    #[serde(rename = "acceptMode")]
    pub accept_mode: AcceptMode,
    #[serde(rename = "timeoutSeconds")]
    pub timeout_seconds: u64,
    pub model: Option<String>,
    pub route: Option<String>,
    #[serde(rename = "contextItems")]
    pub context_items: usize,
}

impl Default for EvalConfig {
    fn default() -> Self {
        Self {
            accept_mode: AcceptMode::Observe,
            timeout_seconds: 900,
            model: None,
            route: None,
            context_items: 6,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ExecutorConfig {
    #[serde(rename = "maxWorkers")]
    pub max_workers: usize,
    #[serde(rename = "timeoutSeconds")]
    pub timeout_seconds: u64,
    #[serde(rename = "idleBackgroundMinutes")]
    pub idle_background_minutes: u64,
    pub root: String,
    pub prepare: String,
    #[serde(rename = "blockedCommands")]
    pub blocked_commands: Vec<String>,
    /// `inherit` (default, uses the Worker home's `extras.json` gate) or `yolo` (explicit `--yolo` for Workers).
    pub approval: String,
    /// The FreeHand home the Worker runs with (§2.5). Written by `init`; `None` means probe.
    #[serde(rename = "freehandHome")]
    pub freehand_home: Option<String>,
    #[serde(rename = "stallSeconds")]
    pub stall_seconds: u64,
    #[serde(rename = "autoKillStalled")]
    pub auto_kill_stalled: bool,
    #[serde(rename = "graceSeconds")]
    pub grace_seconds: u64,
    /// Automatic re-launch once after a transient Worker `status:error` (default 1, §6.5).
    #[serde(rename = "autoRetryTransient")]
    pub auto_retry_transient: u32,
}

impl Default for ExecutorConfig {
    fn default() -> Self {
        Self {
            max_workers: 2,
            timeout_seconds: 1800,
            idle_background_minutes: 30,
            root: "work".into(),
            prepare: String::new(),
            blocked_commands: Vec::new(),
            approval: "inherit".into(),
            freehand_home: None,
            stall_seconds: 300,
            auto_kill_stalled: true,
            grace_seconds: 10,
            auto_retry_transient: 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GithubSourceConfig {
    pub enabled: bool,
    pub repository: String,
    pub cli: String,
    #[serde(rename = "pollSeconds")]
    pub poll_seconds: u64,
    #[serde(rename = "followDays")]
    pub follow_days: u64,
}

impl Default for GithubSourceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            repository: String::new(),
            cli: "gh".into(),
            poll_seconds: 60,
            follow_days: 14,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LocalfileSourceConfig {
    pub enabled: bool,
    /// Empty strings mean `<state>/spool/inbox`, `.../outbox`, `.../processed`.
    pub inbox: String,
    pub outbox: String,
    pub processed: String,
}

impl Default for LocalfileSourceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            inbox: String::new(),
            outbox: String::new(),
            processed: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SourcesConfig {
    pub github: GithubSourceConfig,
    pub localfile: LocalfileSourceConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PanelConfig {
    pub enabled: bool,
    pub port: u16,
}

impl Default for PanelConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: DEFAULT_PANEL_PORT,
        }
    }
}

/// The whole `superagent.json`: Policy + execution settings + Source connections + panel (§5.1).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SuperAgentConfig {
    pub eval: EvalConfig,
    pub policy: PolicyConfig,
    pub executor: ExecutorConfig,
    pub sources: SourcesConfig,
    pub panel: PanelConfig,
    /// Optional prompt overrides edited in the panel Prompts group (empty = built-in text only).
    pub prompts: PromptsConfig,
}

/// Prompt overrides (panel Prompts group). Extra text is appended to the built-in Worker / assessor prompts;
/// changing it does not change the Policy version.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct PromptsConfig {
    pub worker_extra: String,
    pub assess_extra: String,
}

/// Prompt length cap (bytes).
pub const PROMPT_EXTRA_MAX_BYTES: usize = 16 * 1024;

impl SuperAgentConfig {
    pub fn policy_version(&self) -> String {
        policy_version(&self.policy, self.eval.accept_mode)
    }

    /// Full-config revision for the panel's optimistic locking (`PUT settings/<block>` → 409 on mismatch).
    pub fn revision(&self) -> String {
        let value = serde_json::to_value(self).unwrap_or(Value::Null);
        sha256_hex(canonical_json(&value).as_bytes())
    }

    pub fn effective_max_workers(&self) -> usize {
        self.executor.max_workers.clamp(1, MAX_WORKERS_CAP)
    }

    pub fn effective_timeout_seconds(&self) -> u64 {
        self.executor.timeout_seconds.clamp(1, TIMEOUT_CAP_SECONDS)
    }
}

/// `user_home()` by the same rule as `freehand_session::paths::paths.rs:46-83`: Windows `USERPROFILE`, then
/// `HOMEDRIVE`+`HOMEPATH` (with `HOME` taking over), then `HOME`; Unix `HOME` first. `None` falls back to `.`.
pub fn user_home() -> PathBuf {
    let nonempty = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
    #[cfg(windows)]
    {
        if let Some(value) = nonempty("USERPROFILE") {
            return PathBuf::from(value);
        }
        if nonempty("HOMEPATH").is_some() {
            if let Some(home) = nonempty("HOME") {
                return PathBuf::from(home);
            }
            let mut joined = nonempty("HOMEDRIVE").unwrap_or_default();
            joined.push(nonempty("HOMEPATH").unwrap_or_default());
            return PathBuf::from(joined);
        }
        if let Some(value) = nonempty("HOME") {
            return PathBuf::from(value);
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(value) = nonempty("HOME") {
            return PathBuf::from(value);
        }
        if let Some(value) = nonempty("USERPROFILE") {
            return PathBuf::from(value);
        }
        if let (Some(drive), Some(path)) = (nonempty("HOMEDRIVE"), nonempty("HOMEPATH")) {
            let mut joined = drive;
            joined.push(path);
            return PathBuf::from(joined);
        }
    }
    PathBuf::from(".")
}

/// `$FREEHAND_SUPERAGENT_STATE_DIR` (or `--dir`), default `~/.freehand-superagent` (§2.5).
pub fn state_dir_from(flag: Option<&Path>) -> PathBuf {
    if let Some(path) = flag {
        return path.to_path_buf();
    }
    if let Some(value) = env::var_os(STATE_DIR_ENV).filter(|value| !value.is_empty()) {
        return PathBuf::from(value);
    }
    user_home().join(DEFAULT_STATE_DIR)
}

/// The CLI FreeHand home (`$FREEHAND_HOME`, else `~/.freehand`) by `freehand_session::paths::home`.
pub fn cli_home() -> PathBuf {
    freehand_session::paths::home()
}

/// The desktop shell's data directory (`desktop/src/main.ts::serviceHome`): `%LOCALAPPDATA%\FreeHand-rs\.freehand-home`
/// on Windows, `appData/FreeHand-rs/.freehand-home` elsewhere.
pub fn desktop_home() -> PathBuf {
    #[cfg(windows)]
    {
        let base = env::var_os("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| user_home().join("AppData").join("Local"));
        base.join("FreeHand-rs").join(".freehand-home")
    }
    #[cfg(target_os = "macos")]
    {
        user_home()
            .join("Library")
            .join("Application Support")
            .join("FreeHand-rs")
            .join(".freehand-home")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let base = env::var_os("XDG_DATA_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| user_home().join(".local").join("share"));
        base.join("FreeHand-rs").join(".freehand-home")
    }
}

/// What one candidate FreeHand home contains (§2.5 init/doctor check table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeProbe {
    pub path: PathBuf,
    pub auth_json: bool,
    pub extras_json: bool,
    pub config_json: bool,
    pub sessions_dir: bool,
}

impl HomeProbe {
    pub fn score(&self) -> usize {
        [self.auth_json, self.extras_json, self.config_json, self.sessions_dir]
            .iter()
            .filter(|flag| **flag)
            .count()
    }
    pub fn describe(&self) -> String {
        format!(
            "{} (auth.json={} extras.json={} config.json={} sessions/={})",
            self.path.display(),
            self.auth_json,
            self.extras_json,
            self.config_json,
            self.sessions_dir
        )
    }
}

pub fn probe_home(path: &Path) -> HomeProbe {
    HomeProbe {
        path: path.to_path_buf(),
        auth_json: path.join("auth.json").is_file(),
        extras_json: path.join("extras.json").is_file(),
        config_json: path.join("config.json").is_file(),
        sessions_dir: path.join("sessions").is_dir(),
    }
}

/// Resolve the Worker's `FREEHAND_HOME` by the §2.5 priority table. Source is `flag`, `config`, `env`, or
/// `probe:cli` / `probe:desktop` (init/doctor ask the user to pin it with `--freehand-home`).
pub fn resolve_freehand_home(cfg: &SuperAgentConfig, flag: Option<&Path>) -> (PathBuf, &'static str) {
    if let Some(path) = flag {
        return (path.to_path_buf(), "flag");
    }
    if let Some(configured) = cfg
        .executor
        .freehand_home
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        return (PathBuf::from(configured), "config");
    }
    if let Some(value) = env::var_os(HOME_ENV).filter(|value| !value.is_empty()) {
        return (PathBuf::from(value), "env");
    }
    let cli = probe_home(&cli_home());
    let desktop = probe_home(&desktop_home());
    if desktop.score() > cli.score() {
        (desktop.path, "probe:desktop")
    } else {
        (cli.path, "probe:cli")
    }
}

pub fn config_path(state_dir: &Path) -> PathBuf {
    state_dir.join("superagent.json")
}
pub fn db_path(state_dir: &Path) -> PathBuf {
    state_dir.join("superagent.sqlite3")
}
pub fn lock_path(state_dir: &Path) -> PathBuf {
    state_dir.join("superagent.lock")
}
pub fn web_json_path(state_dir: &Path) -> PathBuf {
    state_dir.join("web.json")
}
pub fn gh_config_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("gh")
}
pub fn reports_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("reports")
}
pub fn log_path(state_dir: &Path) -> PathBuf {
    state_dir.join("log").join("superagent.log")
}

/// Trusted root for raw Worker stdout event logs (`<state>/log/runner`), one file per Assignment.
/// This must stay under the state directory: a Ticket workdir may be filled by `executor.prepare` from an
/// untrusted repository, where `.runner` or `events.ndjson` could be a symlink/reparse point.
pub fn runner_events_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("log").join("runner")
}

/// Percent-encode one identifier into a single safe path segment: ASCII alphanumerics, `_` and `-` stay
/// verbatim, every other byte becomes `%XX` (so `.`, path separators, `:` and whitespace can never appear;
/// the encoding is injective). Empty input becomes `%00`, and Windows reserved device names get a `%`
/// prefix so they cannot name a directory or file.
fn runner_event_segment(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    if out.is_empty() {
        return "%00".to_string();
    }
    let upper = out.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && matches!(upper.as_bytes()[3], b'1'..=b'9'));
    if reserved {
        out.insert(0, '%');
    }
    out
}

/// Event log for one Assignment: `<state>/log/runner/<ticket-short>/<assignment-id>.ndjson`.
/// Only the trusted state directory and encoded identifiers are joined, so the result can never escape
/// [`runner_events_dir`] whatever strings the caller passes.
pub fn runner_events_path(state_dir: &Path, ticket_short: &str, assignment_id: &str) -> PathBuf {
    runner_events_dir(state_dir)
        .join(runner_event_segment(ticket_short))
        .join(format!("{}.ndjson", runner_event_segment(assignment_id)))
}
pub fn spool_dir(state_dir: &Path, configured: &str, default_name: &str) -> PathBuf {
    if configured.trim().is_empty() {
        state_dir.join("spool").join(default_name)
    } else {
        PathBuf::from(configured)
    }
}

/// Work root: `executor.root` when absolute, else below the state directory (default `<state>/work`).
pub fn work_root(state_dir: &Path, cfg: &SuperAgentConfig) -> PathBuf {
    let root = Path::new(cfg.executor.root.trim());
    if root.as_os_str().is_empty() {
        state_dir.join("work")
    } else if root.is_absolute() {
        root.to_path_buf()
    } else {
        state_dir.join(root)
    }
}

/// Load `superagent.json`. A missing file is the safe default configuration (observe mode, localfile on,
/// gate inherited); a corrupt file is an error and never silently replaced.
pub fn load_config(state_dir: &Path) -> Result<SuperAgentConfig, String> {
    let path = config_path(state_dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(SuperAgentConfig::default()),
        Err(error) => return Err(format!("{} cannot be read ({error})", path.display())),
    };
    serde_json::from_str(&text).map_err(|error| format!("{} is not valid superagent JSON ({error})", path.display()))
}

/// Write `superagent.json` atomically (unique temp + fsync + rename); mode/ACL restricted to the owner.
pub fn save_config(state_dir: &Path, cfg: &SuperAgentConfig) -> Result<(), String> {
    std::fs::create_dir_all(state_dir).map_err(|error| format!("cannot create {}: {error}", state_dir.display()))?;
    let text = serde_json::to_string_pretty(cfg).map_err(|error| error.to_string())? + "\n";
    let path = config_path(state_dir);
    fsutil::write_atomic_unique(&path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    fsutil::restrict_owner(&path, false);
    Ok(())
}

/// Configuration problems `init`/`doctor`/`status` report (each is config-fixable → exit code 3, §6.6).
pub fn validate(cfg: &SuperAgentConfig) -> Vec<String> {
    let mut problems = Vec::new();
    if cfg.prompts.worker_extra.len() > PROMPT_EXTRA_MAX_BYTES {
        problems.push(format!(
            "prompts.workerExtra is {} bytes, above {PROMPT_EXTRA_MAX_BYTES}",
            cfg.prompts.worker_extra.len()
        ));
    }
    if cfg.prompts.assess_extra.len() > PROMPT_EXTRA_MAX_BYTES {
        problems.push(format!(
            "prompts.assessExtra is {} bytes, above {PROMPT_EXTRA_MAX_BYTES}",
            cfg.prompts.assess_extra.len()
        ));
    }
    if cfg.executor.max_workers == 0 || cfg.executor.max_workers > MAX_WORKERS_CAP {
        problems.push(format!(
            "executor.maxWorkers {} is outside 1..={MAX_WORKERS_CAP}",
            cfg.executor.max_workers
        ));
    }
    if cfg.executor.timeout_seconds == 0 || cfg.executor.timeout_seconds > TIMEOUT_CAP_SECONDS {
        problems.push(format!(
            "executor.timeoutSeconds {} is outside 1..={TIMEOUT_CAP_SECONDS}",
            cfg.executor.timeout_seconds
        ));
    }
    if !matches!(cfg.executor.approval.as_str(), "inherit" | "yolo") {
        problems.push(format!(
            "executor.approval `{}` is not inherit or yolo",
            cfg.executor.approval
        ));
    }
    for (name, value) in [
        (
            "listedUnaddressed",
            &cfg.policy.sources.github.admission.issues.listed_unaddressed,
        ),
        (
            "listedUnaddressed",
            &cfg.policy.sources.github.admission.pulls.listed_unaddressed,
        ),
        (
            "listedUnaddressed",
            &cfg.policy.sources.github.admission.comments.listed_unaddressed,
        ),
        (
            "listedUnaddressed",
            &cfg.policy.sources.github.admission.ci.listed_unaddressed,
        ),
        (
            "listedUnaddressed",
            &cfg.policy.sources.localfile.admission.listed_unaddressed,
        ),
    ] {
        check_cell(name, value, &mut problems);
    }
    for (scope, table) in [
        ("issues", &cfg.policy.sources.github.admission.issues),
        ("pulls", &cfg.policy.sources.github.admission.pulls),
        ("comments", &cfg.policy.sources.github.admission.comments),
        ("ci", &cfg.policy.sources.github.admission.ci),
    ] {
        check_cell(
            &format!("{scope}.unlistedAddressed"),
            &table.unlisted_addressed,
            &mut problems,
        );
        check_cell(
            &format!("{scope}.unlistedUnaddressed"),
            &table.unlisted_unaddressed,
            &mut problems,
        );
    }
    check_cell(
        "localfile.unlistedAddressed",
        &cfg.policy.sources.localfile.admission.unlisted_addressed,
        &mut problems,
    );
    check_cell(
        "localfile.unlistedUnaddressed",
        &cfg.policy.sources.localfile.admission.unlisted_unaddressed,
        &mut problems,
    );
    if cfg.sources.github.enabled {
        let repo = cfg.sources.github.repository.trim();
        let parts: Vec<&str> = repo.split('/').collect();
        if parts.len() != 2 || parts.iter().any(|part| part.is_empty()) {
            problems.push(format!("sources.github.repository `{repo}` is not owner/name"));
        }
        if cfg.sources.github.cli.trim().is_empty() {
            problems.push("sources.github.cli is empty".to_string());
        }
    }
    problems
}

fn check_cell(name: &str, value: &str, problems: &mut Vec<String>) {
    if !matches!(value, "explicit" | "inferred" | "ignore") {
        problems.push(format!(
            "admission cell {name} `{value}` is not explicit, inferred or ignore"
        ));
    }
}

/// `web.json`: the panel rendezvous (fields shaped after `freehand web`'s `web.json`, §3.3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WebState {
    pub url: String,
    pub token: String,
    #[serde(default)]
    pub pid: u32,
    /// Creation marker of the daemon named by `pid` (review S-3): `stop-daemon`/`restart` compare it before
    /// killing, so a recycled pid is skipped instead of taking an unrelated process tree with it.
    #[serde(default)]
    pub pid_started: String,
    /// Executable file name of the daemon named by `pid` (see `pid_started`).
    #[serde(default)]
    pub pid_image: String,
    #[serde(default)]
    pub build: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub started: f64,
}

impl WebState {
    /// The recorded daemon identity, or `None` for a `web.json` written by an older build.
    pub fn pid_identity(&self) -> Option<crate::process_id::ProcessIdentity> {
        crate::process_id::ProcessIdentity::from_stored(Some(self.pid_started.as_str()), Some(self.pid_image.as_str()))
    }
}

/// Write the panel rendezvous with owner-only permissions (0600 / narrowed ACL, §7.1).
pub fn write_web_state(state_dir: &Path, state: &WebState) -> Result<(), String> {
    std::fs::create_dir_all(state_dir).map_err(|error| format!("cannot create {}: {error}", state_dir.display()))?;
    let path = web_json_path(state_dir);
    let text = serde_json::to_string_pretty(state).map_err(|error| error.to_string())? + "\n";
    fsutil::write_atomic_unique(&path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    restrict_once(&path, false);
    restrict_once(state_dir, true);
    Ok(())
}

/// Paths this process already narrowed with `restrict_owner`. On Windows that call spawns `icacls`, and the
/// panels, the logger and every `gh` poll would otherwise repeat it for the same directory thousands of times
/// (review S-2).
static RESTRICTED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// [`restrict_owner`] once per path and process: state directory, database, log, reports and `gh` config all
/// stay owner-only even when the panel is disabled or the daemon runs with `--once` (review S-2). Only a
/// successful restriction is remembered: a transient failure (icacls missing, a file still being written) is
/// retried on the next call instead of being written off forever.
pub fn restrict_once(path: &Path, directory: bool) {
    {
        let seen = RESTRICTED.lock().unwrap_or_else(|e| e.into_inner());
        if seen.iter().any(|entry| entry == path) {
            return;
        }
    }
    if fsutil::try_restrict_owner(path, directory) {
        RESTRICTED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(path.to_path_buf());
    }
}

pub fn read_web_state(state_dir: &Path) -> Option<WebState> {
    let text = std::fs::read_to_string(web_json_path(state_dir)).ok()?;
    let state: WebState = serde_json::from_str(&text).ok()?;
    if state.url.is_empty() || state.token.is_empty() {
        return None;
    }
    Some(state)
}

/// Current crates build label for `web.json` (same shape as `web --background`'s build field).
pub fn build_label() -> String {
    format!("freehand-superagent {}", env!("CARGO_PKG_VERSION"))
}

/// Injectable clock (epoch seconds) shared by the runtime, runner and effect tests.
pub type RuntimeClock = std::sync::Arc<dyn Fn() -> f64 + Send + Sync>;

#[cfg(test)]
mod tests {
    use super::*;

    /// `restrict_once` must remember only a restriction that really succeeded: a failed attempt (here a path that
    /// does not exist) is not cached, so the next call tries again; a success is cached, so repeated calls (every
    /// `gh` poll, every log write) do not re-run `icacls`.
    #[test]
    fn restrict_once_caches_only_a_successful_restriction() {
        let root = std::env::temp_dir().join(format!("fh-restrict-once-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let missing = root.join("does-not-exist");
        restrict_once(&missing, false);
        let cached = |path: &Path| {
            RESTRICTED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|entry| entry == path)
        };
        if std::env::var_os("FREEHAND_SKIP_ACL").is_none() {
            assert!(!cached(&missing), "a failed restriction must not be remembered");
        }
        let file = root.join("secret.txt");
        std::fs::write(&file, b"x").unwrap();
        restrict_once(&file, false);
        assert!(cached(&file), "a successful restriction is remembered");
        restrict_once(&file, false);
        assert_eq!(
            RESTRICTED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter(|entry| *entry == &file)
                .count(),
            1,
            "the success is recorded once"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn defaults_match_section_5_1_and_6_4() {
        let cfg = SuperAgentConfig::default();
        assert_eq!(cfg.eval.accept_mode, AcceptMode::Observe);
        assert_eq!(cfg.executor.max_workers, 2);
        assert_eq!(cfg.executor.timeout_seconds, 1800);
        assert_eq!(cfg.executor.approval, "inherit");
        assert!(cfg.sources.localfile.enabled);
        assert!(!cfg.sources.github.enabled);
        assert!(validate(&cfg).is_empty());
        assert_eq!(cfg.effective_max_workers(), 2);
        assert_eq!(
            SuperAgentConfig {
                executor: ExecutorConfig {
                    max_workers: 99,
                    ..Default::default()
                },
                ..Default::default()
            }
            .effective_max_workers(),
            8
        );
    }

    #[test]
    fn validation_reports_config_problems() {
        let mut cfg = SuperAgentConfig::default();
        cfg.executor.approval = "maybe".into();
        cfg.policy.sources.github.admission.issues.unlisted_addressed = "yes".into();
        cfg.sources.github.enabled = true;
        cfg.sources.github.repository = "no-slash".into();
        let problems = validate(&cfg);
        assert!(problems.iter().any(|p| p.contains("approval")));
        assert!(problems.iter().any(|p| p.contains("unlistedAddressed")));
        assert!(problems.iter().any(|p| p.contains("owner/name")));
    }

    #[test]
    fn policy_version_ignores_connection_and_executor_settings() {
        let cfg = SuperAgentConfig::default();
        let v1 = cfg.policy_version();
        let mut changed = cfg.clone();
        changed.executor.max_workers = 4;
        changed.sources.github.repository = "owner/name".into();
        changed.sources.github.poll_seconds = 30;
        assert_eq!(changed.policy_version(), v1);
        assert_ne!(changed.revision(), cfg.revision());
        changed.eval.accept_mode = AcceptMode::Auto;
        assert_ne!(changed.policy_version(), v1);
        changed.policy.rules.push(crate::policy::Rule {
            id: "r".into(),
            title: "t".into(),
            when: "w".into(),
            instructions: String::new(),
            enabled: true,
        });
        assert_ne!(
            changed.policy_version(),
            SuperAgentConfig {
                eval: EvalConfig {
                    accept_mode: AcceptMode::Auto,
                    ..Default::default()
                },
                ..Default::default()
            }
            .policy_version()
        );
    }

    #[test]
    fn state_dir_and_web_state_respect_injected_values() {
        let base = std::env::temp_dir().join(format!("fh-sa-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(state_dir_from(Some(&base)), base);
        std::fs::create_dir_all(&base).unwrap();
        save_config(&base, &SuperAgentConfig::default()).unwrap();
        let loaded = load_config(&base).unwrap();
        assert_eq!(loaded, SuperAgentConfig::default());
        assert!(load_config(&base.join("missing")).unwrap() == SuperAgentConfig::default());
        let state = WebState {
            url: "http://127.0.0.1:1/?token=x".into(),
            token: "tok".into(),
            pid: 7,
            pid_started: "133000000000000000".into(),
            pid_image: "freehand-rs.exe".into(),
            build: build_label(),
            version: "v".into(),
            started: 1.0,
        };
        write_web_state(&base, &state).unwrap();
        assert_eq!(read_web_state(&base), Some(state));
        std::fs::write(config_path(&base), "{not json").unwrap();
        assert!(load_config(&base).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn runner_events_live_under_state_dir_and_encode_identifiers() {
        let state = Path::new("state");
        let root = runner_events_dir(state);
        assert_eq!(root, state.join("log").join("runner"));
        assert_eq!(
            runner_events_path(state, "fix-login-0001", "as_0123456789ab"),
            root.join("fix-login-0001").join("as_0123456789ab.ndjson")
        );
        for (short, assignment) in [
            ("../../outside", "../../../etc/passwd"),
            ("..", "."),
            ("a/b\\c", "x:y*z?"),
            ("", ""),
            ("CON", "NUL"),
            ("C:\\Windows\\System32", "\\\\server\\share"),
        ] {
            let path = runner_events_path(state, short, assignment);
            assert!(path.starts_with(&root), "{} escaped {}", path.display(), root.display());
            let relative = path.strip_prefix(&root).unwrap();
            let components: Vec<_> = relative.components().collect();
            assert_eq!(components.len(), 2, "{} has unexpected depth", path.display());
            for component in components {
                let std::path::Component::Normal(part) = component else {
                    panic!("unexpected component {component:?} in {}", path.display());
                };
                let text = part.to_string_lossy();
                assert!(!text.is_empty() && text != "." && text != "..", "{text}");
                assert!(
                    text.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '%' | '.')),
                    "unsafe character in {text}"
                );
                assert!(!text.ends_with('.') && !text.ends_with(' '), "unsafe ending in {text}");
            }
        }
        // Encoding is injective, so distinct identifiers never share a logs directory or file.
        assert_ne!(
            runner_events_path(state, "a/b", "as_1"),
            runner_events_path(state, "a_b", "as_1")
        );
        assert_ne!(
            runner_events_path(state, "fix-0001", "as/1"),
            runner_events_path(state, "fix-0001", "as_1")
        );
        // Windows reserved device names cannot become a directory or file name.
        assert_eq!(
            runner_events_path(state, "CON", "NUL"),
            root.join("%CON").join("%NUL.ndjson")
        );
    }
}

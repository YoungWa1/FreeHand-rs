//! `superagent init` / `doctor` / `status`: config-vs-runtime checks and the four-level exit code (§2.5/§6.6).
//!
//! Exit codes for `status` (order fixed 3 → 2 → 1 → 0): `3` configuration is not satisfied (fixable by
//! configuration, whether or not the daemon runs), `2` the daemon runs but a component reports an error,
//! `1` configuration is satisfied but the daemon is not answering, `0` healthy.

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use crate::config::{self, HomeProbe, SuperAgentConfig};
use crate::model::{random_hex, TicketState};
use crate::sources::github;
use crate::store::Store;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckItem {
    pub name: String,
    pub level: &'static str,
    pub detail: String,
    pub fix: Option<String>,
}

impl CheckItem {
    pub fn ok(name: &str, detail: impl Into<String>) -> CheckItem {
        CheckItem {
            name: name.to_string(),
            level: "ok",
            detail: detail.into(),
            fix: None,
        }
    }
    pub fn info(name: &str, detail: impl Into<String>) -> CheckItem {
        CheckItem {
            name: name.to_string(),
            level: "info",
            detail: detail.into(),
            fix: None,
        }
    }
    pub fn warn(name: &str, detail: impl Into<String>, fix: Option<&str>) -> CheckItem {
        CheckItem {
            name: name.to_string(),
            level: "warn",
            detail: detail.into(),
            fix: fix.map(str::to_string),
        }
    }
    pub fn error(name: &str, detail: impl Into<String>, fix: Option<&str>) -> CheckItem {
        CheckItem {
            name: name.to_string(),
            level: "error",
            detail: detail.into(),
            fix: fix.map(str::to_string),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorReport {
    pub checks: Vec<CheckItem>,
    pub state_dir: PathBuf,
    pub freehand_home: PathBuf,
    pub home_source: &'static str,
}

impl DoctorReport {
    pub fn errors(&self) -> usize {
        self.checks.iter().filter(|item| item.level == "error").count()
    }
    pub fn warnings(&self) -> usize {
        self.checks.iter().filter(|item| item.level == "warn").count()
    }
    /// `3` when any config-level error exists (same code `status` gives), else `0`.
    pub fn exit_code(&self) -> u8 {
        if self.errors() > 0 {
            3
        } else {
            0
        }
    }
    pub fn to_json(&self) -> Value {
        json!({
            "stateDir": self.state_dir,
            "freehandHome": self.freehand_home,
            "homeSource": self.home_source,
            "exitCode": self.exit_code(),
            "errors": self.errors(),
            "warnings": self.warnings(),
            "checks": self.checks.iter().map(|item| json!({
                "name": item.name, "level": item.level, "detail": item.detail, "fix": item.fix
            })).collect::<Vec<_>>(),
        })
    }
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for item in &self.checks {
            text.push_str(&format!("[{}] {}: {}\n", item.level, item.name, item.detail));
            if let Some(fix) = &item.fix {
                text.push_str(&format!("       fix: {fix}\n"));
            }
        }
        text.push_str(&format!(
            "stateDir={} freehandHome={} (source={}) errors={} warnings={}\n",
            self.state_dir.display(),
            self.freehand_home.display(),
            self.home_source,
            self.errors(),
            self.warnings()
        ));
        text
    }
}

/// The state of the Worker home's approval gate (`extras.json`), distinguishing missing from corrupt (§7.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateInfo {
    pub present: bool,
    pub valid: bool,
    pub enabled: bool,
    pub mode: String,
    pub effective: bool,
    /// Config-level problem when `extras.json` is missing/corrupt/unknown-mode/disabled/yolo.
    pub problem: Option<String>,
}

pub fn gate_info(home: &Path) -> GateInfo {
    let path = freehand_routing::config::config_path(home);
    if !path.is_file() {
        return GateInfo {
            present: false,
            valid: true,
            enabled: false,
            mode: String::new(),
            effective: false,
            problem: Some(format!(
                "{} is missing: the approval gate is not installed (Approval.enabled defaults to false). Run `freehand-rs --setup` for this home.",
                path.display()
            )),
        };
    }
    match freehand_routing::config::load(home) {
        Err(error) => GateInfo {
            present: true,
            valid: false,
            enabled: false,
            mode: String::new(),
            effective: false,
            problem: Some(format!("extras.json is corrupt (fail closed): {error}")),
        },
        Ok(extras) => {
            let mode_known = freehand_core::gate::mode_is_known(&extras.approval.mode);
            let enabled = extras.approval.enabled;
            let effective = mode_known && freehand_core::gate::enforces_policy(enabled, &extras.approval.mode);
            let problem = if !mode_known {
                Some(format!(
                    "unknown approval.mode `{}` in extras.json (expected deny, ask, yolo or off)",
                    extras.approval.mode
                ))
            } else if !enabled {
                Some("approval.enabled=false in extras.json: the approval gate is not installed".to_string())
            } else if matches!(extras.approval.mode.as_str(), "yolo" | "off") {
                Some(format!(
                    "approval.mode=`{}`: the approval gate refuses nothing",
                    extras.approval.mode
                ))
            } else {
                None
            };
            GateInfo {
                present: true,
                valid: true,
                enabled,
                mode: extras.approval.mode.clone(),
                effective,
                problem,
            }
        }
    }
}

/// Config-level gate problem for `run`/`status`: when `executor.approval` is `inherit` (the default) the
/// Worker home must install an enforcing gate (`deny`/`ask`); an explicit `yolo` downgrades it to a warning.
pub fn gate_config_problem(cfg: &SuperAgentConfig, gate: &GateInfo) -> Option<String> {
    if cfg.executor.approval == "yolo" {
        return None;
    }
    gate.problem.clone()
}

/// Missing/unreadable `auth.json` in the Worker home (the DB never stores credentials).
pub fn auth_problem(home: &Path) -> Option<String> {
    let path = freehand_session::paths::auth_json_under(home);
    if !path.is_file() {
        return Some(format!(
            "Worker home has no auth.json at {}: the Worker has no model credentials. Run `freehand-rs login` with FREEHAND_HOME set to this home (or configure routing-pool routes with api_key_env).",
            path.display()
        ));
    }
    match std::fs::read(&path) {
        Ok(bytes) if !bytes.is_empty() => None,
        Ok(_) => Some(format!("{} is empty", path.display())),
        Err(error) => Some(format!("{} cannot be read ({error})", path.display())),
    }
}

fn path_text(path: &Path) -> String {
    let text = path.to_string_lossy();
    let stripped = freehand_core::paths::strip_verbatim(&text);
    if cfg!(windows) {
        stripped.replace('/', "\\")
    } else {
        stripped
    }
}

fn git_root(cwd: &Path) -> Option<PathBuf> {
    let output = freehand_core::win::command("git")
        .args(["-c", "core.fsmonitor=false", "rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let root = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!root.is_empty()).then(|| PathBuf::from(root))
}

/// The trust key for a work root, by the same rule as `freehand-cli/src/headless.rs::project_key`.
pub fn work_root_key(work_root: &Path) -> String {
    let _ = std::fs::create_dir_all(work_root);
    let resolved = std::fs::canonicalize(work_root).unwrap_or_else(|_| work_root.to_path_buf());
    let root = git_root(&resolved).unwrap_or(resolved);
    path_text(&root)
}

fn read_home_config(home: &Path) -> Result<Value, String> {
    match std::fs::read_to_string(home.join("config.json")) {
        Ok(text) => serde_json::from_str(&text).map_err(|error| format!("config.json is not valid JSON: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(error) => Err(format!("config.json cannot be read: {error}")),
    }
}

/// Whether `projects[<work root>] == "trusted"` in the Worker home's `config.json`.
pub fn trust_state(home: &Path, work_root: &Path) -> Result<bool, String> {
    let config = read_home_config(home)?;
    let key = work_root_key(work_root);
    Ok(config
        .get("projects")
        .and_then(|projects| projects.get(&key))
        .and_then(Value::as_str)
        == Some("trusted"))
}

/// Write `projects[<work root>] = "trusted"` (used by `init --isolated` on its copied config.json).
pub fn write_trust(home: &Path, work_root: &Path) -> Result<(), String> {
    let mut config = read_home_config(home)?;
    if !config.is_object() {
        config = json!({});
    }
    let key = work_root_key(work_root);
    let object = config.as_object_mut().expect("object ensured above");
    let projects = object.entry("projects".to_string()).or_insert_with(|| json!({}));
    if !projects.is_object() {
        *projects = json!({});
    }
    projects
        .as_object_mut()
        .expect("projects object ensured above")
        .insert(key, Value::String("trusted".to_string()));
    std::fs::create_dir_all(home).map_err(|error| format!("cannot create {}: {error}", home.display()))?;
    let path = home.join("config.json");
    let text = serde_json::to_string_pretty(&config).map_err(|error| error.to_string())? + "\n";
    freehand_core::fsutil::write_atomic_unique(&path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    freehand_core::fsutil::restrict_owner(&path, false);
    Ok(())
}

/// `gh auth status` + login name under the isolated `GH_CONFIG_DIR`.
pub fn gh_auth(cli: &str, gh_dir: &Path, now: f64) -> Result<String, String> {
    let cli = if cli.trim().is_empty() { "gh" } else { cli };
    let _ = std::fs::create_dir_all(gh_dir);
    github::run_gh(cli, gh_dir, &["auth".to_string(), "status".to_string()], None, now).map_err(|error| {
        format!(
            "gh auth status failed (GH_CONFIG_DIR={}): {}",
            gh_dir.display(),
            error.message
        )
    })?;
    let text = github::run_gh(cli, gh_dir, &["api".to_string(), "user".to_string()], None, now)
        .map_err(|error| format!("gh api user failed: {}", error.message))?;
    let value: Value = serde_json::from_str(&text).map_err(|error| format!("gh api user: invalid JSON ({error})"))?;
    value
        .get("login")
        .and_then(Value::as_str)
        .filter(|login| !login.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "gh api user returned no login".to_string())
}

/// `gh api repos/<owner>/<name>` under the isolated config.
pub fn gh_repo(cli: &str, gh_dir: &Path, repo: &str, now: f64) -> Result<(), String> {
    let cli = if cli.trim().is_empty() { "gh" } else { cli };
    github::run_gh(cli, gh_dir, &["api".to_string(), format!("repos/{repo}")], None, now)
        .map(|_| ())
        .map_err(|error| format!("repository {repo} is not reachable: {}", error.message))
}

/// Problems that make `status` exit 3, whatever the daemon is doing (config-fixable checks only).
pub fn config_problems_for_status(
    cfg: &SuperAgentConfig,
    freehand_home: &Path,
    state_dir: &Path,
    now: f64,
) -> Vec<String> {
    let mut problems = config::validate(cfg);
    if let Some(problem) = auth_problem(freehand_home) {
        problems.push(problem);
    }
    let gate = gate_info(freehand_home);
    if let Some(problem) = gate_config_problem(cfg, &gate) {
        problems.push(problem);
    }
    if cfg.sources.github.enabled {
        let cli = &cfg.sources.github.cli;
        let gh_dir = config::gh_config_dir(state_dir);
        if let Err(error) = gh_auth(cli, &gh_dir, now) {
            problems.push(error);
        } else if let Err(error) = gh_repo(cli, &gh_dir, cfg.sources.github.repository.trim(), now) {
            problems.push(error);
        }
    }
    problems
}

fn dir_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".doctor-probe-{}", random_hex(4)));
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Full `doctor` check table (§2.5): every item reports ok/warn/error/info with a fix hint.
pub fn doctor(state_dir: &Path, freehand_home_flag: Option<&Path>, now: f64) -> DoctorReport {
    let mut checks: Vec<CheckItem> = Vec::new();
    if dir_writable(state_dir) {
        checks.push(CheckItem::ok(
            "state_dir",
            format!("{} is writable", state_dir.display()),
        ));
    } else {
        checks.push(CheckItem::error(
            "state_dir",
            format!("{} cannot be created or written", state_dir.display()),
            Some("pick a writable --dir or FREEHAND_SUPERAGENT_STATE_DIR"),
        ));
    }
    let cfg = match config::load_config(state_dir) {
        Ok(cfg) => {
            if !config::config_path(state_dir).is_file() {
                checks.push(CheckItem::warn(
                    "superagent.json",
                    "file missing; built-in defaults are in use (observe mode, localfile on, panel on)",
                    Some("run `freehand-rs superagent init`"),
                ));
            } else {
                checks.push(CheckItem::ok(
                    "superagent.json",
                    format!("{} loaded", config::config_path(state_dir).display()),
                ));
            }
            for problem in config::validate(&cfg) {
                checks.push(CheckItem::error(
                    "superagent.json",
                    problem,
                    Some("fix superagent.json or PUT /api/superagent/settings/<block>"),
                ));
            }
            cfg
        }
        Err(error) => {
            checks.push(CheckItem::error(
                "superagent.json",
                error,
                Some("fix or remove superagent.json to fall back to defaults"),
            ));
            SuperAgentConfig::default()
        }
    };
    match Store::open(&config::db_path(state_dir)) {
        Ok(_) => checks.push(CheckItem::ok("sqlite", "database opens (WAL, schema v1)")),
        Err(error) => checks.push(CheckItem::error(
            "sqlite",
            error,
            Some("check state-directory permissions or back up and replace a corrupt database"),
        )),
    }
    match freehand_core::lock::busy(&config::lock_path(state_dir)) {
        Ok(true) => checks.push(CheckItem::info(
            "superagent.lock",
            "held by another process (the daemon appears to be running)",
        )),
        Ok(false) => checks.push(CheckItem::ok("superagent.lock", "free (no other daemon holds it)")),
        Err(error) => checks.push(CheckItem::warn(
            "superagent.lock",
            format!("cannot probe the lock: {error}"),
            None,
        )),
    }
    let (home, source) = config::resolve_freehand_home(&cfg, freehand_home_flag);
    let cli_probe = config::probe_home(&config::cli_home());
    let desk_probe = config::probe_home(&config::desktop_home());
    checks.push(CheckItem::info(
        "home.source",
        format!(
            "selected {} (source={source}); CLI home {}; desktop home {}",
            home.display(),
            cli_probe.describe(),
            desk_probe.describe()
        ),
    ));
    if source.starts_with("probe") {
        checks.push(CheckItem::warn(
            "home.source",
            "executor.freehandHome is not pinned; the selected home was guessed from existing files",
            Some("run `freehand-rs superagent init --freehand-home <chosen home>` to pin it explicitly"),
        ));
    }
    for (label, probe) in [("CLI", &cli_probe), ("desktop", &desk_probe)] {
        if probe.path != home && probe.score() > 0 {
            checks.push(CheckItem::warn(
                "home.source",
                format!(
                    "{label} home {} is also configured (a different credential/session/gate set); selected {}",
                    probe.path.display(),
                    home.display()
                ),
                Some("pin the intended home with `superagent init --freehand-home <dir>`"),
            ));
        }
    }
    match auth_problem(&home) {
        Some(problem) => checks.push(CheckItem::error(
            "auth.json",
            problem,
            Some("run `freehand-rs login` with FREEHAND_HOME set to the selected home"),
        )),
        None => checks.push(CheckItem::ok(
            "auth.json",
            format!(
                "{} present and readable",
                freehand_session::paths::auth_json_under(&home).display()
            ),
        )),
    }
    let gate = gate_info(&home);
    if !gate.present {
        checks.push(CheckItem::error(
            "extras.json",
            format!(
                "{} missing: the approval gate will not be installed",
                freehand_routing::config::config_path(&home).display()
            ),
            Some("run `freehand-rs --setup` with FREEHAND_HOME set to the selected home"),
        ));
    } else if !gate.valid {
        checks.push(CheckItem::error(
            "extras.json",
            gate.problem
                .clone()
                .unwrap_or_else(|| "extras.json is corrupt".to_string()),
            Some("fix or replace extras.json (corrupt extras fails closed)"),
        ));
    } else if !freehand_core::gate::mode_is_known(&gate.mode) {
        checks.push(CheckItem::error(
            "approval.mode",
            format!(
                "unknown approval.mode `{}` (expected deny, ask, yolo or off)",
                gate.mode
            ),
            Some("fix approval.mode in extras.json"),
        ));
    } else if !gate.enabled {
        checks.push(CheckItem::warn(
            "approval.gate",
            "approval.enabled=false: the gate is not installed",
            Some("set approval.enabled=true, mode=deny in extras.json"),
        ));
    } else if matches!(gate.mode.as_str(), "yolo" | "off") {
        checks.push(CheckItem::warn(
            "approval.gate",
            format!("approval.mode={}: the gate refuses nothing", gate.mode),
            Some("set approval.mode=deny or ask for unattended Workers"),
        ));
    } else {
        checks.push(CheckItem::ok(
            "approval.gate",
            format!(
                "enabled, mode={} (unattended Workers refuse dangerous commands)",
                gate.mode
            ),
        ));
    }
    if cfg.executor.approval == "yolo" {
        checks.push(CheckItem::warn(
            "approval.gate",
            "executor.approval=yolo: Workers are launched with --yolo (panel/status show yolo)",
            Some("set executor.approval=inherit to use the Worker home's gate"),
        ));
    } else if cfg.executor.approval != "inherit" {
        checks.push(CheckItem::error(
            "approval.gate",
            format!("executor.approval `{}` is not inherit or yolo", cfg.executor.approval),
            Some("set executor.approval to inherit or yolo"),
        ));
    }
    let extras = freehand_routing::config::load(&home).unwrap_or_default();
    if extras.routes.is_empty() {
        checks.push(CheckItem::warn(
            "routes",
            "routing pool empty: Workers use config.json defaults",
            Some("run `freehand-rs --setup` or add routes[] to extras.json"),
        ));
    } else {
        let state = freehand_routing::config::load_state(&home);
        match freehand_routing::router::pick(&extras, &state, None, now.max(0.0) as u64) {
            Ok(Some(route)) => checks.push(CheckItem::ok("routes", format!("available: {}", route.name))),
            Ok(None) => checks.push(CheckItem::warn(
                "routes",
                "all routes are cooling down or out of daily budget",
                Some("check `freehand-rs --routes` and extras-state.json"),
            )),
            Err(error) => checks.push(CheckItem::warn("routes", error, None)),
        }
    }
    let work_root = config::work_root(state_dir, &cfg);
    match trust_state(&home, &work_root) {
        Ok(true) => checks.push(CheckItem::ok("trust", format!("{} is trusted", work_root.display()))),
        Ok(false) => checks.push(CheckItem::warn(
            "trust",
            format!(
                "{} is not trusted: project AGENTS.md/skills are left out by Workers",
                work_root.display()
            ),
            Some("run `freehand-rs` once in that folder, or `superagent init --isolated` writes trust"),
        )),
        Err(error) => checks.push(CheckItem::warn("trust", error, None)),
    }
    if cfg.sources.github.enabled {
        let gh_dir = config::gh_config_dir(state_dir);
        let cli = cfg.sources.github.cli.as_str();
        match gh_auth(cli, &gh_dir, now) {
            Ok(login) => checks.push(CheckItem::ok(
                "gh.auth",
                format!("logged in as {login} (GH_CONFIG_DIR={})", gh_dir.display()),
            )),
            Err(error) => checks.push(CheckItem::error(
                "gh.auth",
                error,
                Some("run `GH_CONFIG_DIR=<state>/gh gh auth login` or set sources.github.cli"),
            )),
        }
        match gh_repo(cli, &gh_dir, cfg.sources.github.repository.trim(), now) {
            Ok(()) => checks.push(CheckItem::ok(
                "gh.repo",
                format!("{} is reachable", cfg.sources.github.repository),
            )),
            Err(error) => checks.push(CheckItem::error(
                "gh.repo",
                error,
                Some("check the repository name and that gh account's access"),
            )),
        }
    } else {
        checks.push(CheckItem::info(
            "github",
            "sources.github.enabled=false (localfile only)",
        ));
    }
    DoctorReport {
        checks,
        state_dir: state_dir.to_path_buf(),
        freehand_home: home,
        home_source: source,
    }
}

#[derive(Debug, Clone)]
pub struct InitReport {
    pub state_dir: PathBuf,
    pub freehand_home: PathBuf,
    pub home_source: &'static str,
    pub cli_probe: HomeProbe,
    pub desktop_probe: HomeProbe,
    pub problems: Vec<String>,
    pub isolated: bool,
}

/// `superagent init`: probe CLI/desktop homes, pin `executor.freehandHome`, write a `superagent.json` skeleton
/// (optionally isolated with the three files copied; `--reseed` refreshes them).
pub fn init(
    state_dir: &Path,
    freehand_home_flag: Option<&Path>,
    repo: Option<&str>,
    isolated: bool,
    reseed: bool,
    _now: f64,
) -> Result<InitReport, String> {
    std::fs::create_dir_all(state_dir).map_err(|error| format!("cannot create {}: {error}", state_dir.display()))?;
    let mut cfg = config::load_config(state_dir)?;
    let (selected, source) = config::resolve_freehand_home(&cfg, freehand_home_flag);
    let cli_probe = config::probe_home(&config::cli_home());
    let desktop_probe = config::probe_home(&config::desktop_home());
    let mut target = selected.clone();
    let mut final_source = source;
    if isolated {
        target = state_dir.join("home");
        std::fs::create_dir_all(&target).map_err(|error| format!("cannot create {}: {error}", target.display()))?;
        for name in ["auth.json", "extras.json", "config.json"] {
            let source_path = selected.join(name);
            let target_path = target.join(name);
            if !source_path.is_file() || (!reseed && target_path.is_file()) {
                continue;
            }
            std::fs::copy(&source_path, &target_path).map_err(|error| {
                format!(
                    "cannot copy {} to {}: {error}",
                    source_path.display(),
                    target_path.display()
                )
            })?;
            freehand_core::fsutil::restrict_owner(&target_path, false);
        }
        freehand_core::fsutil::restrict_owner(&target, true);
        let work_root = config::work_root(state_dir, &cfg);
        write_trust(&target, &work_root)?;
        final_source = "isolated";
    }
    cfg.executor.freehand_home = Some(target.to_string_lossy().into_owned());
    if let Some(repo) = repo.map(str::trim).filter(|repo| !repo.is_empty()) {
        cfg.sources.github.repository = repo.to_string();
        cfg.sources.github.enabled = true;
    }
    let problems = config::validate(&cfg);
    config::save_config(state_dir, &cfg)?;
    Ok(InitReport {
        state_dir: state_dir.to_path_buf(),
        freehand_home: target,
        home_source: final_source,
        cli_probe,
        desktop_probe,
        problems,
        isolated,
    })
}

fn port_from_url(url: &str) -> Option<u16> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    rest.split('/').next()?.parse().ok()
}

fn strip_token(url: &str) -> String {
    url.split('?').next().unwrap_or(url).to_string()
}

fn ping_daemon(web: &config::WebState) -> Result<(), String> {
    use std::io::{Read, Write};
    let port = port_from_url(&web.url).ok_or_else(|| format!("web.json url is not loopback: {}", web.url))?;
    let address = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|error| format!("connect 127.0.0.1:{port}: {error}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let request = format!(
        "GET /api/superagent/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
        web.token
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("write: {error}"))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > 8192 || buf.windows(9).any(|window| window == b"\"ok\":true") {
                    break;
                }
            }
            Err(error) => {
                if buf.is_empty() {
                    return Err(format!("read: {error}"));
                }
                break;
            }
        }
    }
    let text = String::from_utf8_lossy(&buf);
    if !text.starts_with("HTTP/1.1 200") {
        return Err(format!("ping answered {}", text.lines().next().unwrap_or("nothing")));
    }
    if !text.contains("\"ok\":true") {
        return Err("ping response did not contain ok".to_string());
    }
    Ok(())
}

/// `superagent status` (§6.6): exit 3 on config problems first (regardless of the daemon), then 1 when the
/// daemon is not answering, 2 when it answers but any health entry is `error`, else 0. Never echoes tokens.
pub fn status(state_dir: &Path, freehand_home_flag: Option<&Path>, now: f64) -> (u8, Value) {
    let cfg = match config::load_config(state_dir) {
        Ok(cfg) => cfg,
        Err(error) => {
            return (
                3,
                json!({"exitCode": 3, "ok": false, "stateDir": state_dir, "problems": [error]}),
            );
        }
    };
    let (home, source) = config::resolve_freehand_home(&cfg, freehand_home_flag);
    let gate = gate_info(&home);
    let approval = if gate.present && gate.valid {
        gate.mode.clone()
    } else {
        "missing".to_string()
    };
    let mut problems = config::validate(&cfg);
    problems.extend(config_problems_for_status(&cfg, &home, state_dir, now));
    problems.sort();
    problems.dedup();
    if !problems.is_empty() {
        return (
            3,
            json!({
                "exitCode": 3, "ok": false,
                "stateDir": state_dir, "freehandHome": home, "homeSource": source,
                "policyVersion": cfg.policy_version(), "problems": problems,
                "approval": approval, "executorApproval": cfg.executor.approval,
            }),
        );
    }
    let Some(web) = config::read_web_state(state_dir) else {
        return (
            1,
            json!({
                "exitCode": 1, "ok": false,
                "stateDir": state_dir, "freehandHome": home, "homeSource": source,
                "policyVersion": cfg.policy_version(),
                "approval": approval, "executorApproval": cfg.executor.approval,
                "detail": "daemon not running (no web.json)",
            }),
        );
    };
    if let Err(error) = ping_daemon(&web) {
        return (
            1,
            json!({
                "exitCode": 1, "ok": false,
                "stateDir": state_dir, "freehandHome": home, "homeSource": source,
                "policyVersion": cfg.policy_version(),
                "approval": approval, "executorApproval": cfg.executor.approval,
                "detail": format!("daemon not answering: {error}"), "pid": web.pid,
            }),
        );
    }
    let (health, open_tickets, running) = match Store::open(&config::db_path(state_dir)) {
        Ok(store) => (
            store.list_health(),
            store.list_tickets(Some(TicketState::Open)).len(),
            store
                .assignments_with_status(crate::model::AssignmentStatus::Running)
                .len(),
        ),
        Err(error) => {
            return (
                2,
                json!({
                    "exitCode": 2, "ok": false, "stateDir": state_dir,
                    "detail": format!("cannot read database: {error}"),
                }),
            );
        }
    };
    let failing: Vec<Value> = health
        .iter()
        .filter(|(_, state, _, _)| state == "error")
        .map(|(name, state, detail, at)| json!({"name": name, "state": state, "detail": detail, "at": at}))
        .collect();
    let code: u8 = if failing.is_empty() { 0 } else { 2 };
    (
        code,
        json!({
            "exitCode": code,
            "ok": code == 0,
            "stateDir": state_dir,
            "freehandHome": home,
            "homeSource": source,
            "policyVersion": cfg.policy_version(),
            "approval": approval,
            "executorApproval": cfg.executor.approval,
            "daemon": {"pid": web.pid, "url": strip_token(&web.url), "started": web.started},
            "openTickets": open_tickets,
            "runningWorkers": running,
            "health": health.iter().map(|(name, state, detail, at)| json!({"name": name, "state": state, "detail": detail, "at": at})).collect::<Vec<_>>(),
            "failing": failing,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fh-sa-doc-{tag}-{}-{}", std::process::id(), random_hex(3)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn gate_info_distinguishes_missing_corrupt_and_effective() {
        let home = temp_dir("gate");
        let missing = gate_info(&home);
        assert!(!missing.present);
        assert!(missing.problem.is_some());
        std::fs::write(home.join("extras.json"), "{not json").unwrap();
        let corrupt = gate_info(&home);
        assert!(corrupt.present && !corrupt.valid);
        assert!(corrupt.problem.as_deref().unwrap().contains("corrupt"));
        std::fs::write(
            home.join("extras.json"),
            r#"{"approval":{"enabled":true,"mode":"deny"}}"#,
        )
        .unwrap();
        let deny = gate_info(&home);
        assert!(deny.effective && deny.problem.is_none());
        std::fs::write(
            home.join("extras.json"),
            r#"{"approval":{"enabled":true,"mode":"yolo"}}"#,
        )
        .unwrap();
        let yolo = gate_info(&home);
        assert!(!yolo.effective);
        assert!(yolo.problem.as_deref().unwrap().contains("refuses nothing"));
        std::fs::write(
            home.join("extras.json"),
            r#"{"approval":{"enabled":true,"mode":"weird"}}"#,
        )
        .unwrap();
        assert!(gate_info(&home)
            .problem
            .as_deref()
            .unwrap()
            .contains("unknown approval.mode"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn status_returns_three_for_missing_worker_home_config_then_one_for_no_daemon() {
        let state = temp_dir("state");
        let home = temp_dir("home");
        let (code, value) = status(&state, Some(&home), 10.0);
        assert_eq!(code, 3, "{value}");
        assert!(value["problems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|problem| problem.as_str().unwrap().contains("extras.json")));
        std::fs::write(home.join("auth.json"), "{}").unwrap();
        std::fs::write(
            home.join("extras.json"),
            r#"{"approval":{"enabled":true,"mode":"deny"}}"#,
        )
        .unwrap();
        let (code, value) = status(&state, Some(&home), 10.0);
        assert_eq!(code, 1, "{value}");
        assert!(value["detail"].as_str().unwrap().contains("web.json"));
        let _ = std::fs::remove_dir_all(&state);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn init_isolated_copies_three_files_pins_home_and_trusts_work_root() {
        let state = temp_dir("init-state");
        let home = temp_dir("init-home");
        std::fs::write(home.join("auth.json"), "{}").unwrap();
        std::fs::write(
            home.join("extras.json"),
            r#"{"approval":{"enabled":true,"mode":"deny"}}"#,
        )
        .unwrap();
        std::fs::write(home.join("config.json"), "{}").unwrap();
        let report = init(&state, Some(&home), Some("owner/repo"), true, false, 1.0).unwrap();
        assert_eq!(report.home_source, "isolated");
        let isolated = state.join("home");
        assert_eq!(report.freehand_home, isolated);
        assert!(
            isolated.join("auth.json").is_file()
                && isolated.join("extras.json").is_file()
                && isolated.join("config.json").is_file()
        );
        let saved = config::load_config(&state).unwrap();
        assert_eq!(
            saved.executor.freehand_home.as_deref(),
            Some(isolated.to_string_lossy().as_ref())
        );
        assert_eq!(saved.sources.github.repository, "owner/repo");
        assert!(saved.sources.github.enabled);
        let work_root = config::work_root(&state, &saved);
        assert_eq!(trust_state(&isolated, &work_root), Ok(true));
        std::fs::write(
            home.join("extras.json"),
            r#"{"approval":{"enabled":true,"mode":"ask"}}"#,
        )
        .unwrap();
        init(&state, Some(&home), None, true, true, 2.0).unwrap();
        let copied = std::fs::read_to_string(isolated.join("extras.json")).unwrap();
        assert!(copied.contains("ask"));
        let _ = std::fs::remove_dir_all(&state);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn doctor_reports_missing_extras_as_error_three() {
        let state = temp_dir("doc-state");
        let home = temp_dir("doc-home");
        std::fs::write(home.join("auth.json"), "{}").unwrap();
        let report = doctor(&state, Some(&home), 1.0);
        assert_eq!(report.exit_code(), 3);
        assert!(report
            .checks
            .iter()
            .any(|item| item.name == "extras.json" && item.level == "error"));
        assert!(report
            .checks
            .iter()
            .any(|item| item.name == "home.source" && item.level == "info"));
        assert!(report.to_text().contains("extras.json"));
        assert_eq!(report.to_json()["exitCode"], 3);
        let _ = std::fs::remove_dir_all(&state);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn url_and_token_helpers() {
        assert_eq!(port_from_url("http://127.0.0.1:4321/?token=abcd"), Some(4321));
        assert_eq!(
            strip_token("http://127.0.0.1:4321/?token=abcd"),
            "http://127.0.0.1:4321/"
        );
        assert!(port_from_url("http://example.com:80/").is_none());
        assert_eq!(strip_token("http://127.0.0.1:4321/"), "http://127.0.0.1:4321/");
    }
}

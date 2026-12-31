//! Optional layer state: `extras.json` and `extras-state.json` under `$FREEHAND_HOME`.
//!
//! Nothing here is read by the upstream-compatible `freehand` binary; the wrapper `freehand-rs` reads it and passes
//! ordinary CLI flags (`--provider`, `--api-base`, `--api-key-env`, `--model`) or environment hooks to it. An absent
//! file means "no optional layer" except that the approval gate still defaults to enabled (deny mode), so a fresh
//! install is protected without running the wizard; the routing pool stays unused.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// One endpoint in the routing pool.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Route {
    pub name: String,
    /// `--provider` value: `openai-responses`, `openai-chat`, `anthropic` or `copilot`.
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub api_base: String,
    #[serde(default)]
    pub api_key_env: String,
    #[serde(default)]
    pub model: String,
    /// Lower runs first.
    #[serde(default)]
    pub priority: i64,
    /// Calls allowed per local day; `None` means no limit.
    #[serde(default)]
    pub daily_budget: Option<u64>,
    /// How long this route sleeps after a failed run. A single-route run uses it directly; failover scales the
    /// status-derived schedule by it (60 is the default base, 0 disables the cooldown).
    #[serde(default = "default_cooldown")]
    pub cooldown_s: u64,
}

fn default_cooldown() -> u64 {
    60
}

/// Approval gate for the `bash` tool, installed via the `FREEHAND_BASH` hook.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Approval {
    #[serde(default)]
    pub enabled: bool,
    /// `"deny"` (headless / no confirmation: refuse), `"yolo"` (allow), or `"off"` (same as disabled).
    #[serde(default = "default_approval_mode")]
    pub mode: String,
    /// Extra lowercase substrings refused in addition to the built-in rules.
    #[serde(default)]
    pub extra_patterns: Vec<String>,
}

fn default_approval_mode() -> String {
    "deny".to_string()
}

impl Default for Approval {
    fn default() -> Self {
        Self {
            // 默认开启审批门（deny）：缺失 extras.json 的全新安装也受保护。
            enabled: true,
            mode: default_approval_mode(),
            extra_patterns: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Extras {
    #[serde(default)]
    pub setup_version: u32,
    #[serde(default)]
    pub default_route: Option<String>,
    #[serde(default)]
    pub routes: Vec<Route>,
    #[serde(default)]
    pub approval: Approval,
}

/// `$FREEHAND_HOME/extras.json`.
pub fn config_path(home: &Path) -> PathBuf {
    home.join("extras.json")
}

/// `$FREEHAND_HOME/extras-state.json`: router counters and cooldowns (never secrets).
pub fn state_path(home: &Path) -> PathBuf {
    home.join("extras-state.json")
}

/// Read `extras.json`; a missing file is the empty default, a broken file is an error (never silently overwrite it).
pub fn load(home: &Path) -> Result<Extras, String> {
    let path = config_path(home);
    let text = match freehand_core::fsutil::read_text(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Extras::default()),
        Err(error) => return Err(format!("{} cannot be read ({error})", path.display())),
    };
    serde_json::from_str(&text).map_err(|error| {
        format!(
            "{} is not valid extras JSON ({error}). Fix it, or move it away to start from defaults.",
            path.display()
        )
    })
}

/// Write `extras.json` atomically (unique temp + fsync + rename), creating `$FREEHAND_HOME` if needed.
///
/// Uses the workspace-wide atomic writer (Y-F2): the previous hand-rolled `extras.json.tmp-<pid>` had no fsync and
/// one temporary name per process, so two threads saving at once (or a crash mid-write) could leave or rename a
/// half-written plan.
/// `$FREEHAND_HOME/extras.json.lock`: serialises concurrent writers of the optional-layer plan.
pub fn config_lock_path(home: &Path) -> PathBuf {
    home.join("extras.json.lock")
}

pub fn save(home: &Path, extras: &Extras) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|error| format!("cannot create {}: {error}", home.display()))?;
    let _guard = freehand_core::lock::acquire_ordered(
        freehand_core::lock::LockKind::Custom("extras.json.lock"),
        &config_lock_path(home),
        freehand_core::lock::DEFAULT_TIMEOUTS,
    )
    .map_err(|error| format!("cannot lock {}: {error}", config_lock_path(home).display()))?;
    let text = serde_json::to_string_pretty(extras).map_err(|error| error.to_string())? + "\n";
    let path = config_path(home);
    freehand_core::fsutil::write_atomic_unique(&path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Per-route counters persisted across runs.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RouteState {
    #[serde(default)]
    pub day: u64,
    #[serde(default)]
    pub calls_today: u64,
    #[serde(default)]
    pub ok: u64,
    #[serde(default)]
    pub fail: u64,
    #[serde(default)]
    pub cooldown_until: u64,
    /// Consecutive retry-class failures since the last success (drives the retry→switch threshold).
    #[serde(default)]
    pub consecutive_failures: u32,
    /// The last provider-side failure seen on this route (for `--routes`/`--report`).
    #[serde(default)]
    pub last_error: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RouterState {
    #[serde(default)]
    pub routes: std::collections::BTreeMap<String, RouteState>,
}

/// UTC day number: budget and counters roll over at 00:00 UTC (deliberately UTC, not local time; X B14).
pub fn today(now_unix: u64) -> u64 {
    now_unix / 86_400
}

pub fn load_state(home: &Path) -> RouterState {
    let path = state_path(home);
    let Ok(text) = freehand_core::fsutil::read_text(&path) else {
        return RouterState::default();
    };
    match serde_json::from_str::<RouterState>(&text) {
        Ok(state) => state,
        Err(_) => {
            // Never silently drop a broken state file: keep a copy next to it before falling back (X B4).
            let backup = path.with_extension("json.corrupt");
            let _ = std::fs::remove_file(&backup);
            let _ = std::fs::rename(&path, &backup);
            RouterState::default()
        }
    }
}

/// Read the state without side effects (0.2.2.5): a corrupt file stays untouched (the next writer's
/// `mutate_state_with` backs it up). Read-only diagnostics (`--serve`, `--report`, `--doctor`) use this.
pub fn load_state_ro(home: &Path) -> RouterState {
    let path = state_path(home);
    let Ok(text) = freehand_core::fsutil::read_text(&path) else {
        return RouterState::default();
    };
    serde_json::from_str::<RouterState>(&text).unwrap_or_default()
}

/// The lock file every process that rewrites `extras-state.json` takes (X B5).
pub fn state_lock_path(home: &Path) -> PathBuf {
    home.join("extras-state.lock")
}

/// Write the state atomically (unique temp + fsync + rename), reporting errors instead of swallowing them (X B4).
pub fn try_save_state(home: &Path, state: &RouterState) -> Result<(), String> {
    let text = serde_json::to_string_pretty(state).map_err(|error| error.to_string())? + "\n";
    std::fs::create_dir_all(home).map_err(|error| format!("cannot create {}: {error}", home.display()))?;
    freehand_core::fsutil::write_atomic_unique(&state_path(home), text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", state_path(home).display()))
}

/// Best-effort atomic save (for callers that already serialise state themselves).
pub fn save_state(home: &Path, state: &RouterState) {
    let _ = try_save_state(home, state);
}

/// Where [`mutate_state_with`] takes its starting state from, once the lock is held.
#[derive(Debug, Clone)]
pub enum StateBase {
    /// Read `extras-state.json` (the default, and what an ordinary update wants).
    File,
    /// Use the caller's state only when the file does not exist; a file written meanwhile still wins.
    SeedIfMissing(RouterState),
    /// Always use the caller's state: it holds changes a failed write left unsaved.
    Force(RouterState),
}

/// Load, mutate and save the routing state under one cross-process lock (X B4/B5), so concurrent CLI/server
/// writers cannot lose each other's counters or cooldown entries. Returns the updated state.
pub fn mutate_state<F: FnOnce(&mut RouterState)>(home: &Path, f: F) -> Result<RouterState, String> {
    mutate_state_with(home, StateBase::File, f).map(|(state, ())| state)
}

/// Like [`mutate_state`], but returns the closure's value too and accepts a caller base (R-2): the lock covers the
/// whole read-check-write, so a budget check and its increment are one transaction.
pub fn mutate_state_with<F, T>(home: &Path, base: StateBase, f: F) -> Result<(RouterState, T), String>
where
    F: FnOnce(&mut RouterState) -> T,
{
    // F26: a failed lock acquisition or save must be reported, not silently turned into an unlocked or lost
    // update. Callers keep their previous in-memory state and may retry.
    let _guard = freehand_core::lock::acquire_ordered(
        freehand_core::lock::LockKind::Custom("extras-state.lock"),
        &state_lock_path(home),
        freehand_core::lock::LockTimeouts {
            wait: std::time::Duration::from_secs(5),
            ..freehand_core::lock::DEFAULT_TIMEOUTS
        },
    )
    .map_err(|error| format!("cannot lock {}: {error}", state_lock_path(home).display()))?;
    let mut state = match base {
        StateBase::File => load_state(home),
        StateBase::SeedIfMissing(seed) => {
            if state_path(home).exists() {
                load_state(home)
            } else {
                seed
            }
        }
        StateBase::Force(state) => state,
    };
    let value = f(&mut state);
    try_save_state(home, &state)?;
    Ok((state, value))
}

impl RouterState {
    /// Record one run of `route` at `now_unix`. A route that fails sleeps for `cooldown_s`.
    pub fn record(&mut self, route: &Route, ok: bool, now_unix: u64) {
        let entry = self.routes.entry(route.name.clone()).or_default();
        let day = today(now_unix);
        if entry.day != day {
            entry.day = day;
            entry.calls_today = 0;
        }
        entry.calls_today += 1;
        if ok {
            entry.ok += 1;
        } else {
            entry.fail += 1;
            entry.cooldown_until = now_unix.saturating_add(route.cooldown_s);
        }
    }

    pub fn calls_today(&self, name: &str, now_unix: u64) -> u64 {
        self.routes
            .get(name)
            .filter(|entry| entry.day == today(now_unix))
            .map(|entry| entry.calls_today)
            .unwrap_or(0)
    }
}

impl RouterState {
    /// Record the outcome of a run whose attempt was already reserved by [`RouterState::begin_attempt`] under the
    /// state lock: like [`RouterState::record`] but without counting the call a second time (0.2.2.3).
    pub fn record_reserved(&mut self, route: &Route, ok: bool, now_unix: u64) {
        let entry = self.routes.entry(route.name.clone()).or_default();
        let day = today(now_unix);
        if entry.day != day {
            entry.day = day;
            entry.calls_today = 0;
        }
        if ok {
            entry.ok += 1;
        } else {
            entry.fail += 1;
            entry.cooldown_until = now_unix.saturating_add(route.cooldown_s);
        }
    }

    /// Count one provider attempt (before the request goes out) against today's budget.
    pub fn begin_attempt(&mut self, route: &Route, now_unix: u64) {
        let entry = self.routes.entry(route.name.clone()).or_default();
        let day = today(now_unix);
        if entry.day != day {
            entry.day = day;
            entry.calls_today = 0;
        }
        entry.calls_today += 1;
    }

    /// One successful model call: clears the retry streak and records success.
    pub fn note_success(&mut self, route: &Route, now_unix: u64) {
        let entry = self.routes.entry(route.name.clone()).or_default();
        let day = today(now_unix);
        if entry.day != day {
            entry.day = day;
            entry.calls_today = 0;
        }
        entry.ok += 1;
        entry.consecutive_failures = 0;
        entry.last_error.clear();
    }

    /// One provider-side failure classified by [`crate::classify`]. `Fatal` failures are not recorded: they belong
    /// to the request, not the route. A `Switch` failure cools the route immediately; a `Retry` failure cools it
    /// after [`crate::classify::RETRY_FAILURES_BEFORE_COOLDOWN`] in a row. Returns whether it cooled the route.
    pub fn note_failure(
        &mut self,
        route: &Route,
        now_unix: u64,
        class: crate::classify::FailureClass,
        status: u16,
        code: Option<&str>,
    ) -> bool {
        if class == crate::classify::FailureClass::Fatal {
            return false;
        }
        let entry = self.routes.entry(route.name.clone()).or_default();
        let day = today(now_unix);
        if entry.day != day {
            entry.day = day;
            entry.calls_today = 0;
        }
        entry.fail += 1;
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        entry.last_error = match code {
            Some(code) => format!("HTTP {status} {code}"),
            None if status == 0 => "connection failure".to_string(),
            None => format!("HTTP {status}"),
        };
        let cool = class == crate::classify::FailureClass::Switch
            || entry.consecutive_failures >= crate::classify::RETRY_FAILURES_BEFORE_COOLDOWN;
        if cool {
            let until = now_unix.saturating_add(crate::classify::cooldown_secs_for(route.cooldown_s, class, status));
            entry.cooldown_until = entry.cooldown_until.max(until);
            entry.consecutive_failures = 0;
        }
        cool
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::FailureClass;

    fn route(name: &str) -> Route {
        Route {
            name: name.into(),
            provider: "openai-chat".into(),
            api_base: String::new(),
            api_key_env: String::new(),
            model: String::new(),
            priority: 1,
            daily_budget: None,
            cooldown_s: 60,
        }
    }

    #[test]
    fn attempts_count_against_today_and_reset_next_day() {
        let r = route("a");
        let mut state = RouterState::default();
        state.begin_attempt(&r, 86_400 + 10);
        state.begin_attempt(&r, 86_400 + 11);
        assert_eq!(state.calls_today("a", 86_400 + 12), 2);
        state.begin_attempt(&r, 2 * 86_400 + 1);
        assert_eq!(state.calls_today("a", 2 * 86_400 + 2), 1);
    }

    #[test]
    fn switch_failures_cool_immediately_and_retry_failures_after_two() {
        let r = route("a");
        let mut state = RouterState::default();
        assert!(!state.note_failure(&r, 1_000, FailureClass::Fatal, 400, None));
        assert!(
            !state.routes.contains_key("a"),
            "a fatal request error never touches route health"
        );
        assert!(!state.note_failure(&r, 1_000, FailureClass::Retry, 429, None));
        assert_eq!(state.routes["a"].cooldown_until, 0);
        assert!(state.note_failure(&r, 1_001, FailureClass::Retry, 429, None));
        assert_eq!(state.routes["a"].cooldown_until, 1_001 + 600);
        assert_eq!(state.routes["a"].consecutive_failures, 0);
        assert!(state.note_failure(&r, 2_000, FailureClass::Switch, 401, Some("invalid_api_key")));
        assert_eq!(state.routes["a"].cooldown_until, 2_000 + 1800);
        assert_eq!(state.routes["a"].fail, 3);
        assert_eq!(state.routes["a"].last_error, "HTTP 401 invalid_api_key");
    }

    #[test]
    fn save_is_atomic_leaves_no_temporary_files_and_survives_concurrent_writers() {
        let dir = std::env::temp_dir().join(format!("fh-routing-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let extras = Extras {
            setup_version: 1,
            default_route: Some("a".into()),
            routes: vec![route("a")],
            approval: Approval::default(),
        };
        save(&dir, &extras).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec!["extras.json".to_string(), "extras.json.lock".to_string()],
            "no temporary left behind (only the lock carrier): {names:?}"
        );
        assert_eq!(load(&dir).unwrap(), extras);
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let dir = dir.clone();
                let extras = extras.clone();
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        save(&dir, &extras).unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(
            load(&dir).unwrap(),
            extras,
            "concurrent writers never leave half-written JSON"
        );
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "extras.json" && name != "extras.json.lock")
            .collect();
        assert!(leftovers.is_empty(), "temporary files cleaned up: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn success_clears_the_failure_streak_and_error() {
        let r = route("a");
        let mut state = RouterState::default();
        state.note_failure(&r, 1_000, FailureClass::Retry, 503, None);
        state.note_success(&r, 1_001);
        let e = &state.routes["a"];
        assert_eq!((e.ok, e.fail, e.consecutive_failures), (1, 1, 0));
        assert!(e.last_error.is_empty());
    }

    #[test]
    fn failover_cooldown_uses_the_routes_configured_cooldown_s() {
        let mut tuned = route("a");
        tuned.cooldown_s = 120;
        let mut state = RouterState::default();
        state.note_failure(&tuned, 2_000, FailureClass::Switch, 401, None);
        assert_eq!(
            state.routes["a"].cooldown_until,
            2_000 + 3600,
            "1800s at the default base, doubled"
        );
        let mut disabled = route("a");
        disabled.cooldown_s = 0;
        let mut state = RouterState::default();
        state.note_failure(&disabled, 2_000, FailureClass::Retry, 429, None);
        state.note_failure(&disabled, 2_001, FailureClass::Retry, 429, None);
        assert_eq!(state.routes["a"].cooldown_until, 2_001);
        assert_eq!(
            state.routes["a"].cooldown_until, 2_001,
            "cooldown_s=0 disables the wait instead of ignoring the setting"
        );
    }

    #[test]
    fn mutate_state_with_covers_check_and_write_in_one_transaction() {
        let dir = std::env::temp_dir().join(format!("fh-routing-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut a = route("a");
        a.daily_budget = Some(1);
        let cfg = crate::config::Extras {
            setup_version: 1,
            default_route: Some("a".into()),
            routes: vec![a.clone()],
            approval: Approval::default(),
        };
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(6));
        let handles: Vec<_> = (0..6)
            .map(|_| {
                let dir = dir.clone();
                let cfg = cfg.clone();
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    mutate_state_with(&dir, StateBase::File, |state| {
                        let picked = crate::router::ordered_available(&cfg, state, 1_000, |_| true);
                        match picked.first() {
                            Some(route) => {
                                state.begin_attempt(route, 1_000);
                                true
                            }
                            None => false,
                        }
                    })
                    .unwrap()
                    .1
                })
            })
            .collect();
        let admitted = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .filter(|admitted| *admitted)
            .count();
        assert_eq!(admitted, 1, "a budget of one admits exactly one attempt");
        assert_eq!(load_state(&dir).calls_today("a", 1_000), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

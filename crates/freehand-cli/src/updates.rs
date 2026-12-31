//! `updates`: daily release checks, notices and background updates for managed installations (`updates.py`, 0.2.1).
//!
//! Only the interactive terminal session calls this; headless runs never do (`ui.Interactive.run`). The check asks
//! the index at most once a day, keeps what it found in `$FREEHAND_HOME/update.json`, and the *next* start shows it:
//! nothing waits on the network while a session opens.
//!
//! Turning it off is the person's choice and has two spellings, both upstream's: `"update_check": false` in
//! `config.json`, or `FREEHAND_NO_UPDATE_CHECK` in the environment. A source checkout has no upgrade to offer either
//! (`cli.update_command` is `None` there), so the check is off for one as well.

use freehand_core::keys as k;

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

/// `updates.INDEX`: the index the daily check reads. The Python distribution `freehand-ai` is the parity contract
/// with the upstream runtime (its release numbers are what `updates.version` compares); the Rust port's own
/// installer/updater path is `update.rs` and the desktop shell's release feed, not this index.
pub const INDEX: &str = "https://pypi.org/pypi/freehand-ai/json";
/// `updates.DAY_S`: one check a day.
pub const DAY_S: f64 = 24.0 * 3600.0;
/// `updates.MAX_VERSION_LENGTH`: a version longer than this is not a version.
pub const MAX_VERSION_LENGTH: usize = 128;
/// The environment variable that turns the check off (`updates.enabled`).
pub const NO_UPDATE_CHECK_ENV: &str = "FREEHAND_NO_UPDATE_CHECK";
/// `updates._state`'s file under Freehand's home.
pub const STATE_FILE: &str = "update.json";

/// `updates._version`: a final release as numbers; `None` for anything else, which is then neither compared nor shown.
///
/// Trailing zeros go, so `0.2.0` and `0.2` compare equal. A pre-release (`0.2.0b1`), a local version or anything
/// that is not digits and dots is not a release this can compare, so it is dropped rather than guessed at.
pub fn version(text: &str) -> Option<Vec<u64>> {
    if text.is_empty() || text.len() > MAX_VERSION_LENGTH {
        return None;
    }
    let parts: Option<Vec<u64>> = text
        .split('.')
        .map(|part| {
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            part.parse::<u64>().ok()
        })
        .collect();
    let mut parts = parts?;
    // `re.fullmatch(r"[0-9]+(\.[0-9]+)+")`: at least one dot.
    if parts.len() < 2 {
        return None;
    }
    while parts.len() > 1 && parts.last() == Some(&0) {
        parts.pop();
    }
    Some(parts)
}

/// `updates._state`: what the last check left, `{"checked": time, "latest": version}`.
fn state(home: &Path) -> Map<String, Value> {
    std::fs::read_to_string(home.join(STATE_FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// `time.time()`, the clock the state file is stamped with.
fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// `updates._checked_today`: a stamp of this day's check, and not one from the future.
fn checked_today(state: &Map<String, Value>) -> bool {
    match state.get("checked").and_then(Value::as_f64) {
        Some(at) => {
            let age = now() - at;
            (0.0..DAY_S).contains(&age)
        }
        None => false,
    }
}

/// `updates._claim_check`: take today's check, so that of several sessions only one asks. The lock covers the look
/// and the write, which is the settings lock upstream uses for both.
fn claim_check(home: &Path) -> bool {
    let path = freehand_session::paths::config_lock_under(home);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _guard = freehand_core::lock::acquire_path(&path, 5_000);
    let mut current = state(home);
    if checked_today(&current) {
        return false;
    }
    current.insert("checked".to_string(), number(now()));
    write_state(home, &current);
    true
}

/// `session._atomic_write_json(auth.home() / "update.json", ...)`: the whole document, replaced in one step.
fn write_state(home: &Path, data: &Map<String, Value>) {
    let path = home.join(STATE_FILE);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = freehand_session::store::atomic_write_json(&path, &Value::Object(data.clone()));
}

fn number(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// `updates.enabled`: not turned off by the person, not turned off by the environment, and not a source checkout,
/// which `freehand update` cannot upgrade. The environment and the install layout are passed in so all three ways of
/// turning the check off are testable without touching the process environment.
fn enabled_with(settings: &Map<String, Value>, disabled_by_env: bool, upgradable: bool) -> bool {
    !matches!(settings.get(k::UPDATE_CHECK), Some(Value::Bool(false))) && !disabled_by_env && upgradable
}

/// `os.environ.get("FREEHAND_NO_UPDATE_CHECK")`: any non-empty value turns the check off.
fn env_disabled() -> bool {
    std::env::var_os(NO_UPDATE_CHECK_ENV).is_some_and(|value| !value.is_empty())
}

/// `updates.newer`: the latest release the last check saw, when it is newer than this one.
pub fn newer(home: &Path, current: &str) -> Option<String> {
    let latest = state(home).get("latest").and_then(Value::as_str).map(str::to_string)?;
    let found = version(&latest)?;
    let running = version(current)?;
    (found > running).then_some(latest)
}

/// `updates.notice`: the line for the start of a session, or `None` when there is nothing to say.
pub fn notice(settings: &Map<String, Value>, home: &Path, current: &str) -> Option<String> {
    notice_with(
        settings,
        home,
        current,
        env_disabled(),
        crate::update::has_update_path(),
    )
}

/// [`notice`] with what `enabled` reads passed in (`updates.notice`).
fn notice_with(
    settings: &Map<String, Value>,
    home: &Path,
    current: &str,
    disabled_by_env: bool,
    upgradable: bool,
) -> Option<String> {
    let latest = newer(home, current)?;
    enabled_with(settings, disabled_by_env, upgradable)
        .then(|| format!("Freehand {latest} is available: freehand update"))
}

/// The `latest` field of the index's answer (`json.load(resp)["info"]["version"]`), or `None` when the body is not
/// that shape — an offline check, or an index that answers something else.
pub fn latest_from_index(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    value
        .get("info")?
        .get("version")?
        .as_str()
        .map(str::to_string)
        .filter(|version| self::version(version).is_some())
}

/// `updates.check_later`: ask for the latest release in the background, at most once a day. The next start shows
/// what it finds. Returns the thread, which the caller may drop: it is a daemon that only writes the state file.
pub fn check_later(settings: &Map<String, Value>, home: &Path) -> Option<std::thread::JoinHandle<()>> {
    if !due(settings, home, env_disabled(), crate::update::has_update_path()) {
        return None;
    }
    let home = home.to_path_buf();
    std::thread::Builder::new()
        .name("freehand-update-check".to_string())
        .spawn(move || {
            let _ = run_check_inner(&home, fetch_index, true);
        })
        .ok()
}

/// Whether today's check is still owed: the check is on, and no check ran in the last day (`updates.check_later`).
fn due(settings: &Map<String, Value>, home: &Path, disabled_by_env: bool, upgradable: bool) -> bool {
    enabled_with(settings, disabled_by_env, upgradable) && !checked_today(&state(home))
}

/// [`check_later`]'s body with the HTTP call injected, so the daily claim and the state file are testable without a
/// network. `auto` is false in unit tests so they never spawn a real updater.
fn run_check_inner(home: &Path, fetch: impl FnOnce(&str) -> Option<String>, auto: bool) -> bool {
    if !claim_check(home) {
        return false;
    }
    let Some(latest) = fetch(INDEX) else {
        return false;
    };
    if version(&latest).is_none() {
        return false;
    }
    let mut current = state(home);
    current.insert("latest".to_string(), Value::String(latest.clone()));
    write_state(home, &current);
    if auto {
        after_check(&latest);
    }
    true
}

#[cfg(test)]
fn run_check(home: &Path, fetch: impl FnOnce(&str) -> Option<String>) -> bool {
    run_check_inner(home, fetch, false)
}

/// What a new release found by the daily check should start (`updates.check_later`, 0.2.1): a managed installation
/// switches builds; any other installation allowed to update does so in place when pip, uv tool or pipx installed it.
/// A Rust native build (release package or checkout) updates through its own native path instead, so the pip/uv
/// installers of the upstream Python package are never started for it, whatever the settings say.
pub(crate) fn auto_update_target(
    latest: &str,
    current: &str,
    managed_enabled: bool,
    managed_allowed: bool,
    pip_installed: bool,
    native_build: bool,
) -> Option<&'static str> {
    if native_build {
        return None;
    }
    let found = version(latest)?;
    let running = version(current)?;
    if found <= running {
        return None;
    }
    if managed_enabled {
        Some("managed")
    } else if managed_allowed && pip_installed {
        Some("pip")
    } else {
        None
    }
}

/// `updates.check_later`: start the in-place update the fresh release calls for (`managed.start` or
/// `pip_updates.start`). `auto_update: false` leaves only the notice. The two starters are passed in so the native
/// guard is testable without spawning a detached updater.
fn after_check(latest: &str) {
    after_check_with(
        latest,
        crate::update::is_native_build(),
        crate::update::managed::start,
        crate::update::pip_updates::start,
    );
}

fn after_check_with(latest: &str, native_build: bool, start_managed: impl FnOnce(&str), start_pip: impl FnOnce(&str)) {
    use crate::update::{managed, pip_updates};
    let target = auto_update_target(
        latest,
        freehand_core::PRODUCT_VERSION,
        managed::enabled(),
        managed::allowed(),
        pip_updates::installation().is_some(),
        native_build,
    );
    match target {
        Some("managed") => start_managed(latest),
        Some("pip") => start_pip(latest),
        _ => {}
    }
}

/// `urllib.request.urlopen(INDEX, timeout=10)` and `json.load(resp)["info"]["version"]`. Any failure — offline, a
/// slow index, an answer of another shape — is `None`, and the next day asks again.
fn fetch_index(url: &str) -> Option<String> {
    static REQUESTS: AtomicU64 = AtomicU64::new(0);
    REQUESTS.fetch_add(1, Ordering::Relaxed);
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        // Nothing about this check is worth following a redirect to another host for.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let response = client
        .get(url)
        .header("User-Agent", format!("freehand/{}", freehand_core::PRODUCT_VERSION))
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    latest_from_index(&response.text().ok()?)
}

#[cfg(test)]
mod tests;

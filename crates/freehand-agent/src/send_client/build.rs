//! Client construction, route overrides and provider/credential resolution.
//!
//! Moved out of `send_client.rs` unchanged.

use super::credentials::saved_key;
use super::*;

/// A session's client from its `config.json`: the provider names the API, and the tool description is the command
/// a server is reached with (`agent.DEFAULT_CONFIG`).
pub fn build_client(cfg: &Value, session_id: &str) -> Result<Arc<dyn ModelClient>, String> {
    build_client_full(cfg, session_id, None, None, None, Arc::new(SessionShared::new()))
}

/// A session's client with its call trace directed exactly like `calltrace.trace_dir(root)`.
///
/// `build_client` cannot know the session directory from `session_id` (one is a 32-hex header id, the other a
/// timestamped folder name), and writing `trace/<session_id>` made `gc` report every trace as orphaned. Production
/// callers pass the root; tests that do not care about tracing keep using [`build_client`] and write none.
pub fn build_client_for_session(
    cfg: &Value,
    session_id: &str,
    session_dir: &Path,
    auth_json: Option<&Path>,
) -> Result<Arc<dyn ModelClient>, String> {
    let shared = shared_for_session(session_dir);
    build_client_full(cfg, session_id, Some(session_dir), auth_json, None, shared)
}

/// [`build_client_for_session`] that borrows the session's shared transport handles instead of creating them.
///
/// This is what a session-scoped caller (the controller's turn engine, a test driving two turns in a row) uses:
/// the [`SessionShared`] is created once — [`crate::agent::Agent::open`] makes one per session — and every client
/// built from it shares the one call trace (the exclusive `calltrace.lock` is taken once, not per turn), the
/// WebSocket transport state, the Copilot adapter and the HTTP carrier.
pub fn build_client_for_session_shared(
    cfg: &Value,
    session_id: &str,
    session_dir: &Path,
    auth_json: Option<&Path>,
    shared: Arc<SessionShared>,
) -> Result<Arc<dyn ModelClient>, String> {
    build_client_full(cfg, session_id, Some(session_dir), auth_json, None, shared)
}

/// [`build_client`] with the `auth.json` to read a saved key from.
pub fn build_client_with_auth(
    cfg: &Value,
    session_id: &str,
    auth_json: Option<&Path>,
) -> Result<Arc<dyn ModelClient>, String> {
    build_client_with_copilot_home(cfg, session_id, auth_json, None)
}

/// [`build_client_with_auth`] with the Copilot home named by the caller.
///
/// The home is only where `copilot-status.json` lives (`$FREEHAND_HOME` upstream), so a caller that already knows it
/// passes it here instead of relying on the environment. Resolving from the path of `auth.json` keeps the existing
/// two call sites — the CLI and the web server — working unchanged.
pub fn build_client_with_copilot_home(
    cfg: &Value,
    session_id: &str,
    auth_json: Option<&Path>,
    copilot_home: Option<PathBuf>,
) -> Result<Arc<dyn ModelClient>, String> {
    build_client_full(
        cfg,
        session_id,
        None,
        auth_json,
        copilot_home,
        Arc::new(SessionShared::new()),
    )
}

/// Merge a routing-pool route's endpoint/model/key-variable choices into the call-time session config.
///
/// `None` leaves the config untouched (the plain client's exact old behaviour). A key absent from the override map
/// is removed, so a route with no `api_base` really falls back to the provider default rather than inheriting the
/// primary route's gateway URL.
pub(super) fn merge_route_overrides(config: &mut Value, overrides: Option<&Value>) {
    let Some(overrides) = overrides else { return };
    let Some(map) = config.as_object_mut() else { return };
    for key in ["model", "api_base", "api_key_env", "auth"] {
        match overrides.get(key) {
            Some(value) => {
                map.insert(key.to_string(), value.clone());
            }
            None => {
                map.remove(key);
            }
        }
    }
}

/// One client; `overrides` is the full config of a routing-pool route when this client stands for that route.
pub(super) fn build_single_client_with_overrides(
    cfg: &Value,
    session_id: &str,
    session_dir: Option<&Path>,
    auth_json: Option<&Path>,
    copilot_home: Option<PathBuf>,
    overrides: Option<Value>,
    shared: &Arc<SessionShared>,
) -> Result<Arc<dyn ModelClient>, String> {
    let name = cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES);
    let provider = Provider::get(Some(name))?;
    let api = provider.transcript_api();
    // With no server configured the description is used as it is, which is the same bytes the Python
    // `tool_specs` produces.
    let user = freehand_core::tools::current_user();
    let mut tools = tool_specs_with(&user, true);
    let mut tools_headless = tool_specs_with(&user, false);
    if crate::subtask::enabled() {
        tools.push(crate::subtask::tool_spec());
        tools_headless.push(crate::subtask::tool_spec());
    }
    let copilot_home = copilot_home.unwrap_or_else(|| resolve_copilot_home(auth_json));
    let plan = plan_signs(cfg, auth_json);
    // Every transport resource comes from the session's shared handles: the trace (opened once by `ensure_trace`,
    // because a second `Trace::new` on the same directory waits on the exclusive `calltrace.lock` for 3 s and then
    // fails — F16 / H1), the WebSocket state, the Copilot adapter, the steer queues and the HTTP carrier.
    shared.ensure_trace(session_id);
    Ok(Arc::new(SendClient {
        provider,
        api,
        overrides,
        session_id: session_id.to_string(),
        session_dir: session_dir.map(|path| path.to_path_buf()),
        tools,
        tools_headless,
        interactive: std::sync::atomic::AtomicBool::new(true),
        user_input: Mutex::new(None),
        http: shared.http_for(cfg),
        stored_key: stored_key(cfg, provider, auth_json),
        plan,
        auth_json: auth_json.map(|path| path.to_path_buf()),
        copilot: Arc::clone(&shared.copilot),
        copilot_home,
        ws: Arc::clone(&shared.ws),
        steers: shared.steers.clone(),
        delivered: Arc::clone(&shared.delivered),
        trace: Arc::clone(&shared.trace),
        request_ends: Arc::clone(&shared.request_ends),
        turn: Arc::new(std::sync::atomic::AtomicI64::new(0)),
        last_ws: Arc::clone(&shared.last_ws),
        pending_fallback: Arc::clone(&shared.pending_fallback),
        last_wire: Arc::clone(&shared.last_wire),
        keepalive_off: Arc::clone(&shared.keepalive_off),
        _shared: Arc::clone(shared),
    }))
}

/// Build the session's model client. When the optional wrapper set `FREEHAND_EXTRAS_ROUTING` (a plan file), wrap
/// the plain client in the request-level failover client ([`crate::failover`]); otherwise this returns exactly the
/// plain single-provider client it always did.
pub(super) fn build_client_full(
    cfg: &Value,
    session_id: &str,
    session_dir: Option<&Path>,
    auth_json: Option<&Path>,
    copilot_home: Option<PathBuf>,
    shared: Arc<SessionShared>,
) -> Result<Arc<dyn ModelClient>, String> {
    // Open the session's trace once and share it with every route client: in failover mode the old code created
    // the base client (taking calltrace.lock) and then one more Trace per route, each blocking 3 s and ending up
    // with no trace at all (F16). A trace that cannot be opened is logged and journaled, never dropped silently.
    shared.ensure_trace(session_id);
    let make = |route_cfg: &Value| {
        build_single_client_with_overrides(
            route_cfg,
            session_id,
            session_dir,
            auth_json,
            copilot_home.clone(),
            Some(route_cfg.clone()),
            &shared,
        )
    };
    if let Some(client) = crate::failover::wrap_from_env(cfg, make)? {
        return Ok(client);
    }
    build_single_client_with_overrides(cfg, session_id, session_dir, auth_json, copilot_home, None, &shared)
}

/// The home whose `copilot-status.json` keys the adapter identity: an explicit value, `$FREEHAND_HOME`, the directory
/// `auth.json` lives in, then `~/.freehand` (`auth.home()`, `auth.home`).
pub(super) fn resolve_copilot_home(auth_json: Option<&Path>) -> PathBuf {
    if let Some(value) = std::env::var_os("FREEHAND_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(value);
    }
    if let Some(parent) = auth_json
        .and_then(Path::parent)
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        return parent.to_path_buf();
    }
    // `~/.freehand` without depending on `freehand-session`: same rule as `paths::home` (`HOME`, then `USERPROFILE`,
    // then `HOMEDRIVE`+`HOMEPATH`).
    let nonempty = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(home) = nonempty("HOME") {
        return PathBuf::from(home).join(".freehand");
    }
    if let Some(home) = nonempty("USERPROFILE") {
        return PathBuf::from(home).join(".freehand");
    }
    if let (Some(drive), Some(path)) = (nonempty("HOMEDRIVE"), nonempty("HOMEPATH")) {
        let mut home = drive;
        home.push(path);
        return PathBuf::from(home).join(".freehand");
    }
    PathBuf::from(".freehand")
}

/// `plan_signs(cfg)` (`agent.plan_signs`) with the home's `auth.json` resolved: `agent.supports_persistent` asks the
/// same question, and the agent has no `auth.json` of its own to hand in.
pub(crate) fn plan_signs_for(cfg: &Value) -> bool {
    let auth_json = resolve_copilot_home(None).join("auth.json");
    plan_signs(cfg, Some(&auth_json))
}

/// `plan_signs(cfg)` (`agent.plan_signs`): only OpenAI's own responses address, only when no key is named, and only
/// when there is a ChatGPT sign-in.
pub(super) fn plan_signs(cfg: &Value, auth_json: Option<&Path>) -> bool {
    let name = cfg
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or(freehand_providers::RESPONSES);
    if name != freehand_providers::RESPONSES {
        return false;
    }
    let mode = CfgSettings::new(cfg).auth().unwrap_or("auto");
    if !matches!(mode, "auto" | "chatgpt") {
        return false;
    }
    let base = cfg
        .get("api_base")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| Provider::Responses.api_base());
    let own = Provider::Responses.api_base();
    if base.trim_end_matches('/') != own.trim_end_matches('/') {
        return false;
    }
    if mode == "chatgpt" {
        return true;
    }
    let env = cfg
        .get("api_key_env")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty());
    let default_env = Provider::Responses.api_key_env();
    if let Some(env) = env.filter(|env| *env != default_env) {
        if std::env::var_os(env).is_some_and(|value| !value.is_empty()) || saved_key(env, auth_json).is_some() {
            return false;
        }
    }
    auth_json.is_some_and(freehand_providers::chatgpt::has_login)
}

/// `auth.Store().api_keys()[api_key_env]` (`providers.Anthropic.api_key_env`), for the service this config names.
pub(super) fn stored_key(cfg: &Value, provider: Provider, auth_json: Option<&Path>) -> Option<String> {
    let auth_json = auth_json?;
    let bytes = std::fs::read(auth_json).ok()?;
    let root: Value = serde_json::from_slice(&bytes).ok()?;
    let env = freehand_providers::send::key_env(cfg, provider)?;
    let raw = root
        .get("api_keys")
        .and_then(|keys| keys.get(env))
        .and_then(Value::as_str)
        .filter(|key| !key.is_empty())?;
    freehand_core::secrets::reveal(raw)
}

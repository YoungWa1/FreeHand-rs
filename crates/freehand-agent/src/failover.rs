//! Request-level failover across the optional routing pool (`freehand-rs`), enabled only when
//! `FREEHAND_EXTRAS_ROUTING` names an `extras.json`.
//!
//! With the variable unset this module is never constructed and the core client is byte-for-byte the same. When set,
//! the client wraps one `SendClient` per compatible route (same transcript API as the session — mixing Responses,
//! Chat and Anthropic transcripts mid-session would corrupt the transcript) and:
//!
//! * **Switch-class failures** (401/402/403/404, quota/auth/model codes) cool the route for its status-derived
//!   cooldown and try the next available route inside the same model call — no retry budget is spent.
//! * **Retry-class failures** (429, 5xx, timeout/connection, stream interruption) are returned to the turn loop
//!   unchanged so its existing retry budget and `Retry-After` handling decide the wait; after
//!   [`freehand_routing::classify::RETRY_FAILURES_BEFORE_COOLDOWN`] consecutive failures on one route the route cools
//!   and the next retry goes to another route.
//! * **Fatal request failures** (400/422 validation, context length, content policy) are returned untouched so the
//!   core's own recovery branches (image strip, reasoning strip, compaction, rollback) still run.
//!
//! Every attempt counts against the route's daily budget (`begin_attempt`), and successful/failed calls update the
//! success-rate statistics used for demotion. State lives in `extras-state.json` beside the plan file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use freehand_providers::convert::Api;
use freehand_providers::provider::Provider;
use freehand_routing::classify::{self, FailureClass};
use freehand_routing::config::{self, Extras, Route, RouterState};
use freehand_routing::router;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::turn::{Digest, ModelClient, ModelFailure, ModelReply};

/// Env var naming the plan file (`$FREEHAND_HOME/extras.json`), set by the optional wrapper.
pub const ROUTING_ENV: &str = "FREEHAND_EXTRAS_ROUTING";
/// Env var naming the route the wrapper selected for this run (sticky until it fails).
pub const PRIMARY_ENV: &str = "FREEHAND_EXTRAS_PRIMARY";
/// Set to "1" when the person forced the route with `--route NAME`: the forced route is used even while it is
/// cooling down or its daily budget is spent (F24).
pub const FORCED_ENV: &str = "FREEHAND_EXTRAS_ROUTE_FORCED";

struct Inner {
    extras: Extras,
    state: RouterState,
    home: PathBuf,
    active: Option<String>,
    forced: Option<String>,
}

pub(crate) struct FailoverClient {
    clients: BTreeMap<String, (Route, Arc<dyn ModelClient>)>,
    inner: Mutex<Inner>,
    route_calls: AtomicUsize,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl FailoverClient {
    /// Build a failover client from already-constructed per-route clients. Returns `None` when no route is usable.
    pub(crate) fn new(
        extras: Extras,
        home: PathBuf,
        clients: Vec<(Route, Arc<dyn ModelClient>)>,
        primary: Option<String>,
        state: RouterState,
        forced: Option<String>,
    ) -> Option<Arc<Self>> {
        if clients.is_empty() {
            return None;
        }
        let forced = forced.filter(|name| clients.iter().any(|(route, _)| &route.name == name));
        let mut map = BTreeMap::new();
        for (route, client) in clients {
            map.insert(route.name.clone(), (route, client));
        }
        let active = primary.filter(|name| map.contains_key(name));
        Some(Arc::new(Self {
            clients: map,
            inner: Mutex::new(Inner {
                extras,
                state,
                home,
                active,
                forced,
            }),
            route_calls: AtomicUsize::new(0),
        }))
    }

    /// The chosen route for the next attempt: the sticky `active` route when it is still available, else the best
    /// available one (`router::ordered_available`), else `None`. Records nothing; the caller begins the attempt.
    fn choose(&self) -> Option<(Route, Arc<dyn ModelClient>)> {
        let mut inner = lock(&self.inner);
        let now = now_secs();
        // Another process may have changed budgets/cooldowns: re-read before choosing when a state file exists
        // (F26). In-memory test routers have none, so their constructed state stays in force.
        if config::state_path(&inner.home).exists() {
            inner.state = config::load_state(&inner.home);
        }
        // `router::pick` lets an explicit `--route NAME` bypass cooldown and budget (F24); the failover client must
        // do the same or the forced route silently turns into another one (or an error).
        if let Some(forced) = inner.forced.clone() {
            if let Some((route, client)) = self.clients.get(&forced) {
                inner.active = Some(forced.clone());
                let route_for_state = inner.extras.routes.iter().find(|r| r.name == forced).cloned();
                if let Some(route_for_state) = route_for_state {
                    if let Ok(state) =
                        config::mutate_state(&inner.home, |state| state.begin_attempt(&route_for_state, now))
                    {
                        inner.state = state;
                    }
                }
                return Some((route.clone(), Arc::clone(client)));
            }
        }
        let names: Vec<String> = self.clients.keys().cloned().collect();
        let available = router::ordered_available(&inner.extras, &inner.state, now, |route| {
            names.iter().any(|name| name == &route.name)
        });
        if available.is_empty() {
            inner.active = None;
            return None;
        }
        let sticky = inner
            .active
            .clone()
            .filter(|name| available.iter().any(|route| &route.name == name));
        let chosen = sticky.unwrap_or_else(|| available[0].name.clone());
        inner.active = Some(chosen.clone());
        let entry = self.clients.get(&chosen)?;
        let route = inner.extras.routes.iter().find(|r| r.name == chosen).cloned();
        if let Some(route) = route {
            if let Ok(state) = config::mutate_state(&inner.home, |state| state.begin_attempt(&route, now)) {
                inner.state = state;
            }
        }
        Some((entry.0.clone(), Arc::clone(&entry.1)))
    }
    fn note_success(&self, route: &Route) {
        let mut inner = lock(&self.inner);
        let now = now_secs();
        if let Ok(state) = config::mutate_state(&inner.home, |state| state.note_success(route, now)) {
            inner.state = state;
        }
        inner.active = Some(route.name.clone());
    }

    /// Record a provider failure; returns whether the route was put into cooldown.
    fn note_failure(&self, route: &Route, failure: &ModelFailure, class: FailureClass) -> bool {
        let mut inner = lock(&self.inner);
        let mut cooled = false;
        let now = now_secs();
        if let Ok(state) = config::mutate_state(&inner.home, |state| {
            cooled = state.note_failure(route, now, class, failure.status, failure.code.as_deref());
        }) {
            inner.state = state;
        }
        if cooled && inner.active.as_deref() == Some(route.name.as_str()) {
            inner.active = None;
        }
        cooled
    }

    fn active_client(&self) -> Arc<dyn ModelClient> {
        let mut inner = lock(&self.inner);
        if let Some(name) = &inner.active {
            if let Some((_, client)) = self.clients.get(name) {
                return Arc::clone(client);
            }
        }
        let first = self.clients.iter().next().expect("at least one route");
        inner.active = Some(first.0.clone());
        Arc::clone(&first.1 .1)
    }

    #[cfg(test)]
    pub(crate) fn state_snapshot(&self) -> (RouterState, Option<String>) {
        let inner = lock(&self.inner);
        (inner.state.clone(), inner.active.clone())
    }

    #[cfg(test)]
    pub(crate) fn attempt_count(&self) -> usize {
        self.route_calls.load(Ordering::Relaxed)
    }

    fn call_impl<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
        cancel: Option<CancellationToken>,
        streaming: bool,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        Box::pin(async move {
            let hop_limit = self.clients.len().saturating_mul(2).max(2);
            let mut last: Option<ModelFailure> = None;
            for _ in 0..hop_limit {
                let Some((route, client)) = self.choose() else {
                    return Err(last.unwrap_or_else(|| {
                        ModelFailure::new(
                            "no routing-pool route is available (all routes are cooling down or out of daily budget); \
                             run `freehand-rs --routes`",
                        )
                    }));
                };
                self.route_calls.fetch_add(1, Ordering::Relaxed);
                let result = if streaming {
                    client
                        .call_streaming_cancellable(items, cfg, observer.clone(), cancel.clone())
                        .await
                } else {
                    client.call(items, cfg).await
                };
                match result {
                    Ok(reply) => {
                        self.note_success(&route);
                        return Ok(reply);
                    }
                    Err(failure) => {
                        let class =
                            classify::classify(failure.status, failure.code.as_deref(), Some(failure.layer.as_str()));
                        match class {
                            FailureClass::Fatal => return Err(failure),
                            FailureClass::Switch => {
                                self.note_failure(&route, &failure, class);
                                last = Some(failure);
                                continue;
                            }
                            FailureClass::Retry => {
                                // Hand the failure back so the turn loop's retry budget and Retry-After wait apply.
                                // Once the route cooled, the next attempt picks the next available route.
                                self.note_failure(&route, &failure, class);
                                return Err(failure);
                            }
                        }
                    }
                }
            }
            Err(last.unwrap_or_else(|| ModelFailure::new("the routing pool gave up after too many route switches")))
        })
    }
}

impl ModelClient for FailoverClient {
    fn call<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.call_impl(items, cfg, None, None, false)
    }

    fn call_streaming<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.call_impl(items, cfg, observer, None, true)
    }

    fn call_streaming_cancellable<'a>(
        &'a self,
        items: &'a [Value],
        cfg: &'a Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
        cancel: Option<CancellationToken>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<ModelReply, ModelFailure>> + Send + 'a>> {
        self.call_impl(items, cfg, observer, cancel, true)
    }

    fn steer(&self, text: &str) {
        self.active_client().steer(text);
    }

    fn take_steered(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (_, client) in self.clients.values() {
            out.extend(client.take_steered());
        }
        out
    }

    fn set_interactive(&self, interactive: bool) {
        for (_, client) in self.clients.values() {
            client.set_interactive(interactive);
        }
    }

    /// `agent.Agent.tools` (0.2.0): every route sends the same tool list, so the host's question schema goes to all
    /// of them.
    fn set_user_input(&self, spec: Option<Value>) {
        for (_, client) in self.clients.values() {
            client.set_user_input(spec.clone());
        }
    }

    fn anthropic_wire(&self) -> Option<Value> {
        self.active_client().anthropic_wire()
    }

    fn cache_keepalive<'a>(
        &'a self,
        wire: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, ModelFailure>> + Send + 'a>> {
        for (_, client) in self.clients.values() {
            if client.anthropic_wire().is_some() {
                return client.cache_keepalive(wire);
            }
        }
        match self.clients.values().next() {
            Some((_, client)) => client.cache_keepalive(wire),
            None => Box::pin(async { Err(ModelFailure::new("cache keep-alive is not supported by this client")) }),
        }
    }

    fn set_turn(&self, turn: i64) {
        for (_, client) in self.clients.values() {
            client.set_turn(turn);
        }
    }

    fn set_request_ends(&self, ends: Arc<std::sync::Mutex<Vec<usize>>>) {
        for (_, client) in self.clients.values() {
            client.set_request_ends(Arc::clone(&ends));
        }
    }

    fn clear_request_ends(&self) {
        for (_, client) in self.clients.values() {
            client.clear_request_ends();
        }
    }

    fn trace_note(&self, kind: &str, fields: serde_json::Map<String, Value>) {
        self.active_client().trace_note(kind, fields);
    }

    fn trace_edit(&self, turn: u64, when: &str, old: &[Value], new: &[Value]) {
        self.active_client().trace_edit(turn, when, old, new);
    }

    fn digest(&self, reply: &ModelReply, keep_reasoning: bool) -> Digest {
        self.active_client().digest(reply, keep_reasoning)
    }

    fn tool_result(&self, call_id: Option<&str>, output: &str) -> Value {
        self.active_client().tool_result(call_id, output)
    }

    fn note(&self, text: &str) -> Value {
        self.active_client().note(text)
    }

    fn user(&self, text: &str) -> Value {
        self.active_client().user(text)
    }

    fn user_parts(&self, text: &str, images: &[Value]) -> Value {
        self.active_client().user_parts(text, images)
    }

    fn retry_after(&self, failure: &ModelFailure) -> Option<f64> {
        self.active_client().retry_after(failure)
    }

    fn strip_images(&self, items: &mut [Value]) -> usize {
        self.active_client().strip_images(items)
    }

    fn pair_calls(&self, items: &mut Vec<Value>, text: &str) -> usize {
        self.active_client().pair_calls(items, text)
    }

    fn strip_reasoning(&self, items: &mut Vec<Value>) -> usize {
        self.active_client().strip_reasoning(items)
    }
}

/// Build the failover client from the plan file, or `None` when no route is compatible with the session.
///
/// `make` builds one ordinary client for a route's config (production: [`crate::send_client`]'s single-client builder).
/// Only routes whose provider speaks the same transcript [`Api`] as the session and that name a model (or are the
/// primary route, which may inherit the session's model) are included; Copilot routes never fail over (their adapter
/// is not an HTTP endpoint).
pub(crate) fn wrap<F>(
    base_cfg: &Value,
    plan_path: &Path,
    primary: Option<String>,
    make: F,
) -> Result<Option<Arc<dyn ModelClient>>, String>
where
    F: Fn(&Value) -> Result<Arc<dyn ModelClient>, String>,
{
    let home = plan_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let extras = config::load(&home)?;
    let base_name = base_cfg
        .get("provider")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(freehand_providers::RESPONSES);
    let base_provider = Provider::get(Some(base_name))?;
    if matches!(base_provider, Provider::Copilot) {
        return Ok(None);
    }
    let base_api: Api = base_provider.transcript_api();
    let state = config::load_state(&home);
    let forced = std::env::var(FORCED_ENV)
        .map(|value| value == "1")
        .unwrap_or(false)
        .then(|| primary.clone())
        .flatten();
    let mut clients: Vec<(Route, Arc<dyn ModelClient>)> = Vec::new();
    for route in &extras.routes {
        let Ok(provider) = Provider::get(Some(route.provider.as_str())) else {
            continue;
        };
        if matches!(provider, Provider::Copilot) || provider.transcript_api() != base_api {
            continue;
        }
        let is_primary = primary.as_deref() == Some(route.name.as_str());
        if route.model.is_empty() && !is_primary {
            // Another provider's model cannot be guessed (and the session's model may not exist there).
            continue;
        }
        let mut map = base_cfg.as_object().cloned().unwrap_or_default();
        map.insert("provider".to_string(), Value::String(route.provider.clone()));
        if route.api_base.is_empty() {
            map.remove("api_base");
        } else {
            map.insert("api_base".to_string(), Value::String(route.api_base.clone()));
        }
        if route.api_key_env.is_empty() {
            map.remove("api_key_env");
        } else {
            map.insert("api_key_env".to_string(), Value::String(route.api_key_env.clone()));
        }
        if !route.model.is_empty() {
            map.insert("model".to_string(), Value::String(route.model.clone()));
        }
        match make(&Value::Object(map)) {
            Ok(client) => clients.push((route.clone(), client)),
            Err(error) => eprintln!("[route] skipping {}: {error}", route.name),
        }
    }
    Ok(FailoverClient::new(extras, home, clients, primary, state, forced).map(|client| client as Arc<dyn ModelClient>))
}

/// Activate failover when `FREEHAND_EXTRAS_ROUTING` names a plan file (the optional wrapper sets it); otherwise
/// return `None` and the caller keeps its plain client.
pub(crate) fn wrap_from_env<F>(base_cfg: &Value, make: F) -> Result<Option<Arc<dyn ModelClient>>, String>
where
    F: Fn(&Value) -> Result<Arc<dyn ModelClient>, String>,
{
    // A subtask child (C9) already inherits its parent's routing decision; wrapping it again would look the
    // route up in the pool and fail when the pool is cooling down or out of budget.
    if std::env::var(crate::subtask::ENV_CHILD)
        .map(|value| value == "1")
        .unwrap_or(false)
    {
        return Ok(None);
    }
    let Some(path) = std::env::var_os(ROUTING_ENV).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let primary = std::env::var(PRIMARY_ENV).ok().filter(|name| !name.is_empty());
    wrap(base_cfg, Path::new(&path), primary, make)
}

#[cfg(test)]
mod tests;

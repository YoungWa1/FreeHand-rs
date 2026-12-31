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

use std::collections::{BTreeMap, HashSet};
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
    /// The last state write failed, so `state` holds changes the file does not. Later updates must build on
    /// `state` instead of reloading the stale file (R-2).
    dirty: bool,
}

pub(crate) struct FailoverClient {
    clients: BTreeMap<String, (Route, Arc<dyn ModelClient>)>,
    inner: Mutex<Inner>,
    /// Serializes routing-state transactions without holding a std mutex across an await; the cross-process file
    /// lock and fsync itself run on the blocking pool (`spawn_blocking`).
    state_gate: tokio::sync::Mutex<()>,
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
                dirty: false,
            }),
            state_gate: tokio::sync::Mutex::new(()),
            route_calls: AtomicUsize::new(0),
        }))
    }

    /// The base state for a locked update: unsaved in-memory state wins; otherwise an existing file is reloaded
    /// under the cross-process lock and a missing one is seeded from `inner.state`.
    fn state_base(inner: &Inner) -> config::StateBase {
        if inner.dirty {
            config::StateBase::Force(inner.state.clone())
        } else {
            config::StateBase::SeedIfMissing(inner.state.clone())
        }
    }

    /// The chosen route for the next attempt: the sticky `active` route when it is still available, else the best
    /// available one (`router::ordered_available`), else `None`. The check and `begin_attempt` happen in one locked
    /// state transaction (R-2), so two processes cannot both spend the last call of a daily budget. Errors from the
    /// state lock or write are returned instead of sending an uncounted request.
    #[cfg(test)]
    async fn choose(&self) -> Result<Option<(Route, Arc<dyn ModelClient>)>, String> {
        self.choose_excluding(&HashSet::new()).await
    }

    /// [`choose`] while skipping the routes in `exclude`.
    ///
    /// 0.2.2.3: a route that already failed with a Switch-class error in this call must not be picked again. With
    /// `cooldown_s: 0` the cooldown expires immediately, so the route would still be "available" and sticky and the
    /// switch loop would keep charging attempts to the same dead endpoint until `hop_limit`.
    async fn choose_excluding(
        &self,
        exclude: &HashSet<String>,
    ) -> Result<Option<(Route, Arc<dyn ModelClient>)>, String> {
        let _gate = self.state_gate.lock().await;
        let (home, base, extras, active, names, forced_route, excluded) = {
            let inner = lock(&self.inner);
            let names: Vec<String> = self.clients.keys().cloned().collect();
            let forced_route = inner
                .forced
                .as_ref()
                .and_then(|name| self.clients.get(name))
                .map(|(route, _)| route.clone())
                .filter(|route| !exclude.contains(&route.name));
            (
                inner.home.clone(),
                Self::state_base(&inner),
                inner.extras.clone(),
                inner.active.clone(),
                names,
                forced_route,
                exclude.clone(),
            )
        };
        let now = now_secs();
        let (chosen, state) = tokio::task::spawn_blocking(move || -> Result<(Option<String>, RouterState), String> {
            // `router::pick` lets an explicit `--route NAME` bypass cooldown and budget (F24); the failover client must
            // do the same or the forced route silently turns into another one (or an error).
            if let Some(route) = forced_route {
                let name = route.name.clone();
                let (state, _) = config::mutate_state_with(&home, base, |state| {
                    state.begin_attempt(&route, now);
                })?;
                return Ok((Some(name), state));
            }
            let (state, chosen) = config::mutate_state_with(&home, base, |state| {
                let available = router::ordered_available(&extras, state, now, |route| {
                    names.iter().any(|name| name == &route.name) && !excluded.contains(&route.name)
                });
                if available.is_empty() {
                    return None;
                }
                let sticky = active
                    .as_ref()
                    .and_then(|name| available.iter().find(|route| &route.name == name))
                    .cloned();
                let chosen = sticky.unwrap_or_else(|| available[0].clone());
                state.begin_attempt(&chosen, now);
                Some(chosen)
            })?;
            Ok((chosen.map(|route| route.name), state))
        })
        .await
        .map_err(|error| format!("routing state task failed: {error}"))??;
        let mut inner = lock(&self.inner);
        inner.state = state;
        inner.dirty = false;
        inner.active = chosen.clone();
        match chosen {
            None => Ok(None),
            Some(name) => {
                let (stored, client) = self
                    .clients
                    .get(&name)
                    .ok_or_else(|| format!("route `{name}` is not available"))?;
                Ok(Some((stored.clone(), Arc::clone(client))))
            }
        }
    }

    async fn note_success(&self, route: &Route) {
        let _gate = self.state_gate.lock().await;
        let (home, base) = {
            let inner = lock(&self.inner);
            (inner.home.clone(), Self::state_base(&inner))
        };
        let route_for_state = route.clone();
        let now = now_secs();
        let result = tokio::task::spawn_blocking(move || {
            config::mutate_state_with(&home, base, |state| state.note_success(&route_for_state, now))
        })
        .await
        .unwrap_or_else(|error| Err(format!("routing state task failed: {error}")));
        let mut inner = lock(&self.inner);
        match result {
            Ok((state, ())) => {
                inner.state = state;
                inner.dirty = false;
            }
            Err(error) => {
                // A reply that arrived is not lost to a failed counter write, but the failure is reported and the
                // in-memory state keeps the success so later choices do not reload the stale file (R-2).
                inner.state.note_success(route, now);
                inner.dirty = true;
                eprintln!("[route] could not persist routing state after a success: {error}");
            }
        }
        inner.active = Some(route.name.clone());
    }

    /// Record a provider failure; returns whether the route was put into cooldown.
    async fn note_failure(&self, route: &Route, failure: &ModelFailure, class: FailureClass) -> bool {
        let _gate = self.state_gate.lock().await;
        let (home, base) = {
            let inner = lock(&self.inner);
            (inner.home.clone(), Self::state_base(&inner))
        };
        let route_for_state = route.clone();
        let status = failure.status;
        let code = failure.code.clone();
        let now = now_secs();
        let result = tokio::task::spawn_blocking(move || {
            config::mutate_state_with(&home, base, |state| {
                state.note_failure(&route_for_state, now, class, status, code.as_deref())
            })
        })
        .await
        .unwrap_or_else(|error| Err(format!("routing state task failed: {error}")));
        let mut inner = lock(&self.inner);
        let cooled = match result {
            Ok((state, cooled)) => {
                inner.state = state;
                inner.dirty = false;
                cooled
            }
            Err(error) => {
                // Persisting failed, but the route must not stay sticky on the bad endpoint: apply the failure to
                // the in-memory state, report it, and keep `state` as the base for the next transaction (R-2).
                let cooled = inner
                    .state
                    .note_failure(route, now, class, failure.status, failure.code.as_deref());
                inner.dirty = true;
                eprintln!("[route] could not persist routing state after a failure: {error}");
                cooled
            }
        };
        if cooled && inner.active.as_deref() == Some(route.name.as_str()) {
            inner.active = None;
        }
        cooled
    }

    /// A client for the trait methods that only format transcript items (no route is attempted). Before the first
    /// `choose()` the alphabetically first route is a read-only fallback: writing it into `inner.active` would make
    /// it sticky and bypass the priority/`default_route` ordering of the first real call. A route selected by
    /// `choose()` (or one that just answered) is set as active there; every route in the pool speaks the same
    /// transcript API, so the fallback produces the same item shapes.
    fn active_client(&self) -> Arc<dyn ModelClient> {
        let inner = lock(&self.inner);
        if let Some(name) = &inner.active {
            if let Some((_, client)) = self.clients.get(name) {
                return Arc::clone(client);
            }
        }
        let first = self.clients.iter().next().expect("at least one route");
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
            // Routes that failed with a Switch-class error in this call; `choose_excluding` never picks one again,
            // so a zero-cooldown route cannot be retried (and charged) inside the same call.
            let mut tried: HashSet<String> = HashSet::new();
            for _ in 0..hop_limit {
                let chosen = match self.choose_excluding(&tried).await {
                    Ok(chosen) => chosen,
                    Err(error) => {
                        return Err(ModelFailure::new(format!(
                            "the routing pool state could not be updated: {error}"
                        )))
                    }
                };
                let Some((route, client)) = chosen else {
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
                        self.note_success(&route).await;
                        return Ok(reply);
                    }
                    Err(failure) => {
                        let class =
                            classify::classify(failure.status, failure.code.as_deref(), Some(failure.layer.as_str()));
                        match class {
                            FailureClass::Fatal => return Err(failure),
                            FailureClass::Switch => {
                                tried.insert(route.name.clone());
                                self.note_failure(&route, &failure, class).await;
                                last = Some(failure);
                                continue;
                            }
                            FailureClass::Retry => {
                                // Hand the failure back so the turn loop's retry budget and Retry-After wait apply.
                                // Once the route cooled, the next attempt picks the next available route.
                                self.note_failure(&route, &failure, class).await;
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

    fn prune_transformations(&self, items: &mut Vec<Value>, entries: &[Value], keep_ids: &[String]) -> usize {
        self.active_client().prune_transformations(items, entries, keep_ids)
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

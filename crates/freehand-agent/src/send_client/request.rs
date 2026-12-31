//! Request construction and the WebSocket/Copilot transport branch.
//!
//! Moved out of `send_client.rs` unchanged.

use super::*;

/// The runtime that drives `send::send` on the blocking thread.
///
/// One shared multi-thread runtime replaces the `current_thread` runtime that used to be built and torn down on
/// every model call (`docs/28` §1.1). Its worker threads drive the HTTP client while the blocking thread runs the
/// future, so `block_on` can be called from several requests at once.
fn request_runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("freehand-model-io")
            .enable_all()
            .build()
            .expect("model request runtime")
    })
}

impl SendClient {
    /// The one request path behind [`ModelClient::call`] and [`ModelClient::call_streaming`].
    ///
    /// Everything is cloned into the future, so it owns only `Send` values; the actual POST runs on a blocking
    /// thread because `send::send` takes a `&dyn HttpOnce`, which is not `Sync`.
    // The WebSocket state is a `tokio::sync::Mutex`: an async lock held across the send await is allowed, and it
    // replaces the standard mutex guard that used to sit across the await.
    pub(super) fn request(
        &self,
        items: &[Value],
        note: Option<Value>,
        config: Value,
        observer: Option<Arc<dyn Fn(&str, Value) + Send + Sync>>,
        cancel: Option<CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<ModelReply, ModelFailure>> + Send + 'static>> {
        let mut items = items.to_vec();
        if let Some(note) = note {
            items.push(note);
        }
        let provider = self.provider;
        let last_ws = Arc::clone(&self.last_ws);
        let pending_fallback = Arc::clone(&self.pending_fallback);
        let session_id = self.session_id.clone();
        let session_dir = self.session_dir.clone();
        let last_wire = Arc::clone(&self.last_wire);
        let keepalive_off = Arc::clone(&self.keepalive_off);
        let tools = if self.interactive.load(std::sync::atomic::Ordering::Relaxed) {
            let mut tools = self.tools.clone();
            // `agent.Agent.tools` (0.2.0): the question tool is the interactive host's, so it is never sent by a
            // headless run even when an agent object still carries a `Questions`.
            if let Some(spec) = self
                .user_input
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .clone()
            {
                tools.push(spec);
            }
            tools
        } else {
            self.tools_headless.clone()
        };
        let http = Arc::clone(&self.http);
        let overrides = self.overrides.clone();
        let stored_key = self.stored_key.clone();
        let plan = self.plan;
        let auth_json = self.auth_json.clone();
        let copilot = Arc::clone(&self.copilot);
        let copilot_home = self.copilot_home.clone();
        let ws_state = Arc::clone(&self.ws);
        let steers = self.steers.clone();
        let delivered = Arc::clone(&self.delivered);
        let trace = Arc::clone(&self.trace);
        let stream_trace = Arc::clone(&self.trace);
        let request_ends = Arc::clone(&self.request_ends);
        // `agent._summary` (`agent.Agent.take_pending`): reasoning-summary deltas accumulate until the summary part done
        // event writes one `summary` note on the trace. This is display/audit state, so it stays beside the
        // observer instead of the turn loop.
        let summary = Arc::new(Mutex::new(String::new()));
        let turn = self.turn.load(std::sync::atomic::Ordering::Relaxed);
        Box::pin(async move {
            let joined = tokio::task::spawn_blocking(move || {
                let mut config = config;
                // A summary request runs on its own cache history; the marker becomes upstream's `_compacting` (0.2.1).
                let summary_request = config
                    .as_object_mut()
                    .and_then(|map| map.remove(freehand_providers::send::SUMMARY_REQUEST_KEY))
                    .is_some_and(|value| value.as_bool().unwrap_or(false));
                config["compacting"] = Value::Bool(summary_request);
                // A routing-pool route client carries its own endpoint/model/key-variable choices: the turn loop
                // passes the session config to `call`, and without this merge every route would still send the
                // primary route's model and base URL (found by the real-server smoke test).
                merge_route_overrides(&mut config, overrides.as_ref());
                if plan {
                    // `providers.Responses` forces streaming and drops `max_output_tokens` when this is true
                    // (`providers.Responses`); upstream sets it from `kind == "chatgpt"` (`agent.Agent.load_state`).
                    config["plan"] = Value::Bool(true);
                }
                let mut send_cfg = SendConfig::new(provider, config);
                send_cfg.request_ends = if summary_request {
                    Arc::new(Mutex::new(Vec::new()))
                } else {
                    Arc::clone(&request_ends.lock().unwrap_or_else(|error| error.into_inner()))
                };
                send_cfg.session_id = Some(session_id);
                send_cfg.session_dir = session_dir.clone();
                send_cfg.stored_api_key = stored_key.clone();
                send_cfg.turn = turn;
                send_cfg.trace = Some(trace);
                // Remember the exact Anthropic wire body for cache keep-alive (0.1.6). 0.2.2.4: when keep-alive is
                // off, building it (a full clone plus image decode/re-encode for every request) was pure waste.
                if provider == Provider::Anthropic {
                    if keepalive_off.load(std::sync::atomic::Ordering::Relaxed) {
                        if let Ok(mut slot) = last_wire.lock() {
                            *slot = None;
                        }
                    } else {
                        let expanded = if let Some(dir) = session_dir.as_deref() {
                            freehand_core::imagefiles::outgoing_items(&items, "anthropic", dir)
                        } else {
                            items.clone()
                        };
                        let wire = freehand_providers::send::anthropic_wire_body(&send_cfg, &expanded, &tools);
                        if let Ok(mut slot) = last_wire.lock() {
                            *slot = Some(wire);
                        }
                    }
                }
                let runtime = request_runtime();
                // `agent._on_stream` (`agent.Agent._on_stream`) wraps the provider's event in the one observer kind the
                // interface knows: `("stream", {"event": kind, "data": data})`.
                let stream_trace = Arc::clone(&stream_trace);
                let stream_summary = Arc::clone(&summary);
                let handler = observer;
                // The stop button must also silence the display: the request itself is dropped by the caller, but a
                // transport that is mid-read (or the Copilot adapter) keeps delivering events for a moment. Upstream
                // drops the callback with the socket, so nothing reaches the interface after a stop.
                let observer_cancel = cancel.clone();
                // The wrapper exists even without a display listener: `agent._on_stream` always maintains the
                // trace's summary note (`agent.Agent._on_stream`); only the final observer call is conditional.
                let stream: Option<StreamObserver> = Some(Arc::new(move |event: &str, data: Value| {
                    if observer_cancel.as_ref().is_some_and(|token| token.is_cancelled()) {
                        return;
                    }
                    if event == "response.reasoning_summary_text.delta" {
                        if let Some(delta) = data.get("delta").and_then(Value::as_str) {
                            stream_summary
                                .lock()
                                .unwrap_or_else(|error| error.into_inner())
                                .push_str(delta);
                        }
                    } else if event == "response.reasoning_summary_part.done" {
                        let text =
                            std::mem::take(&mut *stream_summary.lock().unwrap_or_else(|error| error.into_inner()));
                        if !text.is_empty() {
                            if let Ok(mut guard) = stream_trace.lock() {
                                if let Some(trace) = guard.as_mut() {
                                    let n = trace.n();
                                    if n > 0 {
                                        let mut fields = Map::new();
                                        fields.insert("text".to_string(), Value::String(text));
                                        let _ = trace.note(Some(n), "summary", fields);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(handler) = handler.as_ref() {
                        handler("stream", json!({"event": event, "data": data}));
                    }
                }) as StreamObserver);
                runtime.block_on(async move {
                    if plan {
                        // `agent.credentials` (`agent.Agent.credentials`): the sign-in is the token, refreshed with the
                        // 300-second margin. A `NeedLogin` keeps its sentence and is not retried by the loop.
                        let Some(auth_json) = auth_json.as_deref() else {
                            return Err(ModelFailure::new("not signed in with ChatGPT; run `freehand login`"));
                        };
                        match freehand_providers::chatgpt::access_token(http.as_ref(), auth_json, false).await {
                            Ok(token) => send_cfg.api_key = Some(token),
                            Err(error) => return Err(ModelFailure::from_model_error(error.into_model_error())),
                        }
                    }
                    // `providers.Copilot.send` is the adapter branch: no URL, no HTTP body,
                    // and the session-scoped `Copilot` is what keeps the child process alive between turns. Doing
                    // this through `send_with_observer` would call `copilot::send_once` and start a child per turn.
                    if provider == Provider::Copilot {
                        return copilot_turn(
                            &copilot,
                            &copilot_home,
                            &items,
                            &send_cfg,
                            &tools,
                            stream.as_ref(),
                            cancel,
                        );
                    }
                    // The async guard is held across the send on purpose: this whole block runs inside the
                    // `spawn_blocking` closure, and upstream serialises the socket the same way (`_send_lock`). The
                    // async mutex keeps the exclusion without holding a standard guard across an await.
                    let mut ws_state = ws_state.lock().await;
                    if pending_fallback.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        // `agent.Agent.fallback_http`: sticky HTTPS and a fresh retry budget (F11).
                        let _ = ws_state.fallback("the WebSocket kept failing; continuing over HTTPS.");
                    }
                    let retry_stream = stream.clone();
                    let mut result = send::send_with_steer(
                        &items,
                        &send_cfg,
                        &tools,
                        http.as_ref(),
                        stream,
                        &mut ws_state,
                        &steers,
                        cancel.as_ref(),
                    )
                    .await;
                    // `agent.Agent.call_model`: a 401 on the ChatGPT sign-in forces one refresh and one retry; the token
                    // can be revoked server-side while its expiry still looks valid.
                    if plan && matches!(&result, Err(error) if error.status() == 401) {
                        if let Some(auth_json) = auth_json.as_deref() {
                            if let Ok(token) =
                                freehand_providers::chatgpt::access_token(http.as_ref(), auth_json, true).await
                            {
                                send_cfg.api_key = Some(token);
                                result = send::send_with_steer(
                                    &items,
                                    &send_cfg,
                                    &tools,
                                    http.as_ref(),
                                    retry_stream,
                                    &mut ws_state,
                                    &steers,
                                    cancel.as_ref(),
                                )
                                .await;
                            }
                        }
                    }
                    let used_ws = matches!(ws_state.last_transport(), freehand_providers::ws::Transport::WebSocket)
                        && !ws_state.ws_off();
                    last_ws.store(used_ws, std::sync::atomic::Ordering::SeqCst);
                    drop(ws_state);
                    match result {
                        Ok(reply) => {
                            if !reply.steered.is_empty() {
                                delivered
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .extend(reply.steered.iter().cloned());
                            }
                            Ok(ModelReply::from(reply))
                        }
                        // `agent.ModelError`: the provider's `ModelError` is the runtime's `ModelError`. Keeping
                        // `code` is what lets `rejects_transcript_edit()` recognise a 200-stream validation error.
                        Err(error) => Err(ModelFailure::from_model_error(error)),
                    }
                })
            })
            .await;
            match joined {
                Ok(result) => result,
                Err(error) => Err(ModelFailure::new(format!("the request task failed: {error}"))),
            }
        })
    }
}

/// `providers.Copilot.send` over the session-scoped adapter: validate, reuse/start the child, relay its events, and
/// map its `CopilotError` exactly as the provider layer already does (`status` becomes the HTTP status and `message`
/// the body, `providers.Copilot.send`).
///
/// `cancel` is upstream's `check=agent._check_cancel`: the adapter transport polls it every `min(remaining, 100 ms)`,
/// and returning an error there closes the child before the turn unwinds.
fn copilot_turn(
    copilot: &Mutex<Option<Copilot>>,
    home: &Path,
    items: &[Value],
    cfg: &SendConfig,
    tools: &[Value],
    observer: Option<&StreamObserver>,
    cancel: Option<CancellationToken>,
) -> Result<ModelReply, ModelFailure> {
    // A panic while another turn held the lock must not turn every later call into a transport failure.
    let mut slot = copilot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let copilot = slot.get_or_insert_with(|| Copilot::new(home));
    let has_cancel = cancel.is_some();
    let mut check = move || -> Result<(), CopilotError> {
        match &cancel {
            Some(token) if token.is_cancelled() => {
                // `_check_cancel` raises `Cancelled`, which never becomes an HTTPStatusError upstream. The caller
                // turns this into `TurnEnd::Cancelled` before the failure is examined; the status keeps any race from
                // looking retryable in the meantime.
                Err(CopilotError::with_status(CANCELLED, 499))
            }
            _ => Ok(()),
        }
    };
    let checked: Option<&mut dyn FnMut() -> Result<(), CopilotError>> = if has_cancel {
        Some(&mut check as &mut dyn FnMut() -> Result<(), CopilotError>)
    } else {
        None
    };
    match copilot.send_checked(items, cfg, tools, observer, checked) {
        Ok(reply) => Ok(ModelReply::from(reply)),
        Err(error) => Err(ModelFailure::from_model_error(error)),
    }
}

/// The sentence the Copilot adapter's `check` returns when the turn was cancelled; never shown as an error.
const CANCELLED: &str = "the turn was cancelled";

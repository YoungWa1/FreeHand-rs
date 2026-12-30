//! `control.Controller.resume` (0.2.1): the "Try again" retry of a failed model call, and the
//! observer/busy setup it shares with `send`.

use super::*;

impl Controller {
    /// Reset the stop button, attach the observer that turns agent callbacks into page events, and mark the
    /// runtime busy: the shared start path of `send` and the 0.2.1 `resume` ("Try again") retry.
    pub(super) fn arm_started_agent(self: &Arc<Self>, runtime: &mut Runtime, mut agent: Agent) -> Agent {
        // `control.Controller.send`: `self.invalidate_suggestion()` — a prediction for the old turn is stale.
        self.invalidate_suggestion();
        // `control.Controller.send`.
        agent.control.reset();
        // An interactive session never seeds from `task.md`: `Agent::run`'s `!resumed` branch is
        // the headless first turn (`agent.Agent`), and the person's message is already in the
        // transcript through `submit()`.
        agent.resumed = true;
        agent.headless = false;
        let tail = OutputTail::new(Arc::clone(self), Arc::clone(&self.log), self.dir.clone());
        let controller = Arc::clone(self);
        agent.observer = Some(Arc::new(move |kind: &str, data: Value| {
            // `control.Controller.turn`: a message the running call took from the inbox is shown as a
            // queued user turn, with the pictures stored and its queue id, not as an internal
            // `delivered` event the page does not know.
            if kind == "delivered" {
                let text = data.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                let entry = controller.forget_waiting(&text, "steer");
                let mut pictures: Vec<Value> = Vec::new();
                for part in data.get("images").and_then(Value::as_array).into_iter().flatten() {
                    let payload = freehand_core::tokens::image_payload(part);
                    let data_url = payload.split_once(',').map(|(_, data)| data).unwrap_or(&payload);
                    use base64::Engine as _;
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data_url) {
                        if let Ok(path) = freehand_workbench::export::store_image(&controller.dir, &bytes) {
                            pictures.push(json!(path.file_name().map(|name| name.to_string_lossy().into_owned())));
                        }
                    }
                }
                tail.observe(json!({
                    "type": "user",
                    "text": text,
                    "queued": true,
                    "queue_id": entry.and_then(|entry| entry.get("id").cloned()).unwrap_or(Value::Null),
                    "images": pictures.len(),
                    "pictures": pictures,
                }));
                return;
            }
            controller.end_retry_on_first_stream(kind);
            controller.prepare_observation(kind, &data);
            // A display problem must never stop the turn (`agent.Agent.log`).
            if let Some(event) = observed_event(kind, &data) {
                tail.observe(event);
            }
        }));
        *self.lock_cancel() = Some(agent.control.clone());
        runtime.steer = Some(agent.steer_handle());
        runtime.busy = true;
        runtime.stopping = false;
        runtime.asked_at = now_secs();
        agent
    }

    /// `control.Controller.send(Resume(turn))` (0.2.1, "Try again"): retry the failed model call *turn*.
    ///
    /// A retry is never queued as user input: it is refused while a turn is running (`idle`) or when the failed
    /// request is no longer the current one.
    pub fn resume(self: &Arc<Self>, turn: u64) -> Result<&'static str, RouteError> {
        enum Decision {
            Started(Box<Agent>),
            Refused(RouteError),
        }
        let decision = {
            let mut runtime = self.lock_runtime();
            if self.closed() {
                Decision::Refused(control_error("This session has been deleted."))
            } else if runtime.busy {
                Decision::Refused(control_error("This waits until the model is done."))
            } else if runtime.idle_ops > 0 {
                Decision::Refused(control_error("This waits until the current action is done."))
            } else if let Some(failure) = runtime.failure.clone() {
                Decision::Refused(agent_error(failure))
            } else if let Some(mut agent) = runtime.agent.take() {
                // `control.Controller.send`: `self.agent.sync()` reads what another process may have written.
                if agent.sync().is_err() || !agent.can_resume(turn) {
                    runtime.agent = Some(agent);
                    Decision::Refused(control_error("This failed request is no longer current."))
                } else if self.locked_elsewhere() {
                    runtime.agent = Some(agent);
                    self.elsewhere.store(true, Ordering::SeqCst);
                    Decision::Refused(control_error(
                        "The model is working on this session in another Freehand window or terminal. \
                         Your message stays in the input: send it once that turn is done.",
                    ))
                } else if cfg!(windows) && !has_bash() {
                    runtime.agent = Some(agent);
                    Decision::Refused(control_error(format!(
                        "Freehand needs Git Bash: {NO_BASH}. Then restart Freehand and send again."
                    )))
                } else if let Some(problem) = agent
                    .cfg
                    .as_object()
                    .and_then(|cfg| credentials_problem(cfg, &self.auth_json))
                {
                    runtime.agent = Some(agent);
                    Decision::Refused(RouteError::Settings { message: problem })
                } else {
                    Decision::Started(Box::new(self.arm_started_agent(&mut runtime, agent)))
                }
            } else {
                Decision::Refused(agent_error("This session's agent is not available.".to_string()))
            }
        };
        match decision {
            Decision::Refused(error) => Err(error),
            Decision::Started(agent) => {
                let this = Arc::clone(self);
                let worker =
                    tokio::task::spawn_blocking(move || work(this, WorkStart::Resume(turn), Vec::new(), *agent));
                tokio::spawn(async move {
                    if let Err(error) = worker.await {
                        eprintln!("freehand: the turn worker ended abnormally: {error}");
                    }
                });
                Ok(STARTED)
            }
        }
    }
}

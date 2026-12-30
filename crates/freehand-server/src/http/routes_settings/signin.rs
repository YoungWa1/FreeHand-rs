//! The sign-in state machines behind `POST /api/login` for ChatGPT and GitHub Copilot (`server.Hub.sign_in`
//! and `server.Hub.sign_in_copilot`).
//!
//! 0.2.2 keeps the latest ChatGPT sign-in apart from the state Settings shows (`Hub._chatgpt_signin`), reuses a
//! pending ChatGPT sign-in even when another service is displayed, and stops a worker from overwriting a newer
//! sign-in in `hub.signin`. The control crate's `Hub` only exposes the displayed `SignInState`; this module keeps
//! the per-hub pending ChatGPT state and the ownership of the displayed value beside it.

use super::*;
use crate::hub::SignInState;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex as StdMutex, OnceLock, PoisonError as Poisoned, Weak};

/// `copilot.invoke`'s default (`copilot.INSTALL`): the long operations' idle budget.
const COPILOT_LOGIN_TIMEOUT: Duration = Duration::from_secs(600);

/// `copilot.INSTALL`, the sentence every unavailable path shows.
pub(crate) const COPILOT_INSTALL: &str =
    "Install Copilot support with Python 3.11+: uv tool install --python 3.12 \"freehand-ai[copilot]\".";

/// `copilot.available()` (`copilot.available`, Rust spec §7.2): the interpreter named by
/// `FREEHAND_COPILOT_PYTHON` really can `import copilot, freehand.copilot_bridge`. The probe is honest on a machine
/// with no SDK, which is what makes the settings row report "not available" instead of pretending.
fn copilot_available() -> bool {
    freehand_core::copilot::available()
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn next_token() -> u64 {
    NEXT_TOKEN.fetch_add(1, Ordering::SeqCst)
}

/// One hub's sign-in bookkeeping: the latest ChatGPT state, the latest Copilot state, and which state owns
/// `hub.signin` together with the value last written there (so an external writer is never overwritten).
struct Track {
    hub: Weak<Hub>,
    chatgpt: Option<(u64, SignInState)>,
    copilot: Option<(u64, SignInState)>,
    display: Option<(u64, SignInState)>,
}

impl Track {
    fn new(hub: &Arc<Hub>) -> Self {
        Self {
            hub: Arc::downgrade(hub),
            chatgpt: None,
            copilot: None,
            display: None,
        }
    }

    fn state(&self, token: u64) -> Option<&SignInState> {
        if let Some((id, state)) = &self.chatgpt {
            if *id == token {
                return Some(state);
            }
        }
        if let Some((id, state)) = &self.copilot {
            if *id == token {
                return Some(state);
            }
        }
        None
    }

    fn set_state(&mut self, token: u64, state: SignInState) {
        if let Some((id, slot)) = &mut self.chatgpt {
            if *id == token {
                *slot = state;
                return;
            }
        }
        if let Some((id, slot)) = &mut self.copilot {
            if *id == token {
                *slot = state;
            }
        }
    }
}

fn tracks() -> &'static StdMutex<std::collections::HashMap<usize, Track>> {
    static TRACKS: OnceLock<StdMutex<std::collections::HashMap<usize, Track>>> = OnceLock::new();
    TRACKS.get_or_init(|| StdMutex::new(std::collections::HashMap::new()))
}

/// Run *f* with the bookkeeping of *hub*, dropping entries whose hub has been dropped.
fn with_track<R>(hub: &Arc<Hub>, f: impl FnOnce(&mut Track) -> R) -> R {
    let mut map = tracks().lock().unwrap_or_else(Poisoned::into_inner);
    map.retain(|_, track| track.hub.strong_count() > 0);
    let track = map.entry(Arc::as_ptr(hub) as usize).or_insert_with(|| Track::new(hub));
    f(track)
}

/// `not (done or error)`: a state that is still in flight.
fn pending(state: &SignInState) -> bool {
    let failed = state.error.as_deref().is_some_and(|error| !error.is_empty());
    state.done != Some(true) && !failed
}

/// Forget display ownership when `hub.signin` was replaced directly (a test or another caller).
fn sync_display(track: &mut Track, hub: &Hub) {
    if let Some((_, recorded)) = &track.display {
        if hub.signin_snapshot() != *recorded {
            track.display = None;
        }
    }
}

/// Make *state* the value `GET /api/settings` shows and record that *token* owns it.
fn show(hub: &Hub, track: &mut Track, token: u64, state: &SignInState) {
    hub.set_signin(state.clone());
    track.display = Some((token, state.clone()));
}

/// Update the state of *token* (even while it is not displayed) and republish it only when it owns `hub.signin`.
fn update_state(hub: &Arc<Hub>, token: u64, mutate: impl FnOnce(&mut SignInState)) {
    with_track(hub, |track| {
        sync_display(track, hub);
        let Some(mut state) = track.state(token).cloned() else {
            return;
        };
        mutate(&mut state);
        track.set_state(token, state.clone());
        if track.display.as_ref().is_some_and(|(id, _)| *id == token) {
            show(hub, track, token, &state);
        }
    });
}

fn token_state(hub: &Arc<Hub>, token: u64) -> Option<SignInState> {
    with_track(hub, |track| {
        sync_display(track, hub);
        track.state(token).cloned()
    })
}

/// The pending ChatGPT sign-in to reuse (`server.Hub._chatgpt_signin`, 0.2.2), if it is still in flight.
fn pending_chatgpt(track: &Track) -> Option<(u64, SignInState)> {
    let (token, state) = track.chatgpt.as_ref()?;
    pending(state).then(|| (*token, state.clone()))
}

/// `Hub.sign_in` (`server.Hub.sign_in`, 0.2.2): start the ChatGPT browser sign-in through the shared OAuth module,
/// reuse a pending one even when Settings currently displays another service, and return its state (with `url` as
/// soon as the flow has an authorize address, waited for up to 20 s like upstream's `ready.wait(20)`). The page
/// opens the URL and polls `GET /api/settings` until `signin.done`.
pub fn sign_in(hub: &Arc<Hub>) -> Value {
    enum Start {
        Reused(SignInState),
        New(u64),
    }
    let start = with_track(hub, |track| {
        sync_display(track, hub);
        if let Some((token, state)) = pending_chatgpt(track) {
            show(hub, track, token, &state);
            return Start::Reused(state);
        }
        let token = next_token();
        let state = SignInState {
            url: None,
            error: None,
            done: Some(false),
            code: None,
            service: Some("chatgpt".to_string()),
        };
        track.chatgpt = Some((token, state.clone()));
        show(hub, track, token, &state);
        Start::New(token)
    });
    let token = match start {
        Start::Reused(state) => return state.as_json(),
        Start::New(token) => token,
    };
    let worker_hub = Arc::clone(hub);
    let (url_tx, url_rx) = std::sync::mpsc::channel::<String>();
    let url_slot = std::sync::Mutex::new(Some(url_tx));
    let spawned = std::thread::Builder::new()
        .name("freehand-signin".to_string())
        .spawn(move || {
            let store = ServerAuthStore::new(&worker_hub.freehand_home());
            let open_browser = |url: &str| {
                update_state(&worker_hub, token, |state| state.url = Some(url.to_string()));
                if let Ok(mut slot) = url_slot.lock() {
                    if let Some(sender) = slot.take() {
                        let _ = sender.send(url.to_string());
                    }
                }
            };
            let notify = |_text: &str| {};
            let mut deps = freehand_providers::oauth::Deps::real();
            deps.open_browser = Some(&open_browser);
            deps.notify = &notify;
            let outcome = freehand_providers::oauth::login(&store, &deps);
            update_state(&worker_hub, token, |state| match outcome {
                Ok(_) => {
                    state.done = Some(true);
                    state.error = None;
                }
                Err(error) => {
                    state.done = Some(false);
                    state.error = Some(error.to_string());
                }
            });
        });
    if spawned.is_err() {
        update_state(hub, token, |state| {
            state.done = Some(false);
            state.error = Some("Could not start the ChatGPT sign-in.".to_string());
        });
        return token_state(hub, token).unwrap_or_default().as_json();
    }
    // Ready when the address exists, the flow failed early (the sender is dropped), or 20 s have passed.
    let _ = url_rx.recv_timeout(Duration::from_secs(20));
    token_state(hub, token).unwrap_or_default().as_json()
}

/// `Hub.sign_in_copilot` (`server.Hub.sign_in_copilot`): start the official runtime's device-code sign-in on a worker
/// thread, republish its state — the verification URL and code as they arrive, then `done` or `error` — on the hub,
/// and answer the page after at most a second.
///
/// The first check is upstream's, and it is what makes every path on a machine without the optional Python SDK a
/// plain 400 with [`COPILOT_INSTALL`]; nothing can be faked, because `available()` is the real import probe.
pub(crate) fn sign_in_copilot(hub: Arc<Hub>, allow_plaintext: bool) -> Result<Value, RouteError> {
    if !copilot_available() {
        return Err(RouteError::api(StatusCode::BAD_REQUEST, COPILOT_INSTALL));
    }
    // `server.Hub.sign_in_copilot` (0.1.4): the page is asked first, so no device code is issued for a sign-in the
    // runtime could only keep in a file the person never agreed to.
    if !allow_plaintext {
        let consent = hub.freehand_home().join("copilot-sdk");
        return Ok(json!({
            "service": COPILOT,
            "consent": consent.to_string_lossy(),
            "url": Value::Null,
            "code": Value::Null,
            "error": Value::Null,
            "done": false,
        }));
    }
    // `server.Hub.sign_in_copilot`: an unfinished Copilot sign-in is answered as it stands rather than started twice.
    enum Start {
        Existing(Value),
        New(u64),
    }
    let start = with_track(&hub, |track| {
        sync_display(track, &hub);
        let current = hub.signin_snapshot();
        if current.service.as_deref() == Some(COPILOT) && pending(&current) {
            return Start::Existing(current.as_json());
        }
        let token = next_token();
        let state = SignInState {
            url: None,
            code: None,
            error: None,
            done: Some(false),
            service: Some(COPILOT.to_string()),
        };
        track.copilot = Some((token, state.clone()));
        show(&hub, track, token, &state);
        Start::New(token)
    });
    let token = match start {
        Start::Existing(state) => return Ok(state),
        Start::New(token) => token,
    };

    let (sender, receiver) = std::sync::mpsc::channel::<()>();
    let worker = Arc::clone(&hub);
    let notice = sender.clone();
    let spawned = std::thread::Builder::new()
        .name("freehand-copilot-signin".to_string())
        .spawn(move || {
            // `notify` (`server.Hub.sign_in_copilot.notify`): `state.update(message["login"])` for the device code; only the two
            // documented display fields (`url`, `code`) are kept, never a credential.
            let home = worker.freehand_home();
            let outcome = {
                let mut notify = |message: &Value| {
                    let Some(login) = message.get("login").filter(|value| truthy(Some(value))) else {
                        return;
                    };
                    update_state(&worker, token, |state| {
                        if let Some(url) = login.get("url").filter(|value| truthy(Some(value))) {
                            state.url = Some(py_str_of_value(url));
                        }
                        if let Some(code) = login.get("code").filter(|value| truthy(Some(value))) {
                            state.code = Some(py_str_of_value(code));
                        }
                    });
                    let _ = notice.send(());
                };
                let mut data = serde_json::Map::new();
                data.insert("allow_plaintext".to_string(), Value::Bool(true));
                freehand_core::copilot::invoke_with(
                    &home,
                    "login",
                    Some(&data),
                    Some(&mut notify),
                    COPILOT_LOGIN_TIMEOUT,
                )
            };
            // `server.Hub.sign_in_copilot`: a completed sign-in is `done`; a runtime failure is its message; an
            // unauthenticated answer is the fixed sentence upstream raises as a `CopilotError`.
            match outcome {
                Ok(result) if truthy(result.get("authenticated")) => {
                    update_state(&worker, token, |state| {
                        state.done = Some(true);
                        state.error = None;
                    });
                }
                Ok(_) => {
                    update_state(&worker, token, |state| {
                        state.error = Some("GitHub Copilot sign-in was not completed.".to_string());
                    });
                }
                Err(error) => {
                    update_state(&worker, token, |state| state.error = Some(error.to_string()));
                }
            }
            let _ = sender.send(());
        });
    if spawned.is_err() {
        update_state(&hub, token, |state| {
            state.error =
                Some("Could not sign in with GitHub Copilot. Check the SDK installation and network.".to_string());
        });
        return Ok(token_state(&hub, token).unwrap_or_default().as_json());
    }
    // `ready.wait(1)`: long enough for the device code, never a whole browser sign-in.
    let _ = receiver.recv_timeout(Duration::from_secs(1));
    Ok(token_state(&hub, token).unwrap_or_default().as_json())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::ServerConfig;

    fn test_hub() -> Arc<Hub> {
        let root = std::env::temp_dir().join(format!("freehand-signin-{}", Hub::token()));
        let _ = std::fs::create_dir_all(&root);
        let hub = Hub::new(root, "test-build", "0.2.2", ServerConfig::default());
        hub.set_port(1);
        Arc::new(hub)
    }

    #[test]
    fn a_pending_chatgpt_signin_is_reused_until_it_finishes_or_fails() {
        let hub = test_hub();
        let token = next_token();
        let pending_state = SignInState {
            url: Some("https://example.test/a".to_string()),
            error: None,
            done: Some(false),
            code: None,
            service: Some("chatgpt".to_string()),
        };
        with_track(&hub, |track| {
            track.chatgpt = Some((token, pending_state.clone()));
            show(&hub, track, token, &pending_state);
        });
        let reused = sign_in(&hub);
        assert_eq!(reused["url"], "https://example.test/a");
        assert_eq!(reused["service"], "chatgpt");

        let copilot = SignInState {
            url: None,
            error: None,
            done: Some(false),
            code: Some("CODE".to_string()),
            service: Some("copilot".to_string()),
        };
        hub.set_signin(copilot.clone());
        update_state(&hub, token, |state| {
            state.url = Some("https://example.test/b".to_string());
        });
        assert_eq!(
            hub.signin_snapshot(),
            copilot,
            "a worker must not replace another sign-in"
        );

        let reused = sign_in(&hub);
        assert_eq!(reused["url"], "https://example.test/b");
        assert_eq!(hub.signin_snapshot().service.as_deref(), Some("chatgpt"));

        with_track(&hub, |track| {
            if let Some((_, state)) = &mut track.chatgpt {
                state.done = Some(true);
            }
            assert!(pending_chatgpt(track).is_none(), "a finished sign-in is not reused");
            if let Some((_, state)) = &mut track.chatgpt {
                state.done = Some(false);
                state.error = Some("declined".to_string());
            }
            assert!(pending_chatgpt(track).is_none(), "a failed sign-in is not reused");
        });
    }
}

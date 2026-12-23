//! The shared state: token, build, active timestamp, controllers, and the shutdown hook.
//!
//! `controllers` is `Hub.controllers` (`server.Hub`): one lazy [`Controller`] per session id, built on first
//! use and kept. Two things are injectable because a test must never touch `~/.freehand`: [`Hub::sessions_root`] and
//! [`Hub::freehand_home`]. Their defaults are `freehand_session`'s, so production reads the real tree.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use base64::Engine;
use serde_json::{json, Value};

use crate::control::Controller;
use crate::r#static::StaticFiles;
use crate::sse::Session;
use freehand_core::py::truthy;

/// `server.PING_S` (0.1.4): how long a GET ticket lasts. Shortened in the 2026-12-23 security review: a ticket is
/// no longer extended while the page stays open, so this bounds how long a URL that leaks (clipboard, screenshot,
/// log) stays usable.
pub const TICKET_TTL_S: f64 = 600.0;
/// `server.PING_S`: the sub-paths a session ticket may read.
///
/// `events` is deliberately absent (2026-12-23 security review H5): the event stream carries assistant and tool
/// output, so it must not be reachable with a URL ticket. The page opens it with `fetch` and its `Bearer` token.
pub const TICKET_ROUTES: [&str; 4] = ["images", "queued-images", "file", "pdf"];

/// Timing knobs. Module constants in Python; injectable here so a ping test does not wait fifteen seconds.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub ping: Duration,
    pub watch_every: Duration,
    pub tail_every: Duration,
    pub body_max: usize,
    pub image_max: usize,
    pub web_dir: Option<PathBuf>,
    /// `server.PING_S`: how long a GET ticket lasts. A test shortens it instead of waiting half an hour.
    pub ticket_ttl: f64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            ping: Duration::from_secs(15),
            watch_every: Duration::from_millis(500),
            tail_every: Duration::from_millis(200),
            body_max: 64_000_000,
            image_max: 4_000_000,
            web_dir: None,
            ticket_ttl: TICKET_TTL_S,
        }
    }
}

/// `Hub.signin` (`server.Hub`, `528-549`): the ChatGPT sign-in under way, as `settings()` shows it.
///
/// Upstream keeps a plain dict and starts a browser flow in a worker thread. This build does the same through
/// [`crate::http::routes_settings::sign_in`] (shared OAuth with the CLI); the state lives on the hub because
/// `GET /api/settings` must show the same one `POST /api/login` returned.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignInState {
    pub url: Option<String>,
    pub error: Option<String>,
    /// `None` until a sign-in is asked for: upstream starts with `self.signin = {}`, so `settings()` reports
    /// `done: null` (`server.Hub.sign_in_copilot`), and only `sign_in`/`sign_in_copilot` write a bool.
    pub done: Option<bool>,
    /// `server.Hub.sign_in_copilot` also reads `code` and `service`; upstream's state starts them at `None`.
    pub code: Option<String>,
    pub service: Option<String>,
}

impl SignInState {
    /// The five keys, in the order `settings()` takes them (`server.Hub.settings`).
    pub fn as_json(&self) -> Value {
        json!({
            "url": self.url,
            "error": self.error,
            "done": self.done,
            "code": self.code,
            "service": self.service,
        })
    }
}

/// Everything one running server shares between requests.
pub struct Hub {
    pub cwd: PathBuf,
    pub token: String,
    pub build: String,
    pub active: AtomicU64,
    pub config: ServerConfig,
    pub version: String,
    pub started: f64,
    /// The startup snapshot of the page (`static.rs`). Never re-read: an update on disk is not paired with the
    /// running API until a restart.
    pub static_files: StaticFiles,
    /// Where `web_theme` is read from, per `GET /`. Injectable so a test never reads the machine's settings.
    pub settings_path: Option<PathBuf>,
    /// `sessions_dir()` (`paths.rs:59`), injectable for tests.
    pub sessions_root: Option<PathBuf>,
    /// `auth.home()`: the FreeHand home (`~/.freehand` unless `FREEHAND_HOME`), for a No-project session's folder.
    pub freehand_home: Option<PathBuf>,
    /// `Hub.on_shutdown`: `Some` only in the background ("daemon") mode where `POST /api/shutdown` may stop it.
    /// `None` is the normal `freehand web` server, which answers 404 (`server.Hub`).
    pub on_shutdown: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// `Hub.signin`: what `POST /api/login` for `chatgpt` started, as `settings()` reports it.
    pub signin: Mutex<SignInState>,
    /// Where a controller's model client comes from. `None` is production (`send_client::build_client`); the turn
    /// tests set a scripted one so no test ever sends a request. Read when a controller is first built.
    pub client_factory: Option<Arc<crate::control::ClientFactory>>,
    /// `providers.api_key`'s second source (`~/.freehand/auth.json`). `None` is the real home; a test injects a file
    /// of its own so an ambient key on the machine cannot decide the outcome.
    pub auth_json: Option<PathBuf>,
    /// `Hub.html_previews` (`server.Hub`): the separate loopback origin a document is previewed on (`P0-2`).
    /// One per hub, started lazily the first time a document is opened in the browser.
    pub html_previews: crate::html_preview::HtmlPreviews,
    port: AtomicU16,
    controllers: Mutex<HashMap<String, Arc<Controller>>>,
    /// `Hub.tickets` (`server.Hub`, 0.1.4): `value -> (scope, expiry)`. URLs the browser loads itself carry one
    /// of these instead of the session token.
    tickets: Mutex<HashMap<String, (String, f64)>>,
    /// Shutdown broadcast for long-lived SSE responses (F45/F83): once the server begins its graceful shutdown,
    /// every event stream ends so axum does not wait forever on idle keep-alive connections.
    shutdown_tx: tokio::sync::watch::Sender<bool>,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub")
            .field("cwd", &self.cwd)
            .field("build", &self.build)
            .field("version", &self.version)
            .field("port", &self.port())
            .field("static_files", &self.static_files.len())
            .field("controllers", &self.controller_count())
            .finish()
    }
}

impl Hub {
    pub fn new(cwd: PathBuf, build: impl Into<String>, _version: impl Into<String>, config: ServerConfig) -> Self {
        let web_dir = config.web_dir.clone().unwrap_or_else(default_web_dir);
        let static_files = match StaticFiles::load(&web_dir) {
            Ok(files) => files,
            Err(error) => {
                // Same intent as the import-time read upstream: say it clearly, but still start the API.
                eprintln!(
                    "freehand-server: cannot read the page directory {}: {error}",
                    web_dir.display()
                );
                StaticFiles::empty()
            }
        };
        Self {
            cwd,
            token: Self::token(),
            build: build.into(),
            active: AtomicU64::new(now_millis()),
            config,
            // The product version is upstream's `__version__`, which lives in `freehand-core`; the workspace
            // package carries the same 0.1.3 since the v0.1.3 baseline upgrade.
            version: freehand_core::APP_VERSION.to_string(),
            started: now_secs(),
            static_files,
            settings_path: Some(freehand_session::paths::settings_path()),
            sessions_root: Some(freehand_session::paths::sessions_dir()),
            freehand_home: Some(freehand_session::paths::home()),
            on_shutdown: Mutex::new(None),
            signin: Mutex::new(SignInState::default()),
            client_factory: None,
            // `auth.home() / "auth.json"` (`providers.Anthropic.send`). Without it the server could not read a key saved by
            // `login`, and a gateway answered 401 "requires an API key" even though the key was on disk.
            auth_json: Some(freehand_session::paths::auth_json()),
            html_previews: crate::html_preview::HtmlPreviews::new(),
            port: AtomicU16::new(0),
            controllers: Mutex::new(HashMap::new()),
            tickets: Mutex::new(HashMap::new()),
            shutdown_tx: tokio::sync::watch::channel(false).0,
        }
    }

    /// `secrets.token_urlsafe(24)`: 24 random bytes, base64url without padding — exactly 32 characters.
    pub fn token() -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 24]>())
    }

    /// A receiver that resolves `true` when this server begins shutting down.
    pub fn shutdown_receiver(&self) -> tokio::sync::watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    /// Tell every SSE stream to end (called when the graceful shutdown starts).
    pub fn begin_shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    /// A value for one GET scope.
    ///
    /// Each call mints a fresh ticket with its own expiry; a `held` ticket is never extended (2026-12-23 security
    /// review H5). Earlier tickets stay valid until their own expiry so URLs already built with them keep working,
    /// but nothing can keep one alive indefinitely while the page stays open.
    pub fn issue_ticket(&self, scope: &str) -> String {
        let now = now_secs();
        let mut tickets = self.tickets.lock().unwrap_or_else(PoisonError::into_inner);
        tickets.retain(|_, (_, expiry)| *expiry > now);
        let ticket = Self::token();
        tickets.insert(ticket.clone(), (scope.to_string(), now + self.config.ticket_ttl));
        ticket
    }

    /// `Hub.ticket_allows` (`server.Hub.ticket_allows`, 0.1.4): a ticket is good for its scope and only its scope.
    pub fn ticket_allows(&self, ticket: &str, path: &str) -> bool {
        let scope = {
            let mut tickets = self.tickets.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((scope, expiry)) = tickets.get(ticket) else {
                return false;
            };
            if *expiry <= now_secs() {
                tickets.remove(ticket);
                return false;
            }
            scope.clone()
        };
        if scope == "/api/workbench/bootstrap.js" {
            return path == scope;
        }
        if scope.starts_with("/api/sessions/") && scope.ends_with('/') && path.starts_with(&scope) {
            // A ticket that ends up in a copied image URL is limited to the read-only image/file GET categories of
            // that session (images, queued-images, file, pdf). `events` was removed in the 2026-12-23 security review (H5).
            return path[scope.len()..]
                .split('/')
                .next()
                .is_some_and(|first| TICKET_ROUTES.contains(&first));
        }
        false
    }

    /// Record that a request happened, for the idle shutdown timer.
    pub fn touch(&self) {
        self.active.store(now_millis(), Ordering::SeqCst);
    }

    /// The real listening port. `Hub::new` cannot know it: it is learned after `bind`, and the cookie name and
    /// accepted `Host`/*Origin* both include it (`server.Hub`, `667-669`).
    pub fn set_port(&self, port: u16) {
        self.port.store(port, Ordering::SeqCst);
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::SeqCst)
    }

    /// `freehand_token_{port}`. Browsers keep cookies per host, not per port, so a second server on the same host
    /// would otherwise sign the first one out.
    pub fn cookie_name(&self) -> String {
        format!("freehand_token_{}", self.port())
    }

    /// `sessions_dir()`: where session folders live. Injected by a test, so nothing reads the real home.
    pub fn sessions_root(&self) -> PathBuf {
        self.sessions_root
            .clone()
            .unwrap_or_else(freehand_session::paths::sessions_dir)
    }

    /// `auth.home()`: the FreeHand home, where a No-project session's own folder is made.
    pub fn freehand_home(&self) -> PathBuf {
        self.freehand_home.clone().unwrap_or_else(freehand_session::paths::home)
    }

    /// Register a controller a test built: the SSE tests do this with a detached state and no folder
    /// (`m6_core.rs`). Production reaches controllers through [`Hub::controller`].
    pub fn register_controller(&self, sid: &str, controller: Arc<Controller>) {
        self.controllers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(sid.to_string(), controller);
    }

    /// The compatibility form the first slice's tests use: a controller around an event log they already hold, so
    /// `seq`, the replay window and the `busy` flag keep working.
    pub fn register_session(&self, sid: &str, session: Arc<Session>) {
        self.register_controller(sid, Arc::new(Controller::with_log(sid, session)));
    }

    /// A registered controller, without touching the disk.
    pub fn registered(&self, sid: &str) -> Option<Arc<Controller>> {
        self.controllers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(sid)
            .cloned()
    }

    /// `Hub.controller` (`server.Hub.controller`): the cached one, else a folder that holds a `session.json`, else 404.
    ///
    /// The path checks come first, exactly as upstream: a `/` in the id, `.` or `..`, or no `session.json` is
    /// `{"error": "No such session.", "code": "error"}` with 404.
    ///
    /// This is the **sync** form, for callers that are not on an async path: the workbench port's `context()`
    /// (`routes_workbench.rs`, a synchronous trait method) and [`Hub::remove`]. Handlers use
    /// [`Hub::controller_async`], which moves the same work to the blocking pool.
    pub fn controller(&self, sid: &str) -> Result<Arc<Controller>, crate::control::RouteError> {
        if let Some(found) = self.registered(sid) {
            return Ok(found);
        }
        self.load_controller(sid)
    }

    /// [`Hub::controller`] for a handler: the same lookup, with the first-request disk work on the blocking pool.
    ///
    /// A cache miss stats `session.json` and builds the controller, which reads `config.json`, `messages.json` and
    /// the settings' title list — file IO on the runtime worker the request happens to be on, once per session per
    /// process. The cache hit stays inline: it is one mutex and an `Arc`, not worth a task hop. Upstream does both on
    /// an `RLock`-guarded dict from a thread pool, so either way the reply is the same.
    ///
    /// Both halves of the cold path go into one `spawn_blocking` closure rather than `tokio::fs::try_exists` followed
    /// by a second hop: one offload, one thread-pool task, and the stat and the build see the same directory.
    pub async fn controller_async(self: &Arc<Self>, sid: &str) -> Result<Arc<Controller>, crate::control::RouteError> {
        if let Some(found) = self.registered(sid) {
            return Ok(found);
        }
        let hub = Arc::clone(self);
        let id = sid.to_string();
        // Only a panic inside the build can fail the join; `blocking::run` answers the fixed 500 for it.
        crate::http::blocking::run(move || hub.load_controller(&id)).await
    }

    /// The disk half of [`Hub::controller`]: the path checks, the 404, and the controller build.
    fn load_controller(&self, sid: &str) -> Result<Arc<Controller>, crate::control::RouteError> {
        // Windows treats `\` as a separator too: `%5C..%5C` must not walk out of the sessions root.
        let bad = bad_sid(sid);
        let dir = self.sessions_root().join(sid);
        if bad || !freehand_session::paths::session_json(&dir).is_file() {
            return Err(crate::control::RouteError::api(
                StatusCode::NOT_FOUND,
                "No such session.",
            ));
        }
        let controller = Arc::new(self.make_controller(dir, &self.cwd));
        // Check-then-insert is not enough: two requests for the same new session can both miss `registered()` and
        // create separate controllers, each with its own event log — one caller then watches a log nobody writes.
        // The map's `entry` makes the first registration win and gives every caller that instance.
        let controller = self
            .controllers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(sid.to_string())
            .or_insert(controller)
            .clone();
        // First open in this process: a session whose title is missing (or came from the old build's failed naming
        // call, which left no mark) is named now, without waiting for another turn.
        controller.try_auto_title_on_open();
        Ok(controller)
    }

    /// Build a controller with this hub's injected client factory and `auth.json`. Both the lazy path above and
    /// `Hub::create` go through here, so a test's scripted model is used for a session however it was reached.
    fn make_controller(&self, dir: PathBuf, cwd: &Path) -> Controller {
        // The stored key lives in auth.json, and only the hub knows where that is; the factory closes over it so the
        // client can fall back to it when neither an explicit token nor the environment variable is set, which is
        // upstream's order (`providers._abortable_opener.wrap_create.create`). Without this a `login`-saved key was never read and every
        // request came back 401 "requires an API key".
        let auth = self.auth_json.clone();
        let session_root = dir.clone();
        let client_factory = self.client_factory.clone().unwrap_or_else(|| {
            Arc::new(
                move |cfg: &serde_json::Value,
                      session_id: &str,
                      shared: Option<&Arc<freehand_agent::send_client::SessionShared>>| match shared {
                    // H1: the controller's session handles — the one call trace, the WebSocket state, the Copilot
                    // adapter and the HTTP carrier — are borrowed, never rebuilt per turn.
                    Some(shared) => freehand_agent::send_client::build_client_for_session_shared(
                        cfg,
                        session_id,
                        &session_root,
                        auth.as_deref(),
                        Arc::clone(shared),
                    ),
                    None => freehand_agent::send_client::build_client_for_session(
                        cfg,
                        session_id,
                        &session_root,
                        auth.as_deref(),
                    ),
                },
            )
        });
        let mut controller = match self.auth_json.clone() {
            Some(auth_json) => crate::control::Controller::testing(dir, cwd, client_factory, auth_json),
            None => crate::control::Controller::from_dir_with(dir, cwd, client_factory),
        };
        // The controller reads `models.json` for `efforts`; it must be this hub's home, not the machine's.
        controller.set_home(self.freehand_home());
        // Same for the settings document: `session_titles` there decides whether a turn makes upstream's extra
        // title call, so a test's own `config.json` has to be the one the controller reads.
        controller.set_settings_path(self.settings_path.clone());
        controller.refresh_state();
        controller
    }

    /// The event stream of a session, for `/api/sessions/{sid}/events`.
    pub fn session(&self, sid: &str) -> Option<Arc<Session>> {
        self.controller(sid).ok().map(|controller| controller.session())
    }

    /// A copy of the registry, for the sidebar's `busy` flags.
    pub fn controller_snapshot(&self) -> HashMap<String, Arc<Controller>> {
        self.controllers.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn controller_count(&self) -> usize {
        self.controllers.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// `Hub.remove` (`server.Hub.remove`): take a session out of every list by moving its folder to `trash/`.
    ///
    /// The order is the source's: the controller must not be running a turn (409 `refused`), no other process may
    /// hold its lock (409 plain `error`), the log gets `deleted`, the controller is closed and **evicted from the
    /// registry** — without that a later request would keep answering from the moved folder — and only then is the
    /// folder moved. The in-process terminal check has no counterpart because this build starts no terminal.
    pub fn remove(&self, sid: &str) -> Result<(), crate::control::RouteError> {
        let controller = self.controller(sid)?;
        let _idle = controller.idle_guard()?;
        // A completed text reply can still be writing to the directory about to move (`c._wait_snapshot()`).
        controller.wait_snapshot(true);
        let lock = freehand_session::paths::session_lock(controller.dir());
        if freehand_session::lock::busy(&lock).map_err(io_failure)? {
            return Err(crate::control::RouteError::api(
                StatusCode::CONFLICT,
                "This session is working in another process. Stop it before deleting it.",
            ));
        }
        // `server.Hub.folder`: a live integrated terminal belongs to this session; deleting the folder under it
        // would leave an orphan process holding the old cwd.
        if crate::pty::running_owned(sid) {
            return Err(crate::control::RouteError::api(
                StatusCode::CONFLICT,
                "Close this conversation's integrated terminals before deleting it.",
            ));
        }
        crate::pty::close_owned(sid);
        controller.emit(json!({ "type": "deleted" }));
        controller.close();
        self.controllers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(sid);
        freehand_session::store::trash_under(&self.freehand_home(), controller.dir()).map_err(io_failure)?;
        Ok(())
    }

    /// `server.make_server.close_workbench` `close_workbench`: controllers closed, suggestions stopped, PTYs and HTML previews
    /// closed. The process is ending anyway, but a ConPTY child and a preview listener outlive a dropped object.
    /// One polling thread for every controller (`control.Controller.turn.stopped`): a page open here follows a turn another
    /// Freehand process runs on the same session.
    pub fn start_watch(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let Some(hub) = weak.upgrade() else { return };
            for controller in hub.controller_snapshot().values() {
                controller.watch_once();
            }
        });
    }

    pub fn close_children(&self) {
        for controller in self.controller_snapshot().values() {
            controller.close();
        }
        crate::pty::close_all();
        self.html_previews.close();
    }

    /// `Hub.on_shutdown` for `POST /api/shutdown`: `None` in the normal foreground server.
    pub fn set_on_shutdown(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self.on_shutdown.lock().unwrap_or_else(PoisonError::into_inner) = hook;
    }

    pub fn shutdown_hook(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        self.on_shutdown.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// `Hub.signin` as `settings()` reads it: `None` fields until a sign-in is asked for, exactly like the dict
    /// `server.Hub` starts empty and `471` reads with `.get`.
    pub fn signin_snapshot(&self) -> SignInState {
        self.signin.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Record the state `POST /api/login` hands back, so a later `GET /api/settings` shows the same one.
    pub fn set_signin(&self, state: SignInState) {
        *self.signin.lock().unwrap_or_else(PoisonError::into_inner) = state;
    }

    /// `Hub.busy()` (`server.Hub.idle_for`): any controller running a turn.
    /// `Hub.idle_for` (`daemon.serve`): a page open on any session keeps the background server alive. The SSE
    /// listener count is the server's own record of connected pages.
    pub fn open_pages(&self) -> usize {
        self.controllers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|controller| controller.listeners())
            .sum()
    }

    /// Running integrated terminals keep the background server alive too (`Hub.idle_for` includes them).
    pub fn terminals_running(&self) -> bool {
        crate::pty::running()
    }

    pub fn busy(&self) -> bool {
        self.controllers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .any(|controller| controller.busy())
    }

    /// `Hub.create` (`server.Hub.create`): a folder and its `session.json`, or a worktree of a project's repository
    /// on a new branch.
    ///
    /// The refusals are the source's, in its order: a broken settings file (**409** `refused`, upstream checks
    /// `workbench.config_problem()` there — see the report), a folder nobody trusted yet (**409** `needs_trust` with
    /// `project`), and an invalid or duplicate worktree branch (**400**/**409** from `gitflow.new_worktree`).
    pub fn create(
        &self,
        cwd: Option<PathBuf>,
        worktree: Option<&Value>,
    ) -> Result<Arc<Controller>, crate::control::RouteError> {
        use crate::control as ctl;

        let settings = ctl::read_settings(self.settings_path.as_deref())?;
        if let Some(folder) = cwd.as_deref() {
            if ctl::trust_for(folder, &settings).is_none() {
                return Err(crate::control::RouteError::api_with(
                    StatusCode::CONFLICT,
                    "Do you trust the files in this folder?",
                    "needs_trust",
                    json!({ "project": ctl::project_key(folder) }),
                ));
            }
        }
        // `server.Hub.folder`: a worktree is only acted on when a folder was named too; otherwise the ordinary
        // path runs. `isinstance(worktree, dict)` is the 400 before the branch is read.
        let worktree = worktree.filter(|value| truthy(value));
        if worktree.is_some_and(|value| !value.is_object()) {
            return Err(crate::control::RouteError::api(
                StatusCode::BAD_REQUEST,
                "Invalid worktree.",
            ));
        }
        let created = freehand_session::store::LocalTime::now();
        let sid = created.session_id(&freehand_session::store::random_suffix());
        let mut tree_meta: Option<(String, String)> = None;
        let (workdir, project) = match (cwd, worktree) {
            (Some(folder), Some(tree)) => {
                let branch = tree.get("branch").cloned().unwrap_or(Value::Null);
                let base = tree.get("base").and_then(Value::as_str).unwrap_or_default().to_string();
                let target = freehand_workbench::workbench::flow::new_worktree_under(
                    &self.freehand_home(),
                    &folder,
                    &branch,
                    &base,
                )
                .map_err(action_failure)?;
                let branch = branch.as_str().unwrap_or_default().trim().to_string();
                tree_meta = Some((branch, base));
                (target, Some(folder))
            }
            (Some(folder), None) => (folder.clone(), Some(folder)),
            (None, _) => {
                // `session.create`: outside the session, so trashing the conversation
                // cannot remove files a branch still works on.
                let folder = self.freehand_home().join("workspaces").join(&sid);
                std::fs::create_dir_all(&folder).map_err(io_failure)?;
                (folder, None)
            }
        };
        let dir = self.sessions_root().join(&sid);
        std::fs::create_dir_all(&dir).map_err(io_failure)?;
        let instructions = ctl::trust_for(project.as_deref().unwrap_or(&workdir), &settings) == Some(true);
        let mut body = json!({
            "id": sid,
            "cwd": workdir.to_string_lossy(),
            "project": project.as_ref().map(|path| path.to_string_lossy().into_owned()),
            "created": created.iso8601(),
            "interactive": true,
        });
        if let (Some(tree), Some(project)) = (tree_meta.as_ref(), project.as_ref()) {
            // `session.create`: a worktree keeps the *project* as `project` and names its branch/base.
            body["project"] = json!(project.to_string_lossy());
            body["worktree"] = json!({ "branch": tree.0, "base": tree.1 });
        }
        let config = ctl::new_config(&workdir, &settings, instructions);
        // `session.create`: every session has `prompt.md`; a web one also gets the Display Note. Without this,
        // `Agent::start` falls back to a one-line prompt and the model never sees the harness instructions.
        std::fs::write(dir.join("prompt.md"), freehand_core::prompt::session_prompt(true, true)).map_err(io_failure)?;
        write_json(&freehand_session::paths::session_json(&dir), &body).map_err(io_failure)?;
        write_json(&freehand_session::paths::config_json(&dir), &config).map_err(io_failure)?;
        let controller = Arc::new(self.make_controller(dir, &workdir));
        self.register_controller(&sid, Arc::clone(&controller));
        Ok(controller)
    }
}

/// The `workbench` error envelope inside `Hub::create`: status code, message, and its `code` string.
fn action_failure(error: freehand_workbench::workbench::ActionError) -> crate::control::RouteError {
    crate::control::RouteError::api_with(
        StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        error.message,
        error.code,
        json!({}),
    )
}

fn write_json(path: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    std::fs::write(path, text + "\n")
}

fn io_failure(error: std::io::Error) -> crate::control::RouteError {
    crate::control::RouteError::api_with(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong in Freehand's local service. Try again; if it happens again, Service health in \
         Settings has diagnostics to copy.",
        "error",
        json!({ "detail": error.to_string() }),
    )
}

/// The reply shape of `/api/ping` (`server.Handler.reply`). Field names and order are part of what the desktop shell
/// reads: `build` decides whether the app must be replaced, `busy` whether it may be.
pub fn ping_body(hub: &Hub) -> Value {
    json!({
        "build": hub.build,
        "version": hub.version,
        "busy": hub.busy(),
        "pid": std::process::id(),
    })
}

/// `<exe 同级>/web` unless `web_dir` was injected.
///
/// A `cargo test`/`cargo run` binary lives under `target/...`, where nothing stages the page next to it. The
/// checkout's own `web/` is the same bytes, so it is used when the executable has none: that keeps a plain
/// `cargo test` usable without a copy step, and an installed copy (whose manifest path does not exist on the
/// machine that built it) still reads only `<exe 同级>/web`.
fn default_web_dir() -> PathBuf {
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("web")));
    if let Some(dir) = &beside_exe {
        if dir.is_dir() {
            return dir.clone();
        }
    }
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
    if checkout.is_dir() {
        return checkout;
    }
    beside_exe.unwrap_or_else(|| PathBuf::from("web"))
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

/// A session id that cannot name a folder under the sessions root.
fn bad_sid(sid: &str) -> bool {
    sid.contains(['/', '\\']) || sid == "." || sid == ".." || sid.is_empty()
}

#[cfg(test)]
mod sid_tests {
    use super::bad_sid;

    #[test]
    fn a_separator_or_dot_is_refused_in_either_spelling() {
        let backslash = format!("a{}b", char::from(92));
        for bad in ["", ".", "..", "a/b", backslash.as_str()] {
            assert!(bad_sid(bad), "{bad:?} must be refused");
        }
        for ok in ["20261204-130020-title", "a-b_c.1"] {
            assert!(!bad_sid(ok), "{ok:?} is a normal id");
        }
    }
}

//! Runtime loop (§6.6/§8): recovery, Source polling, due effects, stall watchdog, panel, graceful stop.
//!
//! One tick every 2 s (sources poll on their own intervals inside the tick, the stall watchdog runs on every
//! tick against its threshold, audit events prune once a day). `run` is the daemon; `run_once` is a bounded
//! drive used by tests and `--once`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use crate::assess::{Assessor, ModelAssessor};
use crate::config::{self, RuntimeClock, WebState};
use crate::effects::{self, EffectExecutor};
use crate::engine::Engine;
use crate::engine_admin::WorkerFinish;
use crate::log::Logger;
use crate::panel::{self, PanelHandle};
use crate::runner::{self, WorkerContext, WorkerPid, WorkerTrack};
use crate::sources::{self, SourceEnv};

pub struct RuntimeOptions {
    pub state_dir: PathBuf,
    pub freehand_home: PathBuf,
    pub worker_bin: Option<PathBuf>,
    pub assessor: Option<Arc<dyn Assessor>>,
    pub clock: Option<RuntimeClock>,
    pub yolo: bool,
    pub panel: bool,
}

struct WorkerEntry {
    ticket_id: String,
    track: Arc<WorkerTrack>,
    pid: Arc<WorkerPid>,
    task: tokio::task::JoinHandle<()>,
    stall_warned: bool,
    stalled_killed: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TickReport {
    pub polled_sources: usize,
    pub received: usize,
    pub effects: usize,
    pub launched: usize,
    pub replies_sent: usize,
    pub running_workers: usize,
}

pub struct Runtime {
    pub engine: Arc<Engine>,
    pub env: SourceEnv,
    pub assessor: Arc<dyn Assessor>,
    pub logger: Arc<Logger>,
    pub clock: RuntimeClock,
    pub options: RuntimeOptions,
    workers: Mutex<HashMap<String, WorkerEntry>>,
    last_polls: Mutex<HashMap<String, f64>>,
    last_cleanup: Mutex<f64>,
    panel: Mutex<Option<PanelHandle>>,
    /// Last gate problem written to `health`, so the row is only rewritten when it changes (review S-1).
    gate_problem: Mutex<Option<String>>,
}

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

impl Runtime {
    pub fn new(options: RuntimeOptions) -> Result<Arc<Runtime>, String> {
        std::fs::create_dir_all(&options.state_dir)
            .map_err(|error| format!("cannot create {}: {error}", options.state_dir.display()))?;
        // Owner-only from the first moment, whether or not the panel (which used to be the only path that
        // narrowed it) is enabled: the state directory holds Ticket text, reports and the database (S-2).
        config::restrict_once(&options.state_dir, true);
        let clock: RuntimeClock = options.clock.clone().unwrap_or_else(|| Arc::new(unix_now));
        let now = (clock)();
        let cfg = config::load_config(&options.state_dir)?;
        let engine = Engine::open(&options.state_dir, cfg.clone(), now)?;
        let env = SourceEnv::new(
            Arc::clone(&engine),
            options.state_dir.clone(),
            options.freehand_home.clone(),
            cfg.clone(),
        );
        let assessor: Arc<dyn Assessor> = options
            .assessor
            .clone()
            .unwrap_or_else(|| Arc::new(ModelAssessor::from_config(&cfg, &options.freehand_home)));
        let logger = Arc::new(Logger::open(&config::log_path(&options.state_dir)));
        Ok(Arc::new(Runtime {
            engine,
            env,
            assessor,
            logger,
            clock,
            options,
            workers: Mutex::new(HashMap::new()),
            last_polls: Mutex::new(HashMap::new()),
            last_cleanup: Mutex::new(f64::NEG_INFINITY),
            panel: Mutex::new(None),
            gate_problem: Mutex::new(None),
        }))
    }

    pub fn now(&self) -> f64 {
        (self.clock)()
    }
}

impl EffectExecutor for Runtime {
    fn spawn_assignment(&self, assignment_id: &str, ticket_id: &str) -> bool {
        let mut workers = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        workers.retain(|_, entry| !entry.task.is_finished());
        if workers.contains_key(assignment_id) {
            return true;
        }
        let now = self.now();
        let track = Arc::new(WorkerTrack::new(now));
        let pid = WorkerPid::new();
        let ctx = Arc::new(WorkerContext {
            engine: Arc::clone(&self.engine),
            state_dir: self.options.state_dir.clone(),
            freehand_home: self.options.freehand_home.clone(),
            worker_bin: self.options.worker_bin.clone(),
            logger: Arc::clone(&self.logger),
            clock: Arc::clone(&self.clock),
            yolo: self.options.yolo,
        });
        let aid = assignment_id.to_string();
        let track_task = Arc::clone(&track);
        let pid_task = Arc::clone(&pid);
        let task = tokio::spawn(async move {
            runner::run_worker(ctx, aid, track_task, pid_task).await;
        });
        workers.insert(
            assignment_id.to_string(),
            WorkerEntry {
                ticket_id: ticket_id.to_string(),
                track,
                pid,
                task,
                stall_warned: false,
                stalled_killed: false,
            },
        );
        true
    }

    fn busy_workers(&self) -> usize {
        self.worker_count()
    }
}

impl Runtime {
    /// Re-read `superagent.json`; a changed revision replaces the in-memory config and applies a Policy change
    /// (policy-changed Inputs for affected open Tickets, §5.1).
    fn reload_config(&self, now: f64) {
        match config::load_config(&self.options.state_dir) {
            Ok(cfg) => {
                if cfg.revision() != self.engine.config().revision() {
                    self.env.set_cfg(cfg.clone());
                    match self.engine.set_config(cfg, now) {
                        Ok(()) => self.logger.info("superagent.json reloaded"),
                        Err(error) => self.logger.error(&format!("config reload failed: {error}")),
                    }
                }
            }
            Err(error) => self.logger.error(&format!("superagent.json unreadable: {error}")),
        }
    }

    /// Re-check the Worker home's approval gate on every tick: the daemon must not keep running quietly while
    /// `extras.json` has been deleted, disabled or switched to `yolo` behind it (review S-1). The state is
    /// written to `health` only when it changes, so the database is not rewritten every two seconds.
    fn check_gate(&self, now: f64) {
        let cfg = self.engine.config();
        if cfg.executor.approval == "yolo" || self.options.yolo {
            self.set_gate_state(None, "ok", "", now);
            return;
        }
        match crate::doctor::gate_info(&self.options.freehand_home).problem {
            Some(problem) => self.set_gate_state(Some(problem.clone()), "error", &problem, now),
            None => self.set_gate_state(None, "ok", "", now),
        }
    }

    fn set_gate_state(&self, problem: Option<String>, state: &str, detail: &str, now: f64) {
        let mut last = self.gate_problem.lock().unwrap_or_else(|e| e.into_inner());
        if *last == problem {
            return;
        }
        *last = problem;
        drop(last);
        self.engine.set_health("gate", state, detail, now);
        if state == "error" {
            self.logger.warn(&format!("approval gate: {detail}"));
        }
    }

    /// Poll enabled Sources that are due (localfile each tick, github every `pollSeconds`, minimum 15 s).
    async fn poll_sources(&self, now: f64) -> (usize, usize) {
        let cfg = self.engine.config();
        let jobs = [
            ("localfile", cfg.sources.localfile.enabled, 1.0),
            (
                "github",
                cfg.sources.github.enabled,
                cfg.sources.github.poll_seconds.max(15) as f64,
            ),
        ];
        let mut polled = 0usize;
        let mut received = 0usize;
        for (id, enabled, interval) in jobs {
            if !enabled {
                continue;
            }
            let due = {
                let mut polls = self.last_polls.lock().unwrap_or_else(|e| e.into_inner());
                match polls.get(id).copied() {
                    Some(last) if now - last < interval => false,
                    _ => {
                        polls.insert(id.to_string(), now);
                        true
                    }
                }
            };
            if !due {
                continue;
            }
            let env = self.env.clone();
            let id_owned = id.to_string();
            match tokio::task::spawn_blocking(move || sources::poll_once(&env, &id_owned, now)).await {
                Ok(report) => {
                    polled += 1;
                    received += report.received;
                    self.logger
                        .info(&format!("source {id}: received={} {}", report.received, report.detail));
                }
                Err(error) => self.logger.error(&format!("source {id} poll task failed: {error}")),
            }
        }
        (polled, received)
    }

    /// Every 2 s (or on demand): config reload, Source polls, due effects, stall watchdog, worker pruning.
    pub async fn tick(self: &Arc<Self>) -> TickReport {
        let now = self.now();
        self.reload_config(now);
        self.check_gate(now);
        let mut report = TickReport::default();
        if self.engine.is_paused() {
            self.stall_watchdog(now);
            self.prune_workers();
            report.running_workers = self.worker_count();
            return report;
        }
        let (polled, received) = self.poll_sources(now).await;
        report.polled_sources = polled;
        report.received = received;
        let exec: Arc<dyn EffectExecutor> = self.clone();
        let effects = effects::process_due(&self.engine, &self.assessor, &self.env, &exec, now).await;
        report.effects = effects.processed;
        report.launched = effects.launched;
        report.replies_sent = effects.replies_sent;
        self.stall_watchdog(now);
        self.prune_workers();
        let cleanup_due = {
            let last = *self.last_cleanup.lock().unwrap_or_else(|e| e.into_inner());
            now - last > 86400.0
        };
        if cleanup_due {
            *self.last_cleanup.lock().unwrap_or_else(|e| e.into_inner()) = now;
            let removed = self.engine.prune_events(now, 30.0);
            if removed > 0 {
                self.logger
                    .info(&format!("pruned {removed} audit event(s) older than 30 days"));
            }
        }
        report.running_workers = self.worker_count();
        report
    }
}

impl Runtime {
    /// Stall watchdog (§6.5): warn once after `stallSeconds` without an NDJSON event, stop the worker after
    /// `2 * stallSeconds` when `autoKillStalled` is on. A Worker that keeps emitting events is never touched.
    fn stall_watchdog(&self, now: f64) {
        let cfg = self.engine.config();
        let stall = cfg.executor.stall_seconds.max(1) as f64;
        let auto_kill = cfg.executor.auto_kill_stalled;
        let mut workers = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        for (assignment_id, entry) in workers.iter_mut() {
            if entry.task.is_finished() {
                continue;
            }
            let (_started, last_event, events) = entry.track.snapshot();
            let silent = now - last_event;
            if silent <= stall {
                continue;
            }
            if !entry.stall_warned {
                entry.stall_warned = true;
                self.engine.set_health(
                    "executor",
                    "warn",
                    &format!(
                        "assignment {assignment_id} may be stalled ({silent:.0}s without an event, events={events})"
                    ),
                    now,
                );
                self.engine.event(
                    now,
                    "assignment.stalled",
                    Some(&entry.ticket_id),
                    &json!({"assignment": assignment_id, "silent_s": silent, "events": events}),
                );
            }
            if auto_kill && silent > 2.0 * stall && !entry.stalled_killed {
                entry.stalled_killed = true;
                let pid = entry.pid.load().0;
                // The Worker may have exited and had its pid reused while the watcher still saw it: the kill
                // is issued only when the process identity still matches (review R1/S-3).
                if !entry.pid.kill() {
                    self.logger
                        .warn(&format!("stall watchdog skipped a stale pid {pid} for {assignment_id}"));
                }
                let finish = WorkerFinish {
                    success: false,
                    sidecar: None,
                    block: None,
                    detail: format!("no progress for {silent:.0}s (stall watchdog stopped the worker)"),
                    end_reason: "stalled",
                };
                if let Err(error) = self.engine.finish_assignment(assignment_id, finish, now) {
                    self.logger
                        .error(&format!("stall watchdog could not finish {assignment_id}: {error}"));
                }
                self.engine.set_health(
                    "executor",
                    "error",
                    &format!("assignment {assignment_id} stalled and was stopped after {silent:.0}s without progress"),
                    now,
                );
                self.logger.warn(&format!(
                    "stall watchdog stopped assignment {assignment_id} (pid {pid})"
                ));
            }
        }
    }

    fn prune_workers(&self) {
        let mut workers = self.workers.lock().unwrap_or_else(|e| e.into_inner());
        workers.retain(|_, entry| !entry.task.is_finished());
    }

    pub fn worker_count(&self) -> usize {
        self.workers.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Whether anything is due immediately (a running Worker or an effect whose `due_at` has passed).
    pub fn has_due_work(&self, now: f64) -> bool {
        self.worker_count() > 0 || !self.engine.due_effects(now + 0.05).is_empty()
    }

    /// Start the loopback panel (if enabled) and publish `web.json` with its one-time URL.
    pub async fn start_panel(self: &Arc<Self>) -> Result<Option<String>, String> {
        if !self.options.panel {
            return Ok(None);
        }
        let cfg = self.engine.config();
        if !cfg.panel.enabled {
            return Ok(None);
        }
        let handle = panel::start(Arc::clone(&self.engine), cfg.panel.port).await?;
        let now = self.now();
        let pid = std::process::id();
        // `stop-daemon`/`restart` kill the pid they find here, so it carries the same identity `recover`
        // records for a Worker: a recycled pid is skipped instead of killed (review S-3).
        let identity = crate::process_id::capture(pid);
        let state = WebState {
            url: handle.url.clone(),
            token: handle.token.clone(),
            pid,
            pid_started: identity
                .as_ref()
                .map(|identity| identity.created.clone())
                .unwrap_or_default(),
            pid_image: identity
                .as_ref()
                .map(|identity| identity.image.clone())
                .unwrap_or_default(),
            build: config::build_label(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            started: now,
        };
        config::write_web_state(&self.options.state_dir, &state)?;
        let port = handle.port;
        *self.panel.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        self.logger.info(&format!("panel listening on 127.0.0.1:{port}"));
        Ok(config::read_web_state(&self.options.state_dir).map(|state| state.url))
    }

    /// Graceful stop (§6.5): stop launching, wait up to `graceSeconds` for running Workers, then stop the
    /// remaining trees. Assignments left running in the database are recovered on the next start.
    pub async fn stop_daemon(self: &Arc<Self>) {
        let cfg = self.engine.config();
        let grace = Duration::from_secs(cfg.executor.grace_seconds.min(300));
        if let Some(handle) = self.panel.lock().unwrap_or_else(|e| e.into_inner()).take() {
            handle.task.abort();
        }
        let _ = std::fs::remove_file(config::web_json_path(&self.options.state_dir));
        let deadline = tokio::time::Instant::now() + grace;
        loop {
            self.prune_workers();
            if self.worker_count() == 0 || tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let remaining: Vec<(String, Arc<WorkerPid>)> = {
            let workers = self.workers.lock().unwrap_or_else(|e| e.into_inner());
            workers
                .iter()
                .map(|(id, entry)| (id.clone(), Arc::clone(&entry.pid)))
                .collect()
        };
        for (id, slot) in remaining {
            let pid = slot.load().0;
            if pid == 0 {
                continue;
            }
            if slot.kill() {
                self.logger
                    .warn(&format!("grace elapsed; stopped worker pid {pid} for {id}"));
            } else {
                self.logger.warn(&format!(
                    "grace elapsed; skipped pid {pid} for {id}: it is no longer the Worker this daemon started"
                ));
            }
        }
        self.logger.info("graceful stop complete");
    }
}

impl Runtime {
    /// The daemon (`superagent run`): recover interrupted Assignments, start the panel, tick until interrupted.
    pub async fn run(self: &Arc<Self>) -> Result<(), String> {
        let now = self.now();
        let recovered = self.engine.recover(now)?;
        if recovered > 0 {
            self.logger
                .warn(&format!("recovered {recovered} interrupted assignment(s)"));
        }
        self.start_panel().await?;
        self.logger.info(&format!(
            "superagent runtime started (state={}, freehandHome={})",
            self.options.state_dir.display(),
            self.options.freehand_home.display()
        ));
        loop {
            tokio::select! {
                result = tokio::signal::ctrl_c() => {
                    if result.is_ok() {
                        self.logger.info("interrupt received; stopping");
                    }
                    break;
                }
                _ = tokio::time::sleep(Duration::from_secs(2)) => {
                    self.tick().await;
                }
            }
        }
        self.stop_daemon().await;
        Ok(())
    }

    /// Bounded drive for `--once` and tests: recover, then tick until no Worker runs and no effect is due.
    pub async fn run_once(self: &Arc<Self>) -> Result<usize, String> {
        let now = self.now();
        let recovered = self.engine.recover(now)?;
        if recovered > 0 {
            self.logger
                .warn(&format!("recovered {recovered} interrupted assignment(s)"));
        }
        self.last_polls.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let mut ticks = 0usize;
        while ticks < 5000 {
            self.tick().await;
            ticks += 1;
            let now = self.now();
            if self.worker_count() == 0 && !self.has_due_work(now) {
                break;
            }
            let wait = if self.worker_count() > 0 { 25 } else { 10 };
            tokio::time::sleep(Duration::from_millis(wait)).await;
        }
        self.stop_daemon().await;
        Ok(ticks)
    }
}

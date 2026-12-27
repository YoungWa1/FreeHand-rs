//! Polling Sources (§4): `localfile` (offline / local queue) and `github` (`gh` CLI, isolated `GH_CONFIG_DIR`).
//!
//! Sources only produce Triggers and deliver replies; they read/write their own `sources.state` row and never
//! touch Tickets or Policy (Engine's single-writer rule). Each Source instance owns its read position through
//! [`SourceCtx`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::config::{self, SuperAgentConfig};
use crate::engine::{Engine, ReceiveOutcome};
use crate::model::{ThreadRow, Trigger};

pub mod github;
mod github_util;
pub mod localfile;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    Sent,
    /// The remote object no longer exists (404 / deleted Thread): the reply is dropped, not retried.
    Gone(String),
    Retry(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PollErrorKind {
    RateLimited { until: f64 },
    NotFound,
    Other,
}

#[derive(Debug, Clone)]
pub struct PollError {
    pub message: String,
    pub kind: PollErrorKind,
}

impl PollError {
    pub fn other(message: impl Into<String>) -> PollError {
        PollError {
            message: message.into(),
            kind: PollErrorKind::Other,
        }
    }
    pub fn not_found(message: impl Into<String>) -> PollError {
        PollError {
            message: message.into(),
            kind: PollErrorKind::NotFound,
        }
    }
    pub fn rate_limited(message: impl Into<String>, until: f64) -> PollError {
        PollError {
            message: message.into(),
            kind: PollErrorKind::RateLimited { until },
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PollReport {
    pub received: usize,
    pub detail: String,
}

/// Shared environment a Source needs (state directory, config, isolated `gh` config).
#[derive(Clone)]
pub struct SourceEnv {
    pub engine: Arc<Engine>,
    pub state_dir: PathBuf,
    pub freehand_home: PathBuf,
    cfg: Arc<std::sync::Mutex<SuperAgentConfig>>,
}

impl SourceEnv {
    pub fn new(engine: Arc<Engine>, state_dir: PathBuf, freehand_home: PathBuf, cfg: SuperAgentConfig) -> SourceEnv {
        SourceEnv {
            engine,
            state_dir,
            freehand_home,
            cfg: Arc::new(std::sync::Mutex::new(cfg)),
        }
    }
    pub fn cfg(&self) -> SuperAgentConfig {
        self.cfg.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn set_cfg(&self, cfg: SuperAgentConfig) {
        *self.cfg.lock().unwrap_or_else(|e| e.into_inner()) = cfg;
    }
    pub fn gh_config_dir(&self) -> PathBuf {
        config::gh_config_dir(&self.state_dir)
    }
}

/// The only channel a Source has into the Engine and its own state: receive triggers, read subscriptions,
/// persist state, write its health entry.
pub struct SourceCtx<'a> {
    pub env: &'a SourceEnv,
    pub source_id: &'a str,
    pub state: Value,
    pub now: f64,
    pub received: usize,
}

impl<'a> SourceCtx<'a> {
    pub fn new(env: &'a SourceEnv, source_id: &'a str, now: f64) -> SourceCtx<'a> {
        SourceCtx {
            env,
            source_id,
            state: env.engine.source_state(source_id),
            now,
            received: 0,
        }
    }
    pub fn receive(&mut self, trigger: Trigger) -> ReceiveOutcome {
        let outcome = self.env.engine.receive_trigger(trigger, self.now);
        if outcome != ReceiveOutcome::Duplicate {
            self.received += 1;
        }
        outcome
    }
    pub fn persist_state(&self) {
        self.env.engine.set_source_state(self.source_id, &self.state, self.now);
    }
    pub fn set_health(&self, name: &str, state: &str, detail: &str) {
        self.env.engine.set_health(name, state, detail, self.now);
    }
    pub fn subscribed_threads(&self) -> Vec<String> {
        let cfg = self.env.cfg();
        self.env
            .engine
            .subscribed_thread_keys_within(cfg.sources.github.follow_days as f64, self.now)
            .into_iter()
            .filter(|(_, source_id)| source_id == self.source_id)
            .map(|(thread_key, _)| thread_key)
            .collect()
    }
}

/// The Source extension point (prototype 007 §Sources), converged to synchronous polling (§4.1).
pub trait Source: Send {
    fn kind(&self) -> &'static str;
    fn validate(&self, config: &Value) -> Result<(), Vec<String>>;
    fn poll(&mut self, cx: &mut SourceCtx<'_>) -> Result<PollReport, PollError>;
    fn send(&mut self, cx: &SendCtx<'_>, channel: &str, text: &str) -> SendOutcome;
    fn thread_context(&self, thread: &ThreadRow) -> Option<String>;
}

/// Send-side context (no mutable Source state is needed for sending a reply).
pub struct SendCtx<'a> {
    pub env: &'a SourceEnv,
    pub now: f64,
}

/// Create the Source instance for a source row id (`localfile` / `github`).
pub fn build(env: &SourceEnv, source_id: &str) -> Option<Box<dyn Source>> {
    match source_id {
        "localfile" => Some(Box::new(localfile::LocalFileSource::new(env))),
        "github" => Some(Box::new(github::GithubSource::new(env))),
        _ => None,
    }
}

/// One poll pass for a Source row: validates config, runs `poll`, persists `sources.state` and records the
/// per-Source health entry (`github`/`localfile` runtime health, separate from config checks).
pub fn poll_once(env: &SourceEnv, source_id: &str, now: f64) -> PollReport {
    let Some(mut source) = build(env, source_id) else {
        return PollReport {
            received: 0,
            detail: format!("unknown source {source_id}"),
        };
    };
    let config = match source_id {
        "github" => serde_json::to_value(&env.cfg().sources.github).unwrap_or(Value::Null),
        _ => serde_json::to_value(&env.cfg().sources.localfile).unwrap_or(Value::Null),
    };
    if let Err(problems) = source.validate(&config) {
        let detail = problems.join("; ");
        env.engine.set_source_error(source_id, Some(&detail), now);
        env.engine.set_health("runtime", "error", &detail, now);
        return PollReport { received: 0, detail };
    }
    let mut cx = SourceCtx::new(env, source_id, now);
    let result = source.poll(&mut cx);
    cx.persist_state();
    match result {
        Ok(report) => {
            env.engine.set_source_error(source_id, None, now);
            PollReport {
                received: report.received,
                detail: report.detail,
            }
        }
        Err(error) => {
            env.engine.set_source_error(source_id, Some(&error.message), now);
            let state = match &error.kind {
                PollErrorKind::RateLimited { .. } => "warn",
                PollErrorKind::NotFound => "warn",
                PollErrorKind::Other => "error",
            };
            env.engine.set_health(source_id, state, &error.message, now);
            PollReport {
                received: cx.received,
                detail: error.message,
            }
        }
    }
}

/// Send one outbox text through the owning Source.
pub fn send(env: &SourceEnv, source_id: &str, channel: &str, text: &str, now: f64) -> SendOutcome {
    let Some(mut source) = build(env, source_id) else {
        return SendOutcome::Gone(format!("unknown source {source_id}"));
    };
    source.send(&SendCtx { env, now }, channel, text)
}

/// Read-only Thread context for assessment and the panel: the tail of a local outbox document, or the
/// GitHub Thread's title and URL. Never performs network I/O.
pub fn thread_context_text(state_dir: &Path, outbox: &str, thread: &ThreadRow) -> Option<String> {
    let text = if thread.source_id.starts_with("localfile") {
        let raw = thread.key.strip_prefix("localfile:").unwrap_or(&thread.key);
        let name: String = raw
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let trimmed = name.trim_matches('_').to_string();
        let name = if trimmed.is_empty() {
            "thread".to_string()
        } else {
            trimmed
        };
        let path = config::spool_dir(state_dir, outbox, "outbox").join(format!("{name}.md"));
        // Only the last 1200 characters are used: read the tail instead of the whole (append-only) file
        // (review R6).
        let body = localfile::outbox_tail(&path)?;
        body.chars()
            .rev()
            .take(1200)
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>()
    } else {
        format!("{} {}", thread.title, thread.url)
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// A synthetic local reply target (`localfile:<thread>`) helper shared with tests.
pub fn local_thread_key(thread: &str) -> String {
    format!("localfile:{thread}")
}

/// Source-native trigger id helper for local files (stable across re-delivery).
pub fn local_trigger_id(file_stem: &str) -> String {
    format!("localfile:{file_stem}")
}

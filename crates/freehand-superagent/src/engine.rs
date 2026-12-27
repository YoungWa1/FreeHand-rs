//! The single state writer: Trigger intake, Gate/Eval dispatch, Ticket/Assignment/Report transitions (§3.1/§5/§6).
//!
//! Every multi-row change runs in one `BEGIN IMMEDIATE` transaction on the single SQLite connection; the whole
//! Engine sits behind one `Mutex<Store>` so the runtime (effect runner, sources) and the panel serialize on it.
//! Sources never write Tickets or Policy; they call [`Engine::receive_trigger`] and their own `sources.state`.
//!
//! Layout: this file owns the `Engine` handle and the Policy/configuration lifecycle; `engine/intake.rs` holds
//! Trigger intake (Gate routing, follow-up, launch scheduling), `engine/eval.rs` the Gate/Eval dispatch and the
//! assessor/handback entry points, and `engine_admin.rs` the Assignment/Ticket administration half. All three are
//! `impl Engine` blocks, so no call path changed when the file was split (IT-13).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::json;

use crate::config::{self, SuperAgentConfig};
use crate::model::*;
use crate::policy;
use crate::store::Store;

mod eval;
mod intake;

pub(crate) use intake::{schedule_launch_if_idle, waits_for_person_now};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiveOutcome {
    Stored,
    Duplicate,
    Filtered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EvalDispatch {
    Filtered,
    Accepted,
    Pending,
}

pub struct Engine {
    pub state_dir: PathBuf,
    pub(crate) store: Mutex<Store>,
    config: Mutex<SuperAgentConfig>,
}

impl Engine {
    /// Open the database, make the Source rows and bring the Policy version up to date with `cfg`.
    pub fn open(state_dir: &Path, cfg: SuperAgentConfig, now: f64) -> Result<Arc<Engine>, String> {
        let store = Store::open(&config::db_path(state_dir))?;
        let engine = Arc::new(Engine {
            state_dir: state_dir.to_path_buf(),
            store: Mutex::new(store),
            config: Mutex::new(cfg),
        });
        engine.register_sources(now);
        engine.sync_policy(now)?;
        Ok(engine)
    }

    /// Test-only access to the single store, so white-box tests can seed running Assignments and reports.
    #[cfg(test)]
    pub(crate) fn raw_store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    pub fn config(&self) -> SuperAgentConfig {
        self.config.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn policy_version(&self) -> String {
        self.config.lock().unwrap_or_else(|e| e.into_inner()).policy_version()
    }

    pub fn work_dir_for(&self, short: &str) -> PathBuf {
        config::work_root(&self.state_dir, &self.config()).join(short)
    }

    pub fn report_file(&self, short: &str, assignment_id: &str) -> PathBuf {
        config::reports_dir(&self.state_dir)
            .join(short)
            .join(format!("{assignment_id}.json"))
    }

    /// Upsert the `sources` rows from configuration (connection config lives outside the Policy version).
    pub fn register_sources(&self, now: f64) {
        let cfg = self.config();
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(value) = serde_json::to_value(&cfg.sources.github) {
            store.upsert_source("github", "github", cfg.sources.github.enabled, &value, now);
        }
        if let Ok(value) = serde_json::to_value(&cfg.sources.localfile) {
            store.upsert_source("localfile", "localfile", cfg.sources.localfile.enabled, &value, now);
        }
    }

    /// Replace configuration (panel `PUT settings`) and apply a Policy change if the version moved.
    pub fn set_config(&self, cfg: SuperAgentConfig, now: f64) -> Result<(), String> {
        *self.config.lock().unwrap_or_else(|e| e.into_inner()) = cfg;
        self.register_sources(now);
        self.sync_policy(now)
    }

    /// Record the current Policy version; when it differs from the stored one, snapshot it, event it and send
    /// `policy_changed` Inputs to open Tickets whose Mandate was issued under an older version (§5.1, §5.4).
    pub fn sync_policy(&self, now: f64) -> Result<(), String> {
        let cfg = self.config();
        let version = cfg.policy_version();
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let previous = store.get_meta("policy_version");
        if previous.as_deref() == Some(version.as_str()) {
            return Ok(());
        }
        store.begin_immediate()?;
        let snapshot = policy::policy_snapshot(&cfg.policy, cfg.eval.accept_mode);
        store.insert_policy_version(&version, &snapshot, now);
        store.set_meta("policy_version", &version);
        if let Some(old) = previous {
            store.append_event(now, "policy.changed", None, &json!({"from": old, "to": version}));
            let tickets = store.list_tickets(Some(TicketState::Open));
            for mut ticket in tickets {
                if ticket.mandate.policy_version == version {
                    continue;
                }
                ticket.mandate.policy_version = version.clone();
                store.save_ticket(&ticket);
                let input = Input {
                    id: new_id("in"),
                    ticket_id: ticket.id.clone(),
                    assignment_id: None,
                    kind: "policy_changed".into(),
                    body: format!(
                        "Policy 已更新（{} → {}）。已授予的 Mandate 不撤销；请按新规则复核当前工作范围后继续。",
                        old, version
                    ),
                    trigger_id: None,
                    human: false,
                    created_at: now,
                    delivered_at: None,
                    read_at: None,
                    held: false,
                };
                store.insert_input(&input);
                if waits_for_person_now(&store, &ticket.id) {
                    store.hold_input(&input.id);
                } else {
                    schedule_launch_if_idle(&store, &cfg, &ticket.id, now, 0.0);
                }
            }
        }
        if let Err(error) = store.commit() {
            store.rollback();
            return Err(error);
        }
        Ok(())
    }
}

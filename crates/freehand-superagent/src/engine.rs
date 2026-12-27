//! The single state writer: Trigger intake, Gate/Eval dispatch, Ticket/Assignment/Report transitions (§3.1/§5/§6).
//!
//! Every multi-row change runs in one `BEGIN IMMEDIATE` transaction on the single SQLite connection; the whole
//! Engine sits behind one `Mutex<Store>` so the runtime (effect runner, sources) and the panel serialize on it.
//! Sources never write Tickets or Policy; they call [`Engine::receive_trigger`] and their own `sources.state`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::config::{self, SuperAgentConfig};
use crate::model::*;
use crate::policy::{self, GateInput, GateResult, RevalidateInput};
use crate::store::Store;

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

/// Upsert a threads row for every Thread the Trigger touches (prototype 003 Threads), keeping the first
/// creation time, the last activity time and the latest Trigger pointer in meta.
pub(crate) fn record_threads(store: &Store, trigger: &Trigger, now: f64) {
    for key in &trigger.thread_keys {
        let existing = store.get_thread(key);
        let text = |name: &str| trigger.raw.get(name).and_then(Value::as_str).unwrap_or("").to_string();
        let (repo, number) = split_thread_key(key);
        let kind = {
            let hint = text("thread_kind");
            if !hint.is_empty() {
                hint
            } else if key.starts_with("github:") {
                "github".to_string()
            } else {
                "localfile".to_string()
            }
        };
        let mut meta = existing
            .as_ref()
            .map(|row| row.meta.clone())
            .unwrap_or_else(|| json!({}));
        if let Some(map) = meta.as_object_mut() {
            map.insert("lastTrigger".into(), json!(trigger.id));
            map.insert("lastKind".into(), json!(trigger.kind));
            map.insert("lastAt".into(), json!(trigger.received_at));
        }
        let thread = ThreadRow {
            key: key.clone(),
            source_id: trigger.source_id.clone(),
            kind,
            repo,
            number,
            title: text("title"),
            url: text("url"),
            meta,
            created_at: existing.as_ref().map(|row| row.created_at).unwrap_or(now),
            updated_at: now,
            last_at: trigger.received_at,
        };
        store.upsert_thread(&thread);
    }
}

/// Whether the Ticket currently waits for a person: its latest Assignment reported blocked or failed and no
/// person Trigger arrived after that report (prototype core/model.ts waitsForPerson).
pub(crate) fn waits_for_person_now(store: &Store, ticket_id: &str) -> bool {
    waits_for_person(
        store.latest_assignment_report(ticket_id),
        store.latest_human_trigger_at(ticket_id),
    )
}

/// Create a pending Assignment plus its `launch` effect when the Ticket is open and idle. Called inside a
/// transaction. Held Inputs are already excluded from `pending_inputs`, so a blocked/failed Ticket whose only
/// new Inputs are automated stays idle until a person's message arrives and releases them (prototype 003).
pub(crate) fn schedule_launch_if_idle(
    store: &Store,
    _cfg: &SuperAgentConfig,
    ticket_id: &str,
    now: f64,
    delay: f64,
) -> Option<Assignment> {
    if store.running_assignment(ticket_id).is_some() {
        return None;
    }
    if let Some(pending) = store.pending_assignment(ticket_id) {
        return Some(pending);
    }
    let mut ticket = store.get_ticket(ticket_id)?;
    if ticket.state != TicketState::Open {
        return None;
    }
    if store.pending_inputs(ticket_id).is_empty() {
        return None;
    }
    // A new Assignment supersedes any earlier failed delivery (prototype Tickets.newAssignment).
    if ticket.delivery.take().is_some() {
        store.save_ticket(&ticket);
    }
    let assignment = Assignment {
        id: new_id("as"),
        ticket_id: ticket_id.to_string(),
        status: AssignmentStatus::Pending,
        pid: None,
        pid_started: None,
        pid_image: None,
        started_at: None,
        ended_at: None,
        end_reason: None,
        delivered_at: None,
    };
    store.insert_assignment(&assignment);
    let due = now + delay.max(0.0);
    store.enqueue_effect(
        "launch",
        &format!("launch:{}", assignment.id),
        &json!({"ticket_id": ticket_id, "assignment_id": assignment.id}),
        due,
    );
    store.append_event(
        now,
        "assignment.queued",
        Some(ticket_id),
        &json!({"assignment": assignment.id}),
    );
    Some(assignment)
}

fn add_input(
    store: &Store,
    ticket_id: &str,
    kind: &str,
    body: &str,
    trigger_id: Option<&str>,
    human: bool,
    now: f64,
) -> Input {
    let input = Input {
        id: new_id("in"),
        ticket_id: ticket_id.to_string(),
        assignment_id: None,
        kind: kind.to_string(),
        body: body.to_string(),
        trigger_id: trigger_id.map(str::to_string),
        human,
        created_at: now,
        delivered_at: None,
        read_at: None,
        held: false,
    };
    store.insert_input(&input);
    input
}

impl Engine {
    pub(crate) fn source_kind(trigger: &Trigger) -> &'static str {
        if trigger.source_id.starts_with("github") {
            "github"
        } else {
            "localfile"
        }
    }

    pub(crate) fn gate_for(&self, cfg: &SuperAgentConfig, trigger: &Trigger, has_ticket_on_thread: bool) -> GateResult {
        let scope = trigger.scope();
        policy::gate(&GateInput {
            source_kind: Self::source_kind(trigger),
            actor: &trigger.actor,
            actor_kind: &trigger.actor_kind,
            addressed: trigger.addressed,
            scope: &scope,
            has_ticket_on_thread,
            accept_mode: cfg.eval.accept_mode,
            policy: &cfg.policy,
        })
    }

    /// Idempotent intake: insert the Trigger, then follow-up / resume / Gate+Eval (always one transaction).
    pub fn receive_trigger(&self, trigger: Trigger, now: f64) -> ReceiveOutcome {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        if store.begin_immediate().is_err() {
            return ReceiveOutcome::Filtered;
        }
        if !store.insert_trigger_if_new(&trigger) {
            let _ = store.commit();
            return ReceiveOutcome::Duplicate;
        }
        record_threads(&store, &trigger, now);
        let cfg = self.config();
        let stored = self.route_inserted(&store, &cfg, &trigger, now);
        if store.commit().is_err() {
            store.rollback();
            return ReceiveOutcome::Filtered;
        }
        store.append_event(now, "trigger.received", None, &json!({"trigger": trigger.id, "source": trigger.source_id, "disposition": if stored { "stored" } else { "filtered" }}));
        if stored {
            ReceiveOutcome::Stored
        } else {
            ReceiveOutcome::Filtered
        }
    }

    fn route_inserted(&self, store: &Store, cfg: &SuperAgentConfig, trigger: &Trigger, now: f64) -> bool {
        let target = trigger
            .thread_keys
            .iter()
            .find_map(|key| store.subscribed_ticket_on_thread(key));
        if trigger.is_human() {
            if let Some(mut ticket) = target {
                if ticket.state == TicketState::Open {
                    return self.followup_open(store, cfg, &mut ticket, trigger, now);
                }
                if ticket.ended_by.as_deref() != Some("person") {
                    let current = self.gate_for(cfg, trigger, true);
                    let source_enabled = store
                        .get_source(&trigger.source_id)
                        .map(|row| row.enabled)
                        .unwrap_or(false);
                    let check = RevalidateInput {
                        mandate: &ticket.mandate,
                        source_enabled,
                        policy: &cfg.policy,
                        accept_mode: cfg.eval.accept_mode,
                        current: &current,
                        actor_kind: &trigger.actor_kind,
                    };
                    if policy::revalidate(&check).is_ok() {
                        ticket.state = TicketState::Open;
                        ticket.ended_at = None;
                        ticket.ended_by = None;
                        ticket.outcome = None;
                        store.save_ticket(&ticket);
                        store.release_held_inputs(&ticket.id);
                        add_input(
                            store,
                            &ticket.id,
                            "trigger",
                            &trigger.body,
                            Some(&trigger.id),
                            true,
                            now,
                        );
                        store.set_trigger_disposition(&trigger.id, "followup");
                        store.append_event(now, "ticket.resumed", Some(&ticket.id), &json!({"trigger": trigger.id}));
                        schedule_launch_if_idle(store, cfg, &ticket.id, now, 0.0);
                        return true;
                    }
                }
            }
            return self.evaluate_new_trigger(store, cfg, trigger, now, false) != EvalDispatch::Filtered;
        }
        // Bot / CI: fan out to a live subscribed Ticket. While the Ticket waits for a person the automatic
        // Input is recorded but held back (prototype Tickets.addInput). Ended Tickets are never woken by bot/CI.
        if let Some(ticket) = target.filter(|ticket| ticket.state == TicketState::Open) {
            if waits_for_person_now(store, &ticket.id) {
                let input = add_input(
                    store,
                    &ticket.id,
                    "trigger",
                    &trigger.body,
                    Some(&trigger.id),
                    false,
                    now,
                );
                store.hold_input(&input.id);
                store.set_trigger_disposition(&trigger.id, "held");
                store.append_event(
                    now,
                    "ticket.auto_input_held",
                    Some(&ticket.id),
                    &json!({"trigger": trigger.id, "input": input.id}),
                );
                return true;
            }
            add_input(
                store,
                &ticket.id,
                "trigger",
                &trigger.body,
                Some(&trigger.id),
                false,
                now,
            );
            store.set_trigger_disposition(&trigger.id, "followup");
            store.append_event(
                now,
                "trigger.followup",
                Some(&ticket.id),
                &json!({"trigger": trigger.id, "human": false}),
            );
            schedule_launch_if_idle(store, cfg, &ticket.id, now, 0.0);
            return true;
        }
        self.evaluate_new_trigger(store, cfg, trigger, now, false) != EvalDispatch::Filtered
    }

    fn followup_open(
        &self,
        store: &Store,
        cfg: &SuperAgentConfig,
        ticket: &mut Ticket,
        trigger: &Trigger,
        now: f64,
    ) -> bool {
        // A person's message lifts the wait: release automated Inputs held while the Ticket waited.
        store.release_held_inputs(&ticket.id);
        add_input(
            store,
            &ticket.id,
            "trigger",
            &trigger.body,
            Some(&trigger.id),
            true,
            now,
        );
        store.set_trigger_disposition(&trigger.id, "followup");
        store.append_event(
            now,
            "trigger.followup",
            Some(&ticket.id),
            &json!({"trigger": trigger.id, "human": true}),
        );
        schedule_launch_if_idle(store, cfg, &ticket.id, now, 0.0);
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn record_decision(
    store: &Store,
    cfg: &SuperAgentConfig,
    trigger: &Trigger,
    kind: &str,
    strength: Strength,
    reason: &str,
    rules: &[String],
    assessor: &str,
    would_accept: bool,
    now: f64,
) -> Decision {
    let decision = Decision {
        id: new_id("dec"),
        thread_key: trigger.thread_keys.first().cloned(),
        trigger_ids: vec![trigger.id.clone()],
        kind: kind.to_string(),
        strength: Some(strength),
        reason: reason.to_string(),
        rules: rules.to_vec(),
        policy_version: cfg.policy_version(),
        assessor: assessor.to_string(),
        would_accept,
        at: now,
        dismissed: false,
    };
    store.insert_decision(&decision);
    decision
}

impl Engine {
    pub(crate) fn evaluate_new_trigger(
        &self,
        store: &Store,
        cfg: &SuperAgentConfig,
        trigger: &Trigger,
        now: f64,
        has_ticket_on_thread: bool,
    ) -> EvalDispatch {
        if store.ticket_for_trigger(&trigger.id).is_some() {
            record_decision(
                store,
                cfg,
                trigger,
                "ignore",
                Strength::None,
                "trigger already has a ticket",
                &[],
                "gate",
                false,
                now,
            );
            store.set_trigger_disposition(&trigger.id, "duplicate");
            return EvalDispatch::Filtered;
        }
        let gate = self.gate_for(cfg, trigger, has_ticket_on_thread);
        match gate.strength {
            Strength::None => {
                let decision = record_decision(
                    store,
                    cfg,
                    trigger,
                    "ignore",
                    Strength::None,
                    &gate.reason,
                    &[],
                    "gate",
                    false,
                    now,
                );
                store.set_trigger_disposition(&trigger.id, "filtered");
                store.append_event(
                    now,
                    "decision.recorded",
                    None,
                    &json!({"decision": decision.id, "trigger": trigger.id, "kind": "ignore"}),
                );
                EvalDispatch::Filtered
            }
            Strength::Explicit => {
                let rules: Vec<String> = policy::prefilter_rules(&cfg.policy, &trigger.body)
                    .iter()
                    .map(|rule| rule.id.clone())
                    .collect();
                self.accept_ticket_inner(
                    store,
                    cfg,
                    trigger,
                    &gate,
                    Strength::Explicit,
                    rules,
                    "gate",
                    &gate.reason,
                    now,
                );
                EvalDispatch::Accepted
            }
            Strength::Inferred => {
                if cfg.policy.enabled_rules().is_empty() {
                    let reason = "no enabled rules; inferred candidate ignored";
                    let decision = record_decision(
                        store,
                        cfg,
                        trigger,
                        "ignore",
                        Strength::Inferred,
                        reason,
                        &[],
                        "rule",
                        false,
                        now,
                    );
                    store.set_trigger_disposition(&trigger.id, "filtered");
                    store.append_event(
                        now,
                        "decision.recorded",
                        None,
                        &json!({"decision": decision.id, "trigger": trigger.id, "kind": "ignore"}),
                    );
                    return EvalDispatch::Filtered;
                }
                let prefiltered: Vec<String> = policy::prefilter_rules(&cfg.policy, &trigger.body)
                    .iter()
                    .map(|rule| rule.id.clone())
                    .collect();
                if prefiltered.is_empty() {
                    let reason = "does not match any enabled rule (deterministic shortcut)";
                    let decision = record_decision(
                        store,
                        cfg,
                        trigger,
                        "ignore",
                        Strength::Inferred,
                        reason,
                        &[],
                        "rule",
                        false,
                        now,
                    );
                    store.set_trigger_disposition(&trigger.id, "filtered");
                    store.append_event(
                        now,
                        "decision.recorded",
                        None,
                        &json!({"decision": decision.id, "trigger": trigger.id, "kind": "ignore"}),
                    );
                    return EvalDispatch::Filtered;
                }
                store.reset_effect(
                    "assess",
                    &format!("assess:{}", trigger.id),
                    &json!({"trigger_id": trigger.id, "rule_ids": prefiltered}),
                    now,
                );
                store.set_trigger_disposition(&trigger.id, "pending");
                store.append_event(
                    now,
                    "eval.scheduled",
                    None,
                    &json!({"trigger": trigger.id, "strength": "inferred", "policy_version": cfg.policy_version()}),
                );
                EvalDispatch::Pending
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn accept_ticket_inner(
        &self,
        store: &Store,
        cfg: &SuperAgentConfig,
        trigger: &Trigger,
        gate: &GateResult,
        strength: Strength,
        rules: Vec<String>,
        assessor: &str,
        reason: &str,
        now: f64,
    ) -> Ticket {
        let title = trigger
            .raw
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| title_from_body(&trigger.body));
        let short = short_name(&title);
        let id = new_id("tk");
        let workdir = self.work_dir_for(&short).to_string_lossy().into_owned();
        let mandate = Mandate {
            policy_version: cfg.policy_version(),
            strength,
            scope: trigger.thread_keys.clone(),
            rules: rules.clone(),
            sender: trigger.actor.clone(),
            source: trigger.source_id.clone(),
            scope_row: gate.scope_row.clone(),
            basis: gate.basis.to_string(),
        };
        let ticket = Ticket {
            id: id.clone(),
            title: title.clone(),
            state: TicketState::Open,
            short_name: short.clone(),
            origin_trigger: Some(trigger.id.clone()),
            batch: vec![trigger.id.clone()],
            mandate: mandate.clone(),
            follows: trigger.thread_keys.clone(),
            session_id: None,
            workdir: workdir.clone(),
            created_at: now,
            ended_at: None,
            ended_by: None,
            outcome: None,
            attention: None,
            delivery: None,
        };
        store.insert_ticket(&ticket);
        for key in &trigger.thread_keys {
            store.add_subscription(&id, key, "own", now);
        }
        let input = Input {
            id: new_id("in"),
            ticket_id: id.clone(),
            assignment_id: None,
            kind: "trigger".into(),
            body: trigger.body.clone(),
            trigger_id: Some(trigger.id.clone()),
            human: trigger.is_human(),
            created_at: now,
            delivered_at: None,
            read_at: None,
            held: false,
        };
        store.insert_input(&input);
        let assignment =
            schedule_launch_if_idle(store, cfg, &id, now, 0.0).expect("a freshly accepted ticket has a pending input");
        let decision = record_decision(
            store, cfg, trigger, "accept", strength, reason, &rules, assessor, true, now,
        );
        store.set_trigger_disposition(&trigger.id, "accepted");
        let channel = trigger.thread_keys.first().cloned().unwrap_or_default();
        let ack = crate::engine_admin::reply_body(
            &trigger.source_id,
            &id,
            &format!("已受理工单 {id}（{title}），开始处理。"),
        );
        let reply = crate::engine_admin::insert_reply(store, &id, &trigger.source_id, &channel, "ack", ack, now);
        store.append_event(
            now,
            "decision.recorded",
            Some(&id),
            &json!({"decision": decision.id, "trigger": trigger.id, "kind": "accept", "strength": strength.as_str()}),
        );
        store.append_event(
            now,
            "ticket.created",
            Some(&id),
            &json!({"ticket": id, "short_name": short, "assignment": assignment.id, "reply": reply.id}),
        );
        ticket
    }
}

impl Engine {
    /// Apply a model/assessor verdict for an inferred candidate (§5.3). `matched` lists the rule ids the
    /// assessor says this request matches; the final Decision records accept / observe / ignore / unavailable.
    pub fn apply_assessment(
        &self,
        trigger_id: &str,
        matched: &[String],
        verdict: &str,
        now: f64,
    ) -> Result<(), String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = self.config();
        let Some(trigger) = store.get_trigger(trigger_id) else {
            return Err(format!("no trigger {trigger_id}"));
        };
        let enabled: Vec<String> = cfg.policy.enabled_rules().iter().map(|rule| rule.id.clone()).collect();
        let mut rules: Vec<String> = Vec::new();
        for id in matched {
            if enabled.iter().any(|enabled_id| enabled_id == id) && !rules.contains(id) {
                rules.push(id.clone());
            }
        }
        if store.begin_immediate().is_err() {
            return Err("cannot begin transaction".to_string());
        }
        let gate = self.gate_for(&cfg, &trigger, false);
        let outcome = if rules.is_empty() {
            let decision = record_decision(
                &store,
                &cfg,
                &trigger,
                "ignore",
                Strength::Inferred,
                &format!("assessment matched no enabled rule: {verdict}"),
                &[],
                "model",
                false,
                now,
            );
            store.set_trigger_disposition(&trigger.id, "filtered");
            store.append_event(
                now,
                "decision.recorded",
                None,
                &json!({"decision": decision.id, "trigger": trigger.id, "kind": "ignore"}),
            );
            "filtered"
        } else if gate.strength == Strength::None {
            let decision = record_decision(
                &store,
                &cfg,
                &trigger,
                "ignore",
                Strength::None,
                &format!("no longer admitted under the current policy: {}", gate.reason),
                &rules,
                "model",
                false,
                now,
            );
            store.set_trigger_disposition(&trigger.id, "filtered");
            store.append_event(
                now,
                "decision.recorded",
                None,
                &json!({"decision": decision.id, "trigger": trigger.id, "kind": "ignore"}),
            );
            "filtered"
        } else {
            match cfg.eval.accept_mode {
                AcceptMode::Off => {
                    record_decision(
                        &store,
                        &cfg,
                        &trigger,
                        "ignore",
                        Strength::Inferred,
                        "acceptMode is off",
                        &rules,
                        "model",
                        false,
                        now,
                    );
                    store.set_trigger_disposition(&trigger.id, "filtered");
                    "filtered"
                }
                AcceptMode::Observe => {
                    let decision = record_decision(
                        &store,
                        &cfg,
                        &trigger,
                        "ignore",
                        Strength::Inferred,
                        &format!("would accept (acceptMode=observe): {verdict}"),
                        &rules,
                        "model",
                        true,
                        now,
                    );
                    store.set_trigger_disposition(&trigger.id, "observed");
                    store.append_event(now, "decision.recorded", None, &json!({"decision": decision.id, "trigger": trigger.id, "kind": "ignore", "would_accept": true}));
                    store.append_event(
                        now,
                        "eval.observed",
                        None,
                        &json!({"trigger": trigger.id, "rules": rules}),
                    );
                    "observed"
                }
                AcceptMode::Auto => {
                    let _ticket = self.accept_ticket_inner(
                        &store,
                        &cfg,
                        &trigger,
                        &gate,
                        Strength::Inferred,
                        rules.clone(),
                        "model",
                        &format!("assessment accepted: {verdict}"),
                        now,
                    );
                    "accepted"
                }
            }
        };
        let committed = store.commit();
        store.append_event(
            now,
            "eval.finished",
            None,
            &json!({"trigger": trigger.id, "outcome": outcome}),
        );
        committed
    }

    /// The third failed assessment attempt records `unavailable`; earlier attempts are rescheduled by the runner.
    pub fn apply_assessment_failure(
        &self,
        trigger_id: &str,
        error: &str,
        attempt: u32,
        now: f64,
    ) -> Result<bool, String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = self.config();
        let Some(trigger) = store.get_trigger(trigger_id) else {
            return Ok(true);
        };
        if attempt < 3 {
            store.append_event(
                now,
                "eval.retry_scheduled",
                None,
                &json!({"trigger": trigger_id, "attempt": attempt, "error": error}),
            );
            return Ok(false);
        }
        if store.begin_immediate().is_err() {
            return Err("cannot begin transaction".to_string());
        }
        let decision = record_decision(
            &store,
            &cfg,
            &trigger,
            "unavailable",
            Strength::Inferred,
            &format!("evaluation unavailable after {attempt} attempts: {error}"),
            &[],
            "model",
            false,
            now,
        );
        store.set_trigger_disposition(&trigger.id, "unavailable");
        store.append_event(
            now,
            "decision.recorded",
            None,
            &json!({"decision": decision.id, "trigger": trigger.id, "kind": "unavailable"}),
        );
        let committed = store.commit();
        committed.map(|_| true)
    }

    /// `superagent reevaluate <trigger-id>`: run the trigger through Gate/Eval again under the current Policy.
    pub fn reevaluate_trigger(&self, trigger_id: &str, now: f64) -> Result<String, String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = self.config();
        let Some(trigger) = store.get_trigger(trigger_id) else {
            return Err(format!("no trigger {trigger_id}"));
        };
        if let Some(ticket) = store.ticket_for_trigger(trigger_id) {
            return Err(format!("trigger {trigger_id} already belongs to ticket {}", ticket.id));
        }
        for ticket in store.list_tickets(None) {
            if store
                .list_inputs(&ticket.id)
                .iter()
                .any(|input| input.trigger_id.as_deref() == Some(trigger_id))
            {
                return Err(format!("trigger {trigger_id} already belongs to ticket {}", ticket.id));
            }
        }
        if store.begin_immediate().is_err() {
            return Err("cannot begin transaction".to_string());
        }
        store.set_trigger_disposition(trigger_id, "new");
        let dispatch = self.evaluate_new_trigger(&store, &cfg, &trigger, now, false);
        if store.commit().is_err() {
            store.rollback();
            return Err("cannot commit re-evaluation".to_string());
        }
        Ok(match dispatch {
            EvalDispatch::Filtered => "filtered".to_string(),
            EvalDispatch::Accepted => "accepted".to_string(),
            EvalDispatch::Pending => "pending".to_string(),
        })
    }

    /// `handback: true` gives a person's Input back to Eval (v1: explicit candidates open a new Ticket;
    /// inferred candidates record a Decision for a later policy/tuning pass).
    pub fn handback(&self, trigger_id: &str, reason: &str, now: f64) -> Result<String, String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = self.config();
        let Some(trigger) = store.get_trigger(trigger_id) else {
            return Err(format!("no trigger {trigger_id}"));
        };
        if store.begin_immediate().is_err() {
            return Err("cannot begin transaction".to_string());
        }
        if let Some(ticket) = store.ticket_for_trigger(trigger_id) {
            record_decision(
                &store,
                &cfg,
                &trigger,
                "ignore",
                Strength::None,
                &format!(
                    "handed back by Worker: {reason}; trigger already belongs to ticket {}",
                    ticket.id
                ),
                &[],
                "gate",
                false,
                now,
            );
            store.append_event(
                now,
                "ticket.handback",
                Some(&ticket.id),
                &json!({"trigger": trigger.id, "reason": reason, "already_bound": true}),
            );
            store.commit()?;
            return Ok("recorded".to_string());
        }
        let gate = self.gate_for(&cfg, &trigger, true);
        let outcome = if gate.strength == Strength::Explicit {
            let rules: Vec<String> = policy::prefilter_rules(&cfg.policy, &trigger.body)
                .iter()
                .map(|rule| rule.id.clone())
                .collect();
            self.accept_ticket_inner(
                &store,
                &cfg,
                &trigger,
                &gate,
                Strength::Explicit,
                rules,
                "gate",
                &format!("handed back by Worker: {reason}"),
                now,
            );
            "accepted"
        } else {
            record_decision(
                &store,
                &cfg,
                &trigger,
                "ignore",
                gate.strength,
                &format!("handed back by Worker: {reason}"),
                &[],
                "gate",
                false,
                now,
            );
            store.set_trigger_disposition(&trigger.id, "handback");
            store.append_event(
                now,
                "ticket.handback",
                None,
                &json!({"trigger": trigger.id, "reason": reason}),
            );
            "recorded"
        };
        store.commit()?;
        Ok(outcome.to_string())
    }
}

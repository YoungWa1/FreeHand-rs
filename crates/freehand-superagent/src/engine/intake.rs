//! Trigger intake half of the Engine: Gate routing, follow-up/resume of an existing Ticket and the shared
//! scheduling helpers (`record_threads`, `schedule_launch_if_idle`) `engine.rs`, `engine/eval.rs` and
//! `engine_admin.rs` all call inside a transaction.

use serde_json::{json, Value};

use crate::config::SuperAgentConfig;
use crate::model::*;
use crate::policy::{self, GateInput, GateResult, RevalidateInput};
use crate::store::Store;

use super::{Engine, EvalDispatch, ReceiveOutcome};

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

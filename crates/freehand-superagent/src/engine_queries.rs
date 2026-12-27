//! Read-only projections for the CLI and the panel (`§8.2`): Ticket stage derivation, overview and detail views.
//!
//! Everything here reads through the Engine lock; no method writes state.

use serde_json::{json, Value};

use crate::engine::Engine;
use crate::model::*;
use crate::store::{SourceRow, Store};

fn report_json(report: &Report) -> Value {
    json!({
        "id": report.id,
        "assignmentId": report.assignment_id,
        "status": report.status.as_str(),
        "summary": report.summary,
        "question": report.question,
        "at": report.at,
        "source": report.source,
        "conflict": report.conflict,
        "altStatus": report.alt_status,
    })
}

fn assignment_json(assignment: &Assignment) -> Value {
    json!({
        "id": assignment.id,
        "status": assignment.status.as_str(),
        "pid": assignment.pid,
        "startedAt": assignment.started_at,
        "endedAt": assignment.ended_at,
        "endReason": assignment.end_reason,
    })
}

fn input_json(input: &Input) -> Value {
    json!({
        "id": input.id,
        "assignmentId": input.assignment_id,
        "kind": input.kind,
        "body": input.body,
        "triggerId": input.trigger_id,
        "human": input.human,
        "createdAt": input.created_at,
        "deliveredAt": input.delivered_at,
        "readAt": input.read_at,
        "held": input.held,
    })
}

fn reply_json(reply: &Reply) -> Value {
    json!({
        "id": reply.id,
        "purpose": reply.purpose,
        "channel": reply.channel,
        "sourceId": reply.source_id,
        "body": reply.body,
        "state": reply.state,
        "attempts": reply.attempts,
        "error": reply.error,
        "createdAt": reply.created_at,
        "sentAt": reply.sent_at,
    })
}

fn source_json(row: &SourceRow) -> Value {
    json!({
        "id": row.id,
        "kind": row.kind,
        "enabled": row.enabled,
        "config": redact_config(&row.config),
        "state": row.state,
        "error": row.error,
        "updatedAt": row.updated_at,
    })
}

/// Keep configuration views safe: never echo token-like values from Source state/config.
fn redact_config(config: &Value) -> Value {
    let mut value = config.clone();
    if let Some(map) = value.as_object_mut() {
        for key in ["token", "api_key", "key", "secret", "password"] {
            if map.contains_key(key) {
                map.insert(key.to_string(), Value::String("[redacted]".to_string()));
            }
        }
    }
    value
}

fn stage_inputs(store: &Store, ticket: &Ticket) -> StageInputs {
    let latest = store.latest_assignment(&ticket.id);
    let report = latest
        .as_ref()
        .and_then(|assignment| store.report_for_assignment(&assignment.id));
    let waits = waits_for_person(
        report.as_ref().map(|report| (report.status, report.at)),
        store.latest_human_trigger_at(&ticket.id),
    );
    StageInputs {
        latest_report: report.map(|report| report.status),
        has_assignment: latest.is_some(),
        latest_pending: latest
            .as_ref()
            .map(|assignment| assignment.status == AssignmentStatus::Pending)
            .unwrap_or(false),
        latest_ended: latest
            .as_ref()
            .map(|assignment| assignment.status == AssignmentStatus::Ended)
            .unwrap_or(false),
        running: latest
            .as_ref()
            .map(|assignment| assignment.status == AssignmentStatus::Running)
            .unwrap_or(false),
        waits_for_person: waits,
    }
}

fn mandate_json(mandate: &Mandate) -> Value {
    json!({
        "policyVersion": mandate.policy_version,
        "strength": mandate.strength,
        "scope": mandate.scope,
        "rules": mandate.rules,
        "sender": mandate.sender,
        "source": mandate.source,
        "scopeRow": mandate.scope_row,
        "basis": mandate.basis,
    })
}

fn ticket_summary(store: &Store, ticket: &Ticket) -> Value {
    let inputs = stage_inputs(store, ticket);
    let stage = ticket_stage(ticket, &inputs);
    let latest = store
        .latest_assignment(&ticket.id)
        .and_then(|assignment| store.report_for_assignment(&assignment.id));
    let running = store.running_assignment(&ticket.id);
    json!({
        "id": ticket.id,
        "title": ticket.title,
        "state": ticket.state.as_str(),
        "stage": stage.as_str(),
        "needsPerson": stage.needs_person(),
        "waitsForPerson": inputs.waits_for_person,
        "canRetry": can_retry(ticket, inputs.waits_for_person),
        "attention": ticket.attention,
        "delivery": ticket.delivery,
        "shortName": ticket.short_name,
        "follows": ticket.follows,
        "originTrigger": ticket.origin_trigger,
        "sessionId": ticket.session_id,
        "workdir": ticket.workdir,
        "createdAt": ticket.created_at,
        "endedAt": ticket.ended_at,
        "endedBy": ticket.ended_by,
        "outcome": ticket.outcome,
        "mandate": mandate_json(&ticket.mandate),
        "runningAssignment": running.as_ref().map(|a| a.id.clone()),
        "runningSince": running.as_ref().and_then(|a| a.started_at),
        "latestReport": latest.as_ref().map(|report| json!({
            "status": report.status.as_str(),
            "summary": report.summary,
            "question": report.question,
            "source": report.source,
            "conflict": report.conflict,
            "at": report.at,
        })),
    })
}

impl Engine {
    fn read_store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn load_view(&self) -> Value {
        let store = self.read_store();
        let cfg = self.config();
        let running = store.assignments_with_status(AssignmentStatus::Running).len();
        let queued = store.assignments_with_status(AssignmentStatus::Pending).len();
        json!({
            "running": running,
            "queued": queued,
            "maxWorkers": cfg.effective_max_workers(),
        })
    }

    /// One threads row by key (read-only; used by assessment context and the panel).
    pub fn thread(&self, key: &str) -> Option<ThreadRow> {
        self.read_store().get_thread(key)
    }

    /// Tickets subscribed to a Thread, as (ticket id, subscription kind).
    pub fn thread_subscriptions(&self, key: &str) -> Vec<(String, String)> {
        self.read_store().thread_subscriptions(key)
    }

    pub fn health_view(&self) -> Vec<Value> {
        let store = self.read_store();
        store
            .list_health()
            .into_iter()
            .map(|(name, state, detail, at)| json!({"name": name, "state": state, "detail": detail, "at": at}))
            .collect()
    }

    pub fn overview(&self) -> Value {
        let store = self.read_store();
        let cfg = self.config();
        let tickets = store.list_tickets(None);
        let mut summaries: Vec<Value> = Vec::new();
        let mut by_stage: serde_json::Map<String, Value> = serde_json::Map::new();
        let mut needs_person = 0usize;
        let mut open = 0usize;
        for ticket in &tickets {
            if ticket.state == TicketState::Open {
                open += 1;
            }
            let stage = ticket_stage(ticket, &stage_inputs(&store, ticket));
            if stage.needs_person() {
                needs_person += 1;
            }
            summary_push(&mut summaries, &mut by_stage, stage, ticket_summary(&store, ticket));
        }
        let health = store
            .list_health()
            .into_iter()
            .map(|(name, state, detail, at)| json!({"name": name, "state": state, "detail": detail, "at": at}))
            .collect::<Vec<_>>();
        let running = store.assignments_with_status(AssignmentStatus::Running).len();
        let queued = store.assignments_with_status(AssignmentStatus::Pending).len();
        json!({
            "paused": store.get_meta("paused").as_deref() == Some("1"),
            "policyVersion": cfg.policy_version(),
            "revision": cfg.revision(),
            "approval": cfg.executor.approval,
            "counts": {"open": open, "ended": tickets.len().saturating_sub(open), "needsPerson": needs_person},
            "load": {"running": running, "queued": queued, "maxWorkers": cfg.effective_max_workers()},
            "groups": by_stage,
            "tickets": summaries,
            "health": health,
        })
    }

    pub fn tickets_view(&self) -> Vec<Value> {
        let store = self.read_store();
        store
            .list_tickets(None)
            .iter()
            .map(|ticket| ticket_summary(&store, ticket))
            .collect()
    }

    pub fn ticket_view(&self, ticket_id: &str) -> Option<Value> {
        let store = self.read_store();
        let ticket = store.get_ticket(ticket_id)?;
        let stage = ticket_stage(&ticket, &stage_inputs(&store, &ticket));
        let reports: Vec<Value> = store.list_reports(ticket_id).iter().map(report_json).collect();
        let assignments: Vec<Value> = store.list_assignments(ticket_id).iter().map(assignment_json).collect();
        let inputs: Vec<Value> = store.list_inputs(ticket_id).iter().map(input_json).collect();
        let replies: Vec<Value> = store.list_replies(ticket_id).iter().map(reply_json).collect();
        let subscriptions: Vec<Value> = store
            .active_subscriptions(ticket_id)
            .into_iter()
            .map(|(thread_key, kind)| json!({"thread": thread_key, "kind": kind}))
            .collect();
        let outbox = self.config().sources.localfile.outbox;
        let threads: Vec<Value> = ticket
            .follows
            .iter()
            .filter_map(|key| store.get_thread(key))
            .map(|thread| {
                let subscribers: Vec<String> = store
                    .thread_subscriptions(&thread.key)
                    .into_iter()
                    .map(|(subscriber, _kind)| subscriber)
                    .collect();
                let context = crate::sources::thread_context_text(self.state_dir(), &outbox, &thread);
                json!({
                    "key": thread.key,
                    "title": thread.title,
                    "url": thread.url,
                    "kind": thread.kind,
                    "repo": thread.repo,
                    "number": thread.number,
                    "lastAt": thread.last_at,
                    "subscriptions": subscribers,
                    "context": context,
                })
            })
            .collect();
        Some(json!({
            "ticket": ticket_summary(&store, &ticket),
            "batch": ticket.batch,
            "follows": ticket.follows,
            "mandate": mandate_json(&ticket.mandate),
            "stage": stage.as_str(),
            "reports": reports,
            "assignments": assignments,
            "inputs": inputs,
            "replies": replies,
            "subscriptions": subscriptions,
            "threads": threads,
        }))
    }

    pub fn triggers_view(&self, limit: usize) -> Vec<Value> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        store
            .list_triggers(limit)
            .into_iter()
            .map(|trigger| {
                json!({
                    "id": trigger.id,
                    "sourceId": trigger.source_id,
                    "threadKeys": trigger.thread_keys,
                    "kind": trigger.kind,
                    "actor": trigger.actor,
                    "actorKind": trigger.actor_kind,
                    "addressed": trigger.addressed,
                    "body": trigger.body,
                    "url": trigger.raw.get("url").cloned().unwrap_or(Value::Null),
                    "at": trigger.at,
                    "receivedAt": trigger.received_at,
                    "disposition": trigger.disposition,
                })
            })
            .collect()
    }

    pub fn decisions_view(&self, limit: usize) -> Vec<Value> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        store
            .list_decisions(limit)
            .into_iter()
            .map(|decision| {
                json!({
                    "id": decision.id,
                    "threadKey": decision.thread_key,
                    "triggerIds": decision.trigger_ids,
                    "kind": decision.kind,
                    "strength": decision.strength.map(Strength::as_str),
                    "reason": decision.reason,
                    "rules": decision.rules,
                    "policyVersion": decision.policy_version,
                    "assessor": decision.assessor,
                    "wouldAccept": decision.would_accept,
                    "dismissed": decision.dismissed,
                    "at": decision.at,
                })
            })
            .collect()
    }

    pub fn sources_view(&self) -> Vec<Value> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        store.list_sources().iter().map(source_json).collect()
    }

    pub fn settings_view(&self) -> Value {
        let cfg = self.config();
        json!({"revision": cfg.revision(), "config": cfg})
    }
}

fn summary_push(
    summaries: &mut Vec<Value>,
    by_stage: &mut serde_json::Map<String, Value>,
    stage: TicketStage,
    summary: Value,
) {
    summaries.push(summary.clone());
    let entry = by_stage
        .entry(stage.as_str().to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(array) = entry.as_array_mut() {
        array.push(summary);
    }
}

//! Engine administration half: Assignment launch/finish, Ticket stop/retry, restart recovery, pause (§6.5, §6.6).

use serde_json::{json, Value};

use crate::config::SuperAgentConfig;
use crate::engine::{schedule_launch_if_idle, waits_for_person_now, Engine};
use crate::model::*;
use crate::process_id::{self, ProcessIdentity};
use crate::store::Store;

/// A pid read back from the database, together with the identity recorded when this daemon spawned it.
struct KillTarget {
    pid: u32,
    identity: Option<ProcessIdentity>,
}

impl KillTarget {
    fn for_assignment(assignment: &Assignment) -> Option<KillTarget> {
        let pid = assignment.pid.filter(|pid| *pid > 0)?;
        Some(KillTarget {
            pid,
            identity: ProcessIdentity::from_stored(assignment.pid_started.as_deref(), assignment.pid_image.as_deref()),
        })
    }
}

/// Kill one persisted pid only after re-deriving its identity: a pid from an older run may belong to an
/// unrelated process after a reboot or a crash (review R1/S-3). Returns `true` when the kill was issued.
fn kill_verified(target: &KillTarget) -> bool {
    if !process_id::verify_pid(target.pid, target.identity.as_ref()) {
        return false;
    }
    freehand_agent::bash::kill_tree(target.pid);
    true
}

/// Reply body: GitHub replies carry the stable marker used for de-duplication (§4.2).
pub fn reply_body(source_id: &str, ticket_id: &str, text: &str) -> String {
    if source_id.starts_with("github") {
        format!("<!-- freehand-superagent:ticket={ticket_id} -->\n{text}")
    } else {
        text.to_string()
    }
}

/// Insert a queued Reply and its `reply` effect; the oldest non-sent reply of a Ticket is sent first (§3.2).
pub fn insert_reply(
    store: &Store,
    ticket_id: &str,
    source_id: &str,
    channel: &str,
    purpose: &str,
    body: String,
    now: f64,
) -> Reply {
    let reply = Reply {
        id: new_id("rp"),
        ticket_id: ticket_id.to_string(),
        source_id: source_id.to_string(),
        channel: channel.to_string(),
        purpose: purpose.to_string(),
        body,
        state: "queued".into(),
        attempts: 0,
        error: None,
        created_at: now,
        sent_at: None,
    };
    store.insert_reply(&reply);
    store.enqueue_effect(
        "reply",
        &format!("reply:{}", reply.id),
        &json!({"reply_id": reply.id}),
        now,
    );
    reply
}

pub struct LaunchContext {
    pub assignment: Assignment,
    pub ticket: Ticket,
    pub inputs: Vec<Input>,
    pub cfg: SuperAgentConfig,
}

/// What the Worker process finished with, after the executor read the sidecar file and summary block.
pub struct WorkerFinish {
    /// `result.status` was `done`/`replied` and the exit status was zero (§6.1).
    pub success: bool,
    pub sidecar: Option<Result<ReportPayload, String>>,
    pub block: Option<Result<ReportPayload, String>>,
    /// stderr tail 2 KiB (failure) or report_missing detail.
    pub detail: String,
    /// `report` for a normal completion; `timeout` / `stalled` / `failed_launch` / `exit` otherwise.
    pub end_reason: &'static str,
}

impl Engine {
    /// Mark the Assignment running, attach every pending Input, and return the context the executor needs.
    pub fn begin_launch(&self, assignment_id: &str, now: f64) -> Result<LaunchContext, String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = self.config();
        if store.begin_immediate().is_err() {
            return Err("cannot begin transaction".to_string());
        }
        let result = (|| -> Result<LaunchContext, String> {
            let Some(mut assignment) = store.get_assignment(assignment_id) else {
                return Err(format!("no assignment {assignment_id}"));
            };
            if assignment.status != AssignmentStatus::Pending {
                return Err(format!(
                    "assignment {assignment_id} is {:?}, not pending",
                    assignment.status
                ));
            }
            let Some(mut ticket) = store.get_ticket(&assignment.ticket_id) else {
                return Err(format!("no ticket {}", assignment.ticket_id));
            };
            if ticket.delivery.take().is_some() {
                store.save_ticket(&ticket);
            }
            let mut inputs = store.pending_inputs(&ticket.id);
            if inputs.is_empty() {
                inputs.push(Input {
                    id: new_id("in"),
                    ticket_id: ticket.id.clone(),
                    assignment_id: None,
                    kind: "continue".into(),
                    body: "继续该工单未完成的工作。".into(),
                    trigger_id: None,
                    human: false,
                    created_at: now,
                    delivered_at: None,
                    read_at: None,
                    held: false,
                });
                store.insert_input(&inputs[0]);
            }
            for input in &mut inputs {
                input.assignment_id = Some(assignment.id.clone());
                input.delivered_at = Some(now);
                store.save_input(input);
            }
            assignment.status = AssignmentStatus::Running;
            assignment.started_at = Some(now);
            assignment.pid = None;
            assignment.pid_started = None;
            assignment.pid_image = None;
            assignment.delivered_at = Some(now);
            store.save_assignment(&assignment);
            store.append_event(
                now,
                "assignment.started",
                Some(&ticket.id),
                &json!({"assignment": assignment.id, "inputs": inputs.len()}),
            );
            Ok(LaunchContext {
                assignment,
                ticket,
                inputs,
                cfg,
            })
        })();
        match result {
            Ok(context) => {
                store.commit()?;
                Ok(context)
            }
            Err(error) => {
                store.rollback();
                Err(error)
            }
        }
    }

    /// Record the Worker's pid together with the identity captured right after the spawn, so a later
    /// `kill_tree` can prove the process is still the one this daemon started (review R1/S-3).
    pub fn set_assignment_pid(&self, assignment_id: &str, pid: u32, identity: Option<&ProcessIdentity>, now: f64) {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut assignment) = store.get_assignment(assignment_id) {
            if assignment.status == AssignmentStatus::Running {
                assignment.pid = Some(pid);
                assignment.pid_started = process_id::created_marker(identity).map(str::to_string);
                assignment.pid_image = process_id::image_marker(identity).map(str::to_string);
                store.save_assignment(&assignment);
                store.append_event(
                    now,
                    "assignment.pid",
                    Some(&assignment.ticket_id),
                    &json!({
                        "assignment": assignment_id,
                        "pid": pid,
                        "image": assignment.pid_image,
                        "started": assignment.pid_started,
                    }),
                );
            }
        }
    }

    pub fn assignment(&self, assignment_id: &str) -> Option<Assignment> {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_assignment(assignment_id)
    }

    pub fn ticket(&self, ticket_id: &str) -> Option<Ticket> {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_ticket(ticket_id)
    }

    pub fn set_health(&self, name: &str, state: &str, detail: &str, now: f64) {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_health(name, state, detail, now);
    }
}

/// Human label used in the result reply.
pub fn status_label(status: ReportStatus) -> &'static str {
    match status {
        ReportStatus::Progress => "进展",
        ReportStatus::Waiting => "等待回复",
        ReportStatus::Ready => "已完成",
        ReportStatus::Blocked => "受阻",
        ReportStatus::Failed => "失败",
        ReportStatus::Dropped => "已丢弃",
    }
}

impl Engine {
    /// Finish a running Assignment from the Worker's sidecar/summary report (§6.1/§6.2) in one transaction.
    pub fn finish_assignment(&self, assignment_id: &str, finish: WorkerFinish, now: f64) -> Result<(), String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = self.config();
        if store.begin_immediate().is_err() {
            return Err("cannot begin transaction".to_string());
        }
        match self.finish_locked(&store, &cfg, assignment_id, &finish, now) {
            Ok(()) => store.commit(),
            Err(error) => {
                store.rollback();
                Err(error)
            }
        }
    }

    fn finish_locked(
        &self,
        store: &Store,
        cfg: &SuperAgentConfig,
        assignment_id: &str,
        finish: &WorkerFinish,
        now: f64,
    ) -> Result<(), String> {
        let Some(mut assignment) = store.get_assignment(assignment_id) else {
            return Ok(());
        };
        if assignment.status != AssignmentStatus::Running {
            // Stopped while running: the stop already ended the Assignment and killed the process.
            return Ok(());
        }
        let Some(mut ticket) = store.get_ticket(&assignment.ticket_id) else {
            return Ok(());
        };
        let (payload, source, conflict, alt_status, report_health, health_detail) = if finish.success {
            let resolved = resolve_report(finish.sidecar.clone(), finish.block.clone());
            match resolved.payload {
                Some(payload) => (
                    payload,
                    resolved.source,
                    resolved.conflict,
                    resolved.alt_status,
                    resolved.health,
                    resolved.detail,
                ),
                None => (
                    ReportPayload {
                        status: ReportStatus::Failed,
                        summary: format!("report_missing: {}", resolved.detail),
                        question: None,
                        handback: false,
                    },
                    "none",
                    false,
                    None,
                    "error",
                    resolved.detail,
                ),
            }
        } else {
            (
                ReportPayload {
                    status: ReportStatus::Failed,
                    summary: truncate_utf8(&finish.detail, SUMMARY_MAX_BYTES),
                    question: None,
                    handback: false,
                },
                "process",
                false,
                None,
                "ok",
                format!("worker process failed ({})", finish.end_reason),
            )
        };
        let report = Report {
            id: new_id("rpt"),
            ticket_id: ticket.id.clone(),
            assignment_id: assignment.id.clone(),
            status: payload.status,
            summary: payload.summary.clone(),
            question: payload.question.clone(),
            at: now,
            source: source.to_string(),
            conflict,
            alt_status: alt_status.clone(),
        };
        store.insert_report(&report);
        assignment.status = AssignmentStatus::Ended;
        assignment.ended_at = Some(now);
        assignment.end_reason = Some(if finish.end_reason == "report" {
            "report".to_string()
        } else {
            finish.end_reason.to_string()
        });
        store.save_assignment(&assignment);
        store.set_health("report", report_health, &health_detail, now);
        if finish.success {
            store.set_health("executor", "ok", "", now);
        }
        store.append_event(now, "report.received", Some(&ticket.id), &json!({"assignment": assignment.id, "status": payload.status.as_str(), "source": source, "conflict": conflict}));
        if conflict {
            store.append_event(
                now,
                "report.conflict",
                Some(&ticket.id),
                &json!({"assignment": assignment.id, "sidecar": payload.status.as_str(), "block": alt_status}),
            );
        }
        store.append_event(
            now,
            "assignment.ended",
            Some(&ticket.id),
            &json!({"assignment": assignment.id, "reason": assignment.end_reason}),
        );
        // Attention lifecycle (prototype Assignments.report): a question opens or replaces the Ticket's
        // attention; a ready report or a report without a question clears it.
        if payload.status != ReportStatus::Dropped {
            match &payload.question {
                Some(question) if payload.status != ReportStatus::Ready => {
                    let replace = ticket
                        .attention
                        .as_ref()
                        .map(|current| current.question != *question)
                        .unwrap_or(true);
                    if replace {
                        ticket.attention = Some(Attention {
                            id: new_id("at"),
                            question: question.clone(),
                            trigger_id: None,
                        });
                    }
                }
                _ => ticket.attention = None,
            }
        }
        // A blocked/failed report holds back automated Inputs that have not been delivered yet.
        if matches!(payload.status, ReportStatus::Blocked | ReportStatus::Failed) {
            store.hold_pending_automatic_inputs(&ticket.id);
        }
        // A Worker that could not start means its Inputs were not delivered: show person/delivery until a
        // later delivery succeeds (prototype Assignments.deliveryFailed).
        if finish.end_reason == "failed_launch" {
            ticket.delivery = Some(DeliveryFailure {
                error: truncate_utf8(&payload.summary, 300),
                at: now,
            });
        }
        let mut ended = false;
        match payload.status {
            ReportStatus::Ready => {
                ticket.state = TicketState::Ended;
                ticket.ended_at = Some(now);
                ticket.ended_by = None;
                ticket.outcome = Some("ready".into());
                ended = true;
                store.set_kv(&format!("auto_retry:{}", ticket.id), &json!(0), now);
            }
            ReportStatus::Dropped => {
                ticket.state = TicketState::Ended;
                ticket.ended_at = Some(now);
                ticket.ended_by = None;
                ticket.outcome = Some("dropped".into());
                ended = true;
            }
            _ => {}
        }
        if ended {
            ticket.attention = None;
            ticket.delivery = None;
            store.save_ticket(&ticket);
            store.append_event(
                now,
                "ticket.ended",
                Some(&ticket.id),
                &json!({"outcome": ticket.outcome, "by": ticket.ended_by}),
            );
        } else {
            store.save_ticket(&ticket);
        }
        let channel = store
            .active_subscriptions(&ticket.id)
            .into_iter()
            .map(|(key, _)| key)
            .next()
            .or_else(|| ticket.follows.first().cloned())
            .unwrap_or_default();
        let mut text = format!(
            "工单 {}（{}）{}：{}",
            ticket.id,
            ticket.title,
            status_label(payload.status),
            payload.summary
        );
        if let Some(question) = &payload.question {
            text.push_str(&format!("\n问题：{question}"));
        }
        let body = reply_body(&ticket.mandate.source, &ticket.id, &text);
        insert_reply(store, &ticket.id, &ticket.mandate.source, &channel, "result", body, now);
        if payload.handback {
            store.append_event(
                now,
                "ticket.handback",
                Some(&ticket.id),
                &json!({"summary": payload.summary}),
            );
            if let Some(input) = store
                .inputs_for_assignment(&assignment.id)
                .into_iter()
                .rev()
                .find(|input| input.human && input.trigger_id.is_some())
            {
                let trigger_id = input.trigger_id.unwrap_or_default();
                store.enqueue_effect(
                    "assess",
                    &format!("handback:{trigger_id}"),
                    &json!({"trigger_id": trigger_id, "handback": true, "reason": payload.summary}),
                    now,
                );
            }
        }
        if !finish.success
            && finish.end_reason == "exit"
            && ticket.state == TicketState::Open
            && cfg.executor.auto_retry_transient > 0
        {
            let key = format!("auto_retry:{}", ticket.id);
            let count = store.get_kv(&key).and_then(|value| value.as_u64()).unwrap_or(0);
            if count < u64::from(cfg.executor.auto_retry_transient) {
                store.set_kv(&key, &json!(count + 1), now);
                let retry = Input {
                    id: new_id("in"),
                    ticket_id: ticket.id.clone(),
                    assignment_id: None,
                    kind: "retry".into(),
                    body: "自动重试（瞬态失败）：上一次运行未完成，请先核对已有改动后继续。".into(),
                    trigger_id: None,
                    human: false,
                    created_at: now,
                    delivered_at: None,
                    read_at: None,
                    held: false,
                };
                store.insert_input(&retry);
                schedule_launch_if_idle(store, cfg, &ticket.id, now, 60.0);
                store.append_event(
                    now,
                    "assignment.auto_retry_scheduled",
                    Some(&ticket.id),
                    &json!({"attempt": count + 1}),
                );
            }
        }
        if ticket.state == TicketState::Open {
            schedule_launch_if_idle(store, cfg, &ticket.id, now, 0.0);
        }
        Ok(())
    }
}

impl Engine {
    /// Direct command: revoke the Mandate, drop subscriptions, end Assignments and kill the Worker's tree (§5.4).
    pub fn stop_ticket(&self, ticket_id: &str, now: f64) -> Result<(), String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        if store.begin_immediate().is_err() {
            return Err("cannot begin transaction".to_string());
        }
        let result = (|| -> Result<Vec<KillTarget>, String> {
            let Some(mut ticket) = store.get_ticket(ticket_id) else {
                return Err(format!("no ticket {ticket_id}"));
            };
            if ticket.state == TicketState::Ended && ticket.ended_by.as_deref() == Some("person") {
                return Ok(Vec::new());
            }
            ticket.state = TicketState::Ended;
            ticket.ended_at = Some(now);
            ticket.ended_by = Some("person".into());
            ticket.outcome = Some("stopped".into());
            ticket.attention = None;
            ticket.delivery = None;
            store.save_ticket(&ticket);
            store.drop_subscriptions(ticket_id, now);
            let mut pids = Vec::new();
            for mut assignment in store.list_assignments(ticket_id) {
                match assignment.status {
                    AssignmentStatus::Running => {
                        if let Some(target) = KillTarget::for_assignment(&assignment) {
                            pids.push(target);
                        }
                        assignment.status = AssignmentStatus::Ended;
                        assignment.ended_at = Some(now);
                        assignment.end_reason = Some("stopped".into());
                        store.save_assignment(&assignment);
                        store.append_event(
                            now,
                            "assignment.ended",
                            Some(ticket_id),
                            &json!({"assignment": assignment.id, "reason": "stopped"}),
                        );
                    }
                    AssignmentStatus::Pending => {
                        assignment.status = AssignmentStatus::Ended;
                        assignment.ended_at = Some(now);
                        assignment.end_reason = Some("stopped".into());
                        store.save_assignment(&assignment);
                    }
                    AssignmentStatus::Ended => {}
                }
            }
            for mut effect in store.pending_effects() {
                let belongs = effect.payload.get("ticket_id").and_then(Value::as_str) == Some(ticket_id)
                    || effect
                        .payload
                        .get("reply_id")
                        .and_then(Value::as_str)
                        .and_then(|reply_id| store.get_reply(reply_id))
                        .map(|reply| reply.ticket_id == ticket_id)
                        .unwrap_or(false);
                if belongs {
                    effect.state = "dead".into();
                    effect.last_error = Some("stopped".into());
                    store.save_effect(&effect);
                }
            }
            store.append_event(
                now,
                "ticket.ended",
                Some(ticket_id),
                &json!({"by": "person", "outcome": "stopped"}),
            );
            Ok(pids)
        })();
        match result {
            Ok(targets) => {
                store.commit()?;
                drop(store);
                let mut skipped = Vec::new();
                for target in &targets {
                    if !kill_verified(target) {
                        skipped.push(target.pid);
                    }
                }
                if !skipped.is_empty() {
                    // The Ticket and its Assignment rows are already ended: only the kill is skipped.
                    self.event(
                        now,
                        "assignment.pid_stale",
                        Some(ticket_id),
                        &json!({"pids": skipped, "operation": "stop"}),
                    );
                    self.set_health(
                        "executor",
                        "warn",
                        &format!(
                            "stop skipped {} process tree(s): the recorded pid is no longer the Worker this daemon started",
                            skipped.len()
                        ),
                        now,
                    );
                }
                Ok(())
            }
            Err(error) => {
                store.rollback();
                Err(error)
            }
        }
    }

    /// Reopen work on a blocked/failed/waiting open Ticket: a fresh pending Assignment with a retry Input.
    pub fn retry_ticket(&self, ticket_id: &str, now: f64) -> Result<String, String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = self.config();
        if store.begin_immediate().is_err() {
            return Err("cannot begin transaction".to_string());
        }
        let result = (|| -> Result<String, String> {
            let Some(ticket) = store.get_ticket(ticket_id) else {
                return Err(format!("no ticket {ticket_id}"));
            };
            if ticket.state == TicketState::Ended {
                return Err(format!("工单 {ticket_id} 已结束，不能重试"));
            }
            if !can_retry(&ticket, waits_for_person_now(&store, ticket_id)) {
                return Err(format!(
                    "工单 {ticket_id} 当前不可重试：仅当最新报告为受阻/失败且此后没有人类跟进，或输入交付失败时可重试"
                ));
            }
            if let Some(running) = store.running_assignment(ticket_id) {
                return Err(format!(
                    "ticket {ticket_id} has running assignment {}; stop it first",
                    running.id
                ));
            }
            if let Some(pending) = store.pending_assignment(ticket_id) {
                return Ok(pending.id);
            }
            let input = Input {
                id: new_id("in"),
                ticket_id: ticket_id.to_string(),
                assignment_id: None,
                kind: "retry".into(),
                body: "人工请求重试：请继续完成该工单；先核对工作目录与已有改动，再决定下一步。".into(),
                trigger_id: None,
                human: true,
                created_at: now,
                delivered_at: None,
                read_at: None,
                held: false,
            };
            store.insert_input(&input);
            let assignment = schedule_launch_if_idle(&store, &cfg, ticket_id, now, 0.0)
                .ok_or_else(|| format!("could not schedule a retry assignment for {ticket_id}"))?;
            store.append_event(
                now,
                "ticket.retry",
                Some(ticket_id),
                &json!({"assignment": assignment.id}),
            );
            Ok(assignment.id)
        })();
        match result {
            Ok(id) => {
                store.commit()?;
                Ok(id)
            }
            Err(error) => {
                store.rollback();
                Err(error)
            }
        }
    }

    /// Restart recovery (prototype Assignments.interrupted): every Assignment still marked running belongs
    /// to a dead host. A settled Assignment (its own report is waiting/ready/blocked/failed and no Input was
    /// delivered at or after that report) keeps its session and only flushes waiting undelivered Inputs; any
    /// other Assignment is ended as host_restarted, its Inputs become pending again and a new Assignment
    /// starts with the recovery note first.
    pub fn recover(&self, now: f64) -> Result<usize, String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = self.config();
        if store.begin_immediate().is_err() {
            return Err("cannot begin transaction".to_string());
        }
        let result = (|| -> Result<(usize, Vec<(String, KillTarget)>), String> {
            let running = store.assignments_with_status(AssignmentStatus::Running);
            if running.is_empty() {
                return Ok((0, Vec::new()));
            }
            let mut interrupted = 0usize;
            let mut restart: Vec<String> = Vec::new();
            let mut settled: Vec<String> = Vec::new();
            let mut pids: Vec<(String, KillTarget)> = Vec::new();
            for mut assignment in running {
                interrupted += 1;
                if let Some(target) = KillTarget::for_assignment(&assignment) {
                    pids.push((assignment.ticket_id.clone(), target));
                }
                let report = store.report_for_assignment(&assignment.id);
                let busy = assignment
                    .delivered_at
                    .zip(report.as_ref().map(|report| report.at))
                    .map(|(delivered, reported)| delivered >= reported)
                    .unwrap_or(false);
                let is_settled = report
                    .as_ref()
                    .map(|report| {
                        matches!(
                            report.status,
                            ReportStatus::Waiting | ReportStatus::Ready | ReportStatus::Blocked | ReportStatus::Failed
                        )
                    })
                    .unwrap_or(false)
                    && !busy;
                let reason = if is_settled { "host_settled" } else { "host_restarted" };
                assignment.status = AssignmentStatus::Ended;
                assignment.ended_at = Some(now);
                assignment.end_reason = Some(reason.into());
                store.save_assignment(&assignment);
                if is_settled {
                    if !settled.contains(&assignment.ticket_id) {
                        settled.push(assignment.ticket_id.clone());
                    }
                } else {
                    store.reset_inputs_for_recovery(&assignment.id);
                    if !restart.contains(&assignment.ticket_id) {
                        restart.push(assignment.ticket_id.clone());
                    }
                }
                store.append_event(
                    now,
                    "assignment.interrupted",
                    Some(&assignment.ticket_id),
                    &json!({"assignment": assignment.id, "reason": reason, "settled": is_settled}),
                );
            }
            let mut recovered = 0usize;
            for ticket_id in &restart {
                let Some(ticket) = store.get_ticket(ticket_id) else {
                    continue;
                };
                if ticket.state != TicketState::Open {
                    continue;
                }
                let note = Input {
                    id: new_id("in"),
                    ticket_id: ticket_id.clone(),
                    assignment_id: None,
                    kind: "recovery".into(),
                    body: "上一次运行因宿主重启中断（host restarted）。请先核对工作目录、git 历史与远端状态，避免重复已完成的动作，再继续未完成的工作。".into(),
                    trigger_id: None,
                    human: false,
                    created_at: now,
                    delivered_at: None,
                    read_at: None,
                    held: false,
                };
                store.insert_input(&note);
                store.append_event(
                    now,
                    "ticket.recovered",
                    Some(ticket_id),
                    &json!({"assignment_interrupted": true}),
                );
                schedule_launch_if_idle(&store, &cfg, ticket_id, now, 0.0);
                recovered += 1;
            }
            for ticket_id in &settled {
                if restart.contains(ticket_id) {
                    continue;
                }
                let Some(ticket) = store.get_ticket(ticket_id) else {
                    continue;
                };
                if ticket.state != TicketState::Open {
                    continue;
                }
                if store.pending_inputs(ticket_id).is_empty() {
                    continue;
                }
                if schedule_launch_if_idle(&store, &cfg, ticket_id, now, 0.0).is_some() {
                    recovered += 1;
                }
                store.append_event(now, "ticket.inputs_flushed", Some(ticket_id), &json!({"settled": true}));
            }
            store.set_health(
                "executor",
                "warn",
                &format!("{interrupted} assignment(s) interrupted by host restart; {recovered} ticket(s) reopened"),
                now,
            );
            Ok((interrupted, pids))
        })();
        match result {
            Ok((count, targets)) => {
                store.commit()?;
                store.append_event(now, "runtime.recovered", None, &json!({"interrupted": count}));
                drop(store);
                let mut skipped = Vec::new();
                for (ticket_id, target) in &targets {
                    if kill_verified(target) {
                        continue;
                    }
                    // Most often this is a host restart: the pid was reused by an unrelated process, so the
                    // recorded Assignment rows are still reconciled but nothing is killed (review R1/S-3).
                    skipped.push(target.pid);
                    self.event(
                        now,
                        "assignment.pid_stale",
                        Some(ticket_id),
                        &json!({"pid": target.pid, "operation": "recover"}),
                    );
                }
                if !skipped.is_empty() {
                    self.set_health(
                        "executor",
                        "warn",
                        &format!(
                            "recovery skipped {} stale pid(s) that are no longer the Workers this daemon started",
                            skipped.len()
                        ),
                        now,
                    );
                }
                Ok(count)
            }
            Err(error) => {
                store.rollback();
                Err(error)
            }
        }
    }

    pub fn set_paused(&self, paused: bool, _now: f64) {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        store.set_meta("paused", if paused { "1" } else { "0" });
    }

    pub fn is_paused(&self) -> bool {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_meta("paused")
            .as_deref()
            == Some("1")
    }

    /// Daily retention for the audit/event table (30 days, §3.1); returns removed rows.
    pub fn prune_events(&self, now: f64, retain_days: f64) -> usize {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        store.prune_events_before(now - retain_days.max(0.0) * 86400.0)
    }
}

impl Engine {
    /// Persist the session id from the Worker's first `session` NDJSON event (§6.1). A session id that does not
    /// look like an identifier is refused: it travels back into the next Worker's argv (review R7).
    pub fn set_ticket_session(&self, ticket_id: &str, session_id: &str, now: f64) {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        if !crate::executor::valid_session_id(session_id) {
            store.append_event(
                now,
                "ticket.session_rejected",
                Some(ticket_id),
                &json!({"session_id": truncate_utf8(session_id, 64)}),
            );
            store.set_health(
                "executor",
                "warn",
                "the Worker reported a session id that is not a valid identifier; it was not stored",
                now,
            );
            return;
        }
        if let Some(mut ticket) = store.get_ticket(ticket_id) {
            ticket.session_id = Some(session_id.to_string());
            store.save_ticket(&ticket);
            store.append_event(
                now,
                "ticket.session",
                Some(ticket_id),
                &json!({"session_id": session_id}),
            );
        }
    }
}

impl Engine {
    /// Pending effects whose `due_at` has arrived (the effect runner's only read of the queue).
    pub fn due_effects(&self, now: f64) -> Vec<Effect> {
        self.store.lock().unwrap_or_else(|e| e.into_inner()).due_effects(now)
    }
    pub fn save_effect(&self, effect: &Effect) {
        self.store.lock().unwrap_or_else(|e| e.into_inner()).save_effect(effect);
    }
    pub fn event(&self, now: f64, kind: &str, ticket_id: Option<&str>, data: &Value) {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .append_event(now, kind, ticket_id, data);
    }
    pub fn reply(&self, reply_id: &str) -> Option<Reply> {
        self.store.lock().unwrap_or_else(|e| e.into_inner()).get_reply(reply_id)
    }
    pub fn oldest_pending_reply(&self, ticket_id: &str) -> Option<Reply> {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .oldest_pending_reply(ticket_id)
    }
    pub fn save_reply(&self, reply: &Reply) {
        self.store.lock().unwrap_or_else(|e| e.into_inner()).save_reply(reply);
    }
    pub fn running_count(&self) -> usize {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .running_assignment_count()
    }
    pub fn pending_assignment(&self, ticket_id: &str) -> Option<Assignment> {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_assignment(ticket_id)
    }
    /// Whether the Ticket's next Worker launch is a person's follow-up message or retry, which earns the one
    /// extra slot (§6.4). A new Ticket's first trigger does not: it is limited by `maxWorkers`.
    pub fn next_launch_is_human(&self, ticket_id: &str) -> bool {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ticket) = store.get_ticket(ticket_id) else {
            return false;
        };
        let follow_up = ticket.session_id.is_some()
            || store
                .list_assignments(ticket_id)
                .iter()
                .any(|assignment| assignment.status == AssignmentStatus::Ended)
            || store
                .list_inputs(ticket_id)
                .iter()
                .any(|input| input.delivered_at.is_some());
        store
            .pending_inputs(ticket_id)
            .iter()
            .any(|input| input.human && (input.kind == "retry" || follow_up))
    }
    /// Ensure an open Ticket with pending Inputs has a pending Assignment (used by `delivery` effects).
    pub fn nudge_ticket(&self, ticket_id: &str, now: f64) -> Result<Option<String>, String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = self.config();
        if store.begin_immediate().is_err() {
            return Err("cannot begin transaction".to_string());
        }
        let assignment = schedule_launch_if_idle(&store, &cfg, ticket_id, now, 0.0);
        store.commit()?;
        Ok(assignment.map(|assignment| assignment.id))
    }
    /// Health-entry write shortcut for effect failures.
    pub fn health(&self, name: &str) -> Option<(String, String, f64)> {
        self.store.lock().unwrap_or_else(|e| e.into_inner()).health(name)
    }
    pub fn pending_effects(&self) -> Vec<Effect> {
        self.store.lock().unwrap_or_else(|e| e.into_inner()).pending_effects()
    }
    pub fn effect(&self, id: i64) -> Option<Effect> {
        self.store.lock().unwrap_or_else(|e| e.into_inner()).get_effect(id)
    }
}

impl Engine {
    pub fn source_state(&self, source_id: &str) -> Value {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_source(source_id)
            .map(|row| row.state)
            .unwrap_or_else(|| json!({}))
    }
    pub fn set_source_state(&self, source_id: &str, state: &Value, now: f64) {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_source_state(source_id, state, now);
    }
    pub fn set_source_error(&self, source_id: &str, error: Option<&str>, now: f64) {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_source_error(source_id, error, now);
    }
    pub fn trigger(&self, trigger_id: &str) -> Option<Trigger> {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_trigger(trigger_id)
    }
    pub fn recent_thread_triggers(&self, thread_key: &str, limit: usize) -> Vec<Trigger> {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recent_triggers_for_thread(thread_key, limit)
    }
}

impl Engine {
    /// Threads with a live subscription per Source (what the GitHub poller watches, §4.3).
    pub fn subscribed_thread_keys(&self) -> Vec<(String, String)> {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .subscribed_thread_keys()
    }
}

impl Engine {
    /// Subscribed Threads still being polled: live Tickets plus ended ones inside `follow_days` (§4.3).
    pub fn subscribed_thread_keys_within(&self, follow_days: f64, now: f64) -> Vec<(String, String)> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let window = follow_days.max(0.0) * 86400.0;
        store
            .subscribed_thread_status()
            .into_iter()
            .filter(|(_, _, all_ended, last_ended)| {
                !*all_ended || last_ended.map(|ended| now - ended <= window).unwrap_or(false)
            })
            .map(|(thread_key, source_id, _, _)| (thread_key, source_id))
            .collect()
    }
}

impl Engine {
    /// Marker written by `superagent stop-daemon`; `restart --respect-stop` honours it (prototype 006).
    pub fn set_manual_stop(&self, flag: bool) {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_meta("manually_stopped", if flag { "1" } else { "0" });
    }
    pub fn manual_stop(&self) -> bool {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_meta("manually_stopped")
            .as_deref()
            == Some("1")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SuperAgentConfig;

    fn sample_ticket(id: &str) -> Ticket {
        Ticket {
            id: id.into(),
            title: format!("工单 {id}"),
            state: TicketState::Open,
            short_name: format!("{id}-0000"),
            origin_trigger: None,
            batch: vec![],
            mandate: Mandate {
                policy_version: String::new(),
                strength: Strength::Explicit,
                scope: vec!["localfile:demo".into()],
                rules: vec![],
                sender: "youngwa".into(),
                source: "localfile".into(),
                scope_row: "localfile".into(),
                basis: "addressed".into(),
            },
            follows: vec!["localfile:demo".into()],
            session_id: None,
            workdir: "/tmp/demo".into(),
            created_at: 1.0,
            ended_at: None,
            ended_by: None,
            outcome: None,
            attention: None,
            delivery: None,
        }
    }

    fn sample_assignment(id: &str, ticket_id: &str, delivered_at: f64) -> Assignment {
        Assignment {
            id: id.into(),
            ticket_id: ticket_id.into(),
            status: AssignmentStatus::Running,
            pid: None,
            started_at: Some(delivered_at - 1.0),
            ended_at: None,
            end_reason: None,
            delivered_at: Some(delivered_at),
            pid_started: None,
            pid_image: None,
        }
    }

    fn sample_report(id: &str, ticket_id: &str, assignment_id: &str, status: ReportStatus, at: f64) -> Report {
        Report {
            id: id.into(),
            ticket_id: ticket_id.into(),
            assignment_id: assignment_id.into(),
            status,
            summary: "s".into(),
            question: None,
            at,
            source: "sidecar".into(),
            conflict: false,
            alt_status: None,
        }
    }

    fn sample_input(id: &str, ticket_id: &str) -> Input {
        Input {
            id: id.into(),
            ticket_id: ticket_id.into(),
            assignment_id: None,
            kind: "trigger".into(),
            body: "hello".into(),
            trigger_id: None,
            human: true,
            created_at: 25.0,
            delivered_at: None,
            read_at: None,
            held: false,
        }
    }

    #[test]
    fn recover_distinguishes_settled_assignments_from_interrupted_ones() {
        let dir = std::env::temp_dir().join(format!("fh-sa-recover-{}-{}", std::process::id(), new_id("t")));
        let engine = Engine::open(&dir, SuperAgentConfig::default(), 1.0).unwrap();
        {
            let store = engine.raw_store();
            for id in ["tka", "tkb", "tkc"] {
                store.insert_ticket(&sample_ticket(id));
            }
            // tka: settled (waiting report, delivered before the report) with an undelivered Input.
            store.insert_assignment(&sample_assignment("a1", "tka", 10.0));
            store.insert_report(&sample_report("r1", "tka", "a1", ReportStatus::Waiting, 20.0));
            store.insert_input(&sample_input("ia1", "tka"));
            // tkb: delivered after the report -> busy -> restarted with the recovery note.
            store.insert_assignment(&sample_assignment("b1", "tkb", 30.0));
            store.insert_report(&sample_report("r2", "tkb", "b1", ReportStatus::Waiting, 20.0));
            // tkc: settled with nothing left to deliver -> no restart and no new Assignment.
            store.insert_assignment(&sample_assignment("c1", "tkc", 10.0));
            store.insert_report(&sample_report("r3", "tkc", "c1", ReportStatus::Ready, 20.0));
        }
        let count = engine.recover(30.0).unwrap();
        assert_eq!(count, 3);
        let store = engine.raw_store();
        assert_eq!(
            store.get_assignment("a1").unwrap().end_reason.as_deref(),
            Some("host_settled")
        );
        assert_eq!(
            store.get_assignment("b1").unwrap().end_reason.as_deref(),
            Some("host_restarted")
        );
        assert_eq!(
            store.get_assignment("c1").unwrap().end_reason.as_deref(),
            Some("host_settled")
        );
        let a_assignments = store.list_assignments("tka");
        assert_eq!(a_assignments.len(), 2);
        assert_eq!(a_assignments[1].status, AssignmentStatus::Pending);
        assert!(store.list_inputs("tka").iter().all(|input| input.kind != "recovery"));
        assert_eq!(store.pending_inputs("tka").len(), 1);
        let b_assignments = store.list_assignments("tkb");
        assert_eq!(b_assignments.len(), 2);
        assert_eq!(b_assignments[1].status, AssignmentStatus::Pending);
        let b_pending = store.pending_inputs("tkb");
        assert_eq!(b_pending.first().map(|input| input.kind.as_str()), Some("recovery"));
        assert_eq!(store.list_assignments("tkc").len(), 1);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

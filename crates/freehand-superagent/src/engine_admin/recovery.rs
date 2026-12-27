//! Restart recovery (§6.5): reconcile the Assignments a dead host left marked running. Split out of
//! `engine_admin.rs` so the one long transaction keeps its own file (IT-13); the entry point is still
//! [`Engine::recover`].

use serde_json::json;

use crate::engine::{schedule_launch_if_idle, Engine};
use crate::model::*;

use super::{kill_verified, KillTarget};

impl Engine {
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
}

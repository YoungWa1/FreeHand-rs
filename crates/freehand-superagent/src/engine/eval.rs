//! Gate/Eval dispatch half of the Engine: new-Trigger evaluation, Ticket acceptance, and the assessor / handback
//! entry points (`apply_assessment`, `apply_assessment_failure`, `reevaluate_trigger`, `handback`).

use serde_json::{json, Value};

use crate::config::SuperAgentConfig;
use crate::model::*;
use crate::policy::{self, GateResult};
use crate::store::Store;

use super::intake::schedule_launch_if_idle;
use super::{Engine, EvalDispatch};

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

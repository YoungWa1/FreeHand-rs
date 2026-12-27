//! Persistent effect queue runner (§3.2/§6.5): `launch`, `delivery`, `assess`, `reply`, `notice`.
//!
//! Effects are written in the same SQLite transaction as the state change that caused them and executed here
//! after commit. Failures back off exponentially (2 s → 60 s for internal work, 5 s → 300 s for replies) and
//! three consecutive failures raise the class's health entry.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::assess::{self, AssessInput, Assessor};
use crate::config::SuperAgentConfig;
use crate::engine::Engine;
use crate::log::redact;
use crate::model::*;
use crate::sources::{self, SendOutcome, SourceEnv};

/// The one thing the effect runner needs from the runtime: start a Worker when a slot is free.
pub trait EffectExecutor: Send + Sync {
    /// Spawn the Assignment's Worker task; `false` when a slot is not available right now.
    fn spawn_assignment(&self, assignment_id: &str, ticket_id: &str) -> bool;
    /// Workers already spawned by this runtime and not yet finished (slot accounting before begin_launch).
    fn busy_workers(&self) -> usize {
        0
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EffectsReport {
    pub processed: usize,
    pub launched: usize,
    pub replies_sent: usize,
    pub failures: usize,
}

/// Exponential backoff: replies 5 s → 300 s, everything else 2 s → 60 s.
pub fn backoff_secs(kind: &str, attempts: u32) -> f64 {
    let (base, cap) = if kind == "reply" { (5.0, 300.0) } else { (2.0, 60.0) };
    let exponent = attempts.saturating_sub(1).min(16);
    (base * 2f64.powi(exponent as i32)).min(cap)
}

/// Launch ordering: a person's follow-ups and retries run before new launches (§6.4).
fn launch_priority(engine: &Engine, effect: &Effect) -> (u8, i64) {
    let ticket_id = effect.payload.get("ticket_id").and_then(Value::as_str).unwrap_or("");
    let human = if ticket_id.is_empty() {
        false
    } else {
        engine.next_launch_is_human(ticket_id)
    };
    (if human { 0 } else { 1 }, effect.id)
}

fn mark_done(engine: &Engine, effect: &mut Effect) {
    effect.state = "done".into();
    engine.save_effect(effect);
}

fn kill_effect(engine: &Engine, effect: &mut Effect, reason: &str) {
    effect.state = "dead".into();
    effect.last_error = Some(redact(reason));
    engine.save_effect(effect);
}

/// Record a failed attempt: bump attempts, schedule the backoff, raise the class health entry.
fn fail_effect(engine: &Engine, effect: &mut Effect, error: &str, now: f64, report: &mut EffectsReport) {
    effect.attempts = effect.attempts.saturating_add(1);
    effect.last_error = Some(redact(error));
    effect.due_at = now + backoff_secs(&effect.kind, effect.attempts);
    effect.state = "pending".into();
    engine.save_effect(effect);
    let state = if effect.attempts >= 3 { "error" } else { "warn" };
    engine.set_health(&effect.kind, state, &redact(error), now);
    report.failures += 1;
}

fn succeed_class(engine: &Engine, effect: &Effect, now: f64) {
    engine.set_health(&effect.kind, "ok", "", now);
}

/// The assessment prompt input: enabled rules, candidate summary, recent Thread context, repo glimpse.
pub fn assess_input(engine: &Engine, env: &SourceEnv, cfg: &SuperAgentConfig, trigger: &Trigger) -> AssessInput {
    let rules = cfg.policy.enabled_rules().into_iter().cloned().collect();
    let trigger_summary = format!(
        "id={} source={} kind={} actor={} ({}) addressed={} threads={}\n{}",
        trigger.id,
        trigger.source_id,
        trigger.kind,
        trigger.actor,
        trigger.actor_kind,
        trigger.addressed,
        trigger.thread_keys.join(", "),
        truncate_utf8(&trigger.body, 4000)
    );
    let mut thread_context = Vec::new();
    if let Some(key) = trigger.thread_keys.first() {
        if let Some(thread) = engine.thread(key) {
            let outbox = cfg.sources.localfile.outbox.clone();
            if let Some(text) = sources::thread_context_text(engine.state_dir(), &outbox, &thread) {
                thread_context.push(format!(
                    "thread {} {}: {}",
                    thread.key,
                    thread.title,
                    truncate_utf8(&text, 1200)
                ));
            }
            let subscribed: Vec<String> = engine
                .thread_subscriptions(key)
                .into_iter()
                .map(|(ticket_id, kind)| format!("{ticket_id} ({kind})"))
                .collect();
            if !subscribed.is_empty() {
                thread_context.push(format!("thread subscriptions: {}", subscribed.join(", ")));
            }
        }
        for earlier in engine
            .recent_thread_triggers(key, cfg.eval.context_items.max(1))
            .into_iter()
            .rev()
        {
            thread_context.push(format!(
                "{} ({}): {}",
                earlier.actor,
                earlier.actor_kind,
                truncate_utf8(&earlier.body, 300)
            ));
        }
    }
    let repo_context = assess::repo_context(engine.state_dir(), &env.freehand_home, 20);
    AssessInput {
        rules,
        trigger_summary,
        thread_context,
        repo_context,
        extra: cfg.prompts.assess_extra.clone(),
    }
}

/// Process every due effect once. Async because assessment calls the model client.
pub async fn process_due(
    engine: &Arc<Engine>,
    assessor: &Arc<dyn Assessor>,
    env: &SourceEnv,
    executor: &Arc<dyn EffectExecutor>,
    now: f64,
) -> EffectsReport {
    let mut report = EffectsReport::default();
    let mut due = engine.due_effects(now);
    due.sort_by_key(|effect| {
        if effect.kind == "launch" {
            let (priority, id) = launch_priority(engine, effect);
            (0u8, priority, id)
        } else {
            (1u8, 0u8, effect.id)
        }
    });
    for mut effect in due {
        report.processed += 1;
        let kind = effect.kind.clone();
        match kind.as_str() {
            "launch" => handle_launch(engine, executor, &mut effect, now, &mut report),
            "delivery" => handle_delivery(engine, &mut effect, now, &mut report),
            "assess" => handle_assess(engine, assessor, env, &mut effect, now, &mut report).await,
            "reply" => handle_reply(engine, env, &mut effect, now, &mut report),
            "notice" => handle_notice(engine, &mut effect, now, &mut report),
            other => kill_effect(engine, &mut effect, &format!("unknown effect kind {other}")),
        }
    }
    report
}

fn handle_launch(
    engine: &Arc<Engine>,
    executor: &Arc<dyn EffectExecutor>,
    effect: &mut Effect,
    now: f64,
    report: &mut EffectsReport,
) {
    let Some(assignment_id) = effect
        .payload
        .get("assignment_id")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        kill_effect(engine, effect, "launch payload has no assignment_id");
        return;
    };
    let Some(assignment) = engine.assignment(&assignment_id) else {
        kill_effect(engine, effect, "assignment no longer exists");
        return;
    };
    if assignment.status != AssignmentStatus::Pending {
        mark_done(engine, effect);
        return;
    }
    let cfg = engine.config();
    let running = engine.running_count().max(executor.busy_workers());
    let max = cfg.effective_max_workers();
    let human = engine.next_launch_is_human(&assignment.ticket_id);
    let capacity = running < max || (human && running < max + 1);
    if !capacity {
        // Slots are full: stay queued (working/queued) and look again soon without counting an attempt.
        effect.due_at = now + 1.0;
        engine.save_effect(effect);
        return;
    }
    if executor.spawn_assignment(&assignment_id, &assignment.ticket_id) {
        mark_done(engine, effect);
        succeed_class(engine, effect, now);
        report.launched += 1;
    } else {
        effect.due_at = now + 1.0;
        engine.save_effect(effect);
    }
}

fn handle_delivery(engine: &Arc<Engine>, effect: &mut Effect, now: f64, report: &mut EffectsReport) {
    let Some(ticket_id) = effect
        .payload
        .get("ticket_id")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        kill_effect(engine, effect, "delivery payload has no ticket_id");
        return;
    };
    match engine.nudge_ticket(&ticket_id, now) {
        Ok(_) => {
            mark_done(engine, effect);
            succeed_class(engine, effect, now);
        }
        Err(error) => fail_effect(engine, effect, &error, now, report),
    }
}

fn assessment_failure(
    engine: &Arc<Engine>,
    effect: &mut Effect,
    trigger_id: &str,
    error: &str,
    now: f64,
    report: &mut EffectsReport,
) {
    let attempts = effect.attempts.saturating_add(1);
    match engine.apply_assessment_failure(trigger_id, &redact(error), attempts, now) {
        Ok(true) => {
            // Third attempt: Decision `unavailable` recorded; the effect is finished.
            effect.attempts = attempts;
            effect.last_error = Some(redact(error));
            mark_done(engine, effect);
            engine.set_health(
                "assess",
                "error",
                &redact(&format!("evaluation unavailable: {error}")),
                now,
            );
            report.failures += 1;
        }
        Ok(false) => {
            effect.attempts = attempts;
            effect.last_error = Some(redact(error));
            effect.due_at = now + backoff_secs("assess", attempts);
            effect.state = "pending".into();
            engine.save_effect(effect);
            let state = if attempts >= 3 { "error" } else { "warn" };
            engine.set_health("assess", state, &redact(error), now);
            engine.event(
                now,
                "eval.retry_scheduled",
                None,
                &json!({"trigger": trigger_id, "attempt": attempts, "error": redact(error)}),
            );
            report.failures += 1;
        }
        Err(save_error) => fail_effect(engine, effect, &save_error, now, report),
    }
}

async fn handle_assess(
    engine: &Arc<Engine>,
    assessor: &Arc<dyn Assessor>,
    env: &SourceEnv,
    effect: &mut Effect,
    now: f64,
    report: &mut EffectsReport,
) {
    let Some(trigger_id) = effect
        .payload
        .get("trigger_id")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        kill_effect(engine, effect, "assess payload has no trigger_id");
        return;
    };
    if effect.payload.get("handback").and_then(Value::as_bool).unwrap_or(false) {
        let reason = effect
            .payload
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("handed back")
            .to_string();
        match engine.handback(&trigger_id, &reason, now) {
            Ok(_) => {
                mark_done(engine, effect);
                succeed_class(engine, effect, now);
            }
            Err(error) => fail_effect(engine, effect, &error, now, report),
        }
        return;
    }
    let Some(trigger) = engine.trigger(&trigger_id) else {
        mark_done(engine, effect);
        return;
    };
    if trigger.disposition != "pending" {
        // Re-evaluated or already decided while the effect waited.
        mark_done(engine, effect);
        return;
    }
    let cfg = engine.config();
    let input = assess_input(engine, env, &cfg, &trigger);
    let timeout_s = if cfg.eval.timeout_seconds == 0 {
        900
    } else {
        cfg.eval.timeout_seconds.min(24 * 3600)
    };
    let outcome = tokio::time::timeout(Duration::from_secs(timeout_s), assessor.assess(&input)).await;
    match outcome {
        Ok(Ok(assessment)) => {
            let verdict = format!("{} (intent {})", assessment.verdict, assessment.intent);
            match engine.apply_assessment(&trigger_id, &assessment.matched_rules, &verdict, now) {
                Ok(()) => {
                    mark_done(engine, effect);
                    succeed_class(engine, effect, now);
                }
                Err(error) => fail_effect(engine, effect, &error, now, report),
            }
        }
        Ok(Err(error)) => assessment_failure(engine, effect, &trigger_id, &error, now, report),
        Err(_) => {
            let message = format!("evaluation timed out after {timeout_s}s");
            assessment_failure(engine, effect, &trigger_id, &message, now, report);
        }
    }
}

fn handle_reply(engine: &Arc<Engine>, env: &SourceEnv, effect: &mut Effect, now: f64, report: &mut EffectsReport) {
    let Some(reply_id) = effect
        .payload
        .get("reply_id")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        kill_effect(engine, effect, "reply payload has no reply_id");
        return;
    };
    let Some(mut reply) = engine.reply(&reply_id) else {
        mark_done(engine, effect);
        return;
    };
    if matches!(reply.state.as_str(), "sent" | "dropped") {
        mark_done(engine, effect);
        return;
    }
    match engine.oldest_pending_reply(&reply.ticket_id) {
        Some(oldest) if oldest.id == reply.id => {}
        None => {
            mark_done(engine, effect);
            return;
        }
        Some(_) => {
            // Preserve per-Ticket reply order: this one waits until the older reply is sent or dropped.
            effect.due_at = now + 1.0;
            engine.save_effect(effect);
            return;
        }
    }
    match sources::send(env, &reply.source_id, &reply.channel, &reply.body, now) {
        SendOutcome::Sent => {
            reply.state = "sent".into();
            reply.sent_at = Some(now);
            reply.attempts = reply.attempts.saturating_add(1);
            reply.error = None;
            engine.save_reply(&reply);
            mark_done(engine, effect);
            succeed_class(engine, effect, now);
            engine.event(
                now,
                "reply.sent",
                Some(&reply.ticket_id),
                &json!({"reply": reply.id, "purpose": reply.purpose, "source": reply.source_id}),
            );
            report.replies_sent += 1;
        }
        SendOutcome::Gone(reason) => {
            reply.state = "dropped".into();
            reply.attempts = reply.attempts.saturating_add(1);
            reply.error = Some(redact(&reason));
            engine.save_reply(&reply);
            mark_done(engine, effect);
            engine.set_health("reply", "warn", &redact(&format!("reply dropped: {reason}")), now);
            engine.event(
                now,
                "reply.dropped",
                Some(&reply.ticket_id),
                &json!({"reply": reply.id, "reason": redact(&reason)}),
            );
            report.failures += 1;
        }
        SendOutcome::Retry(reason) => {
            reply.state = "failed".into();
            reply.attempts = reply.attempts.saturating_add(1);
            reply.error = Some(redact(&reason));
            engine.save_reply(&reply);
            fail_effect(engine, effect, &reason, now, report);
            engine.event(
                now,
                "reply.retry_scheduled",
                Some(&reply.ticket_id),
                &json!({"reply": reply.id, "attempts": effect.attempts, "error": redact(&reason)}),
            );
        }
    }
}

fn handle_notice(engine: &Arc<Engine>, effect: &mut Effect, now: f64, _report: &mut EffectsReport) {
    let name = effect.payload.get("name").and_then(Value::as_str).unwrap_or("notice");
    let state = effect.payload.get("state").and_then(Value::as_str).unwrap_or("warn");
    let detail = effect.payload.get("detail").and_then(Value::as_str).unwrap_or("");
    engine.set_health(name, state, detail, now);
    mark_done(engine, effect);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_effects_back_off_two_to_sixty_seconds() {
        assert_eq!(backoff_secs("assess", 1), 2.0);
        assert_eq!(backoff_secs("assess", 2), 4.0);
        assert_eq!(backoff_secs("assess", 3), 8.0);
        assert_eq!(backoff_secs("launch", 7), 60.0);
        assert_eq!(backoff_secs("launch", 40), 60.0);
    }

    #[test]
    fn reply_effects_back_off_five_to_three_hundred_seconds() {
        assert_eq!(backoff_secs("reply", 1), 5.0);
        assert_eq!(backoff_secs("reply", 2), 10.0);
        assert_eq!(backoff_secs("reply", 5), 80.0);
        assert_eq!(backoff_secs("reply", 20), 300.0);
    }
}

//! Additional read-only projections for the panel: overview problems and 24 h flow, Sources, Threads,
//! filtered Tickets and Decisions, search, Policy history, Prompts preview and setup checks.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::assess::{self, AssessInput};
use crate::config::{self, SuperAgentConfig};
use crate::doctor;
use crate::engine::Engine;
use crate::executor;
use crate::model::*;
use crate::store::Store;

/// Seconds since the epoch (the panel's `serverNow` base).
pub fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

fn decision_json(decision: &Decision) -> Value {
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
}

fn trigger_json(trigger: &Trigger) -> Value {
    json!({
        "id": trigger.id,
        "sourceId": trigger.source_id,
        "threadKeys": trigger.thread_keys,
        "kind": trigger.kind,
        "actor": trigger.actor,
        "actorKind": trigger.actor_kind,
        "addressed": trigger.addressed,
        "body": trigger.body,
        "title": trigger.raw.get("title").cloned().unwrap_or(Value::Null),
        "url": trigger.raw.get("url").cloned().unwrap_or(Value::Null),
        "at": trigger.at,
        "receivedAt": trigger.received_at,
        "disposition": trigger.disposition,
    })
}

/// 24 h activity counts (prototype overview `flow`): Trigger dispositions from `triggers`, Decision counts.
pub fn flow_view(store: &Store, now: f64) -> Value {
    let cutoff = now - 86400.0;
    let triggers: Vec<Trigger> = store
        .list_triggers(2000)
        .into_iter()
        .filter(|trigger| trigger.received_at >= cutoff)
        .collect();
    let decisions: Vec<Decision> = store
        .list_decisions(2000)
        .into_iter()
        .filter(|decision| decision.at >= cutoff)
        .collect();
    let count = |name: &str| triggers.iter().filter(|trigger| trigger.disposition == name).count();
    let filtered = count("filtered");
    let dropped = count("dropped");
    let received = triggers.len();
    let accepted = decisions.iter().filter(|decision| decision.kind == "accept").count();
    json!({
        "received": received,
        "filtered": filtered,
        "dropped": dropped,
        "triggers": received.saturating_sub(filtered + dropped),
        "judged": decisions.len(),
        "accepted": accepted,
        "evaluating": count("pending"),
        "held": count("held"),
    })
}

/// Actionable system problems for the Overview (prototype `problems[]`): configuration, Sources, pause,
/// health errors, Tickets whose Input delivery failed, and unanswered `unavailable` Decisions.
pub fn problems_view(store: &Store, cfg: &SuperAgentConfig, now: f64) -> Vec<Value> {
    let mut problems: Vec<Value> = Vec::new();
    for detail in config::validate(cfg) {
        problems.push(json!({"kind": "config", "detail": detail}));
    }
    let mut enabled_sources = 0usize;
    for row in store.list_sources() {
        if row.enabled {
            enabled_sources += 1;
        }
        if let Some(error) = row.error.filter(|text| !text.trim().is_empty()) {
            problems.push(json!({"kind": "source-error", "source": row.id, "detail": error}));
        }
    }
    if enabled_sources == 0 {
        problems.push(json!({
            "kind": "no-source",
            "detail": "没有启用的来源：在设置 → 来源里启用本地文件队列或 GitHub",
        }));
    }
    if store.get_meta("paused").as_deref() == Some("1") {
        problems.push(json!({"kind": "executor-paused", "detail": "调度已暂停（点顶栏恢复调度继续）"}));
    }
    for (name, state, detail, at) in store.list_health() {
        if state == "error" {
            problems.push(json!({"kind": "health-error", "name": name, "detail": detail, "at": at}));
        }
    }
    for ticket in store.list_tickets(Some(TicketState::Open)) {
        if let Some(delivery) = &ticket.delivery {
            problems.push(json!({
                "kind": "delivery-failed",
                "ticket": ticket.id,
                "title": ticket.title,
                "detail": delivery.error,
                "at": delivery.at,
            }));
        }
    }
    let cutoff = now - 86400.0;
    for decision in store.list_decisions(200) {
        if decision.kind == "unavailable" && !decision.dismissed && decision.at >= cutoff {
            problems.push(json!({
                "kind": "eval-unavailable",
                "decision": decision.id,
                "detail": decision.reason,
                "at": decision.at,
            }));
        }
    }
    problems
}

impl Engine {
    /// Overview at an explicit time: everything `overview()` returns plus `problems`, 24 h `flow` and
    /// `load.idle`.
    pub fn overview_at(&self, now: f64) -> Value {
        let mut value = self.overview();
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = self.config();
        let problems = problems_view(&store, &cfg, now);
        let flow = flow_view(&store, now);
        let running = value
            .get("load")
            .and_then(|load| load.get("running"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let max_workers = value
            .get("load")
            .and_then(|load| load.get("maxWorkers"))
            .and_then(Value::as_u64)
            .unwrap_or(1);
        let idle = max_workers.saturating_sub(running);
        if let Some(object) = value.as_object_mut() {
            object.insert("problems".into(), Value::Array(problems));
            object.insert("flow".into(), flow);
            if let Some(load) = object.get_mut("load").and_then(Value::as_object_mut) {
                load.insert("idle".into(), json!(idle));
            }
        }
        value
    }

    /// Sources with 24 h per-Source counts and configuration problems (panel Sources tab).
    pub fn sources_view_at(&self, now: f64) -> Vec<Value> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = self.config();
        let cutoff = now - 86400.0;
        let triggers: Vec<Trigger> = store
            .list_triggers(2000)
            .into_iter()
            .filter(|trigger| trigger.received_at >= cutoff)
            .collect();
        store
            .list_sources()
            .iter()
            .map(|row| {
                let mine: Vec<&Trigger> = triggers.iter().filter(|trigger| trigger.source_id == row.id).collect();
                let count = |name: &str| mine.iter().filter(|trigger| trigger.disposition == name).count();
                let mut problems: Vec<String> = Vec::new();
                if row.id == "github" && row.enabled && cfg.sources.github.repository.trim().is_empty() {
                    problems.push("github.repository 未配置（重新运行 init --repo owner/name）".to_string());
                }
                let mut config = row.config.clone();
                if let Some(map) = config.as_object_mut() {
                    for key in ["token", "api_key", "key", "secret", "password"] {
                        if map.contains_key(key) {
                            map.insert(key.to_string(), Value::String("[redacted]".to_string()));
                        }
                    }
                }
                json!({
                    "id": row.id,
                    "kind": row.kind,
                    "enabled": row.enabled,
                    "config": config,
                    "state": row.state,
                    "error": row.error,
                    "updatedAt": row.updated_at,
                    "flow": {
                        "received": mine.len(),
                        "filtered": count("filtered"),
                        "dropped": count("dropped"),
                        "held": count("held"),
                        "followup": count("followup") + count("accepted") + count("observed"),
                    },
                    "problems": problems,
                })
            })
            .collect()
    }
}

impl Engine {
    /// Open Tickets narrowed by the panel's `TICKET_FILTERS` (open | person | working | idle | ended | all),
    /// with counts for every filter so the tab bar can show honest numbers.
    pub fn tickets_filtered(&self, filter: &str, _now: f64) -> Value {
        let tickets = self.tickets_view();
        let count = |name: &str| {
            tickets
                .iter()
                .filter(|ticket| matches_ticket_filter(ticket, name))
                .count()
        };
        let counts = json!({
            "all": tickets.len(),
            "open": count("open"),
            "person": count("person"),
            "working": count("working"),
            "idle": count("idle"),
            "ended": count("ended"),
        });
        let filter = match filter {
            "open" | "person" | "working" | "idle" | "ended" => filter,
            _ => "all",
        };
        let list: Vec<Value> = tickets
            .into_iter()
            .filter(|ticket| matches_ticket_filter(ticket, filter))
            .collect();
        json!({"filter": filter, "counts": counts, "tickets": list})
    }

    /// Decisions narrowed by kind and/or the last 24 hours; every row carries `dismissed`.
    pub fn decisions_filtered(&self, limit: usize, kind: Option<&str>, window_24h: bool, now: f64) -> Vec<Value> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cutoff = now - 86400.0;
        store
            .list_decisions(limit)
            .iter()
            .filter(|decision| kind.map(|name| decision.kind == name).unwrap_or(true))
            .filter(|decision| !window_24h || decision.at >= cutoff)
            .map(decision_json)
            .collect()
    }
}

fn matches_ticket_filter(ticket: &Value, filter: &str) -> bool {
    let state = ticket.get("state").and_then(Value::as_str).unwrap_or("");
    let stage = ticket.get("stage").and_then(Value::as_str).unwrap_or("");
    let needs_person = ticket.get("needsPerson").and_then(Value::as_bool).unwrap_or(false);
    match filter {
        "open" => state == "open",
        "ended" => state == "ended",
        "person" => needs_person,
        "working" => stage == "working" || stage == "working/queued",
        "idle" => stage == "idle",
        _ => true,
    }
}

impl Engine {
    /// Threads for the panel's Triggers tab, filtered by `subscribed | evaluating | recent | all`.
    pub fn threads_view(&self, filter: &str, now: f64) -> Vec<Value> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let cutoff = now - 86400.0;
        let mut rows: Vec<Value> = store
            .threads_list()
            .iter()
            .map(|thread| thread_summary(&store, thread, cutoff))
            .filter(|value| match filter {
                "subscribed" => value["subscriptions"]
                    .as_array()
                    .map(|items| !items.is_empty())
                    .unwrap_or(false),
                "evaluating" => value["pending"].as_u64().unwrap_or(0) > 0,
                "recent" => value["recentTriggers"].as_u64().unwrap_or(0) > 0,
                _ => true,
            })
            .collect();
        rows.truncate(500);
        rows
    }

    /// One Thread with its Triggers, Decisions and Subscriptions (panel Thread detail).
    pub fn thread_view(&self, key: &str, now: f64) -> Option<Value> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let thread = store.get_thread(key)?;
        let cutoff = now - 86400.0;
        let summary = thread_summary(&store, &thread, cutoff);
        let triggers: Vec<Trigger> = store.recent_triggers_for_thread(key, 100);
        let trigger_values: Vec<Value> = triggers.iter().map(trigger_json).collect();
        let mut decision_values: Vec<Value> = Vec::new();
        for trigger in triggers.iter().take(50) {
            for decision in store.decisions_for_trigger(&trigger.id) {
                if !decision_values
                    .iter()
                    .any(|existing| existing["id"].as_str() == Some(decision.id.as_str()))
                {
                    decision_values.push(decision_json(&decision));
                }
            }
        }
        decision_values.sort_by(|left, right| {
            let at_left = left["at"].as_f64().unwrap_or(0.0);
            let at_right = right["at"].as_f64().unwrap_or(0.0);
            at_right.partial_cmp(&at_left).unwrap_or(std::cmp::Ordering::Equal)
        });
        decision_values.truncate(50);
        Some(json!({
            "thread": summary,
            "triggers": trigger_values,
            "decisions": decision_values,
        }))
    }
}

fn thread_summary(store: &Store, thread: &ThreadRow, cutoff: f64) -> Value {
    let subscriptions: Vec<Value> = store
        .thread_subscriptions(&thread.key)
        .into_iter()
        .map(|(ticket_id, kind)| {
            let ticket = store.get_ticket(&ticket_id);
            json!({
                "ticket": ticket_id,
                "kind": kind,
                "title": ticket.as_ref().map(|item| item.title.clone()).unwrap_or_default(),
                "state": ticket.as_ref().map(|item| item.state.as_str()),
            })
        })
        .collect();
    let triggers = store.recent_triggers_for_thread(&thread.key, 200);
    let recent = triggers.iter().filter(|trigger| trigger.received_at >= cutoff).count();
    let pending = triggers
        .iter()
        .filter(|trigger| trigger.disposition == "pending")
        .count();
    json!({
        "key": thread.key,
        "sourceId": thread.source_id,
        "kind": thread.kind,
        "repo": thread.repo,
        "number": thread.number,
        "title": thread.title,
        "url": thread.url,
        "lastAt": thread.last_at,
        "updatedAt": thread.updated_at,
        "createdAt": thread.created_at,
        "meta": thread.meta,
        "subscriptions": subscriptions,
        "triggerCount": triggers.len(),
        "recentTriggers": recent,
        "pending": pending,
    })
}

impl Engine {
    /// Header search across Triggers, Threads and Tickets (max 50 of each; empty query returns empty lists).
    pub fn search_view(&self, query: &str, now: f64) -> Value {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return json!({"q": query, "tickets": [], "threads": [], "triggers": []});
        }
        let threads = self.threads_view("all", now);
        let matched_threads: Vec<Value> = threads
            .iter()
            .filter(|thread| {
                let text = format!(
                    "{} {} {} {} #{} {}",
                    thread["key"].as_str().unwrap_or(""),
                    thread["title"].as_str().unwrap_or(""),
                    thread["url"].as_str().unwrap_or(""),
                    thread["repo"].as_str().unwrap_or(""),
                    thread["number"].as_str().unwrap_or(""),
                    thread["meta"]
                )
                .to_lowercase();
                text.contains(&needle)
            })
            .take(50)
            .cloned()
            .collect();
        let matched_keys: Vec<String> = matched_threads
            .iter()
            .filter_map(|thread| thread["key"].as_str().map(str::to_string))
            .collect();
        let matched_tickets: Vec<Value> = self
            .tickets_view()
            .into_iter()
            .filter(|ticket| {
                let text = format!(
                    "{} {} {}",
                    ticket["id"].as_str().unwrap_or(""),
                    ticket["title"].as_str().unwrap_or(""),
                    ticket["shortName"].as_str().unwrap_or("")
                )
                .to_lowercase();
                if text.contains(&needle) {
                    return true;
                }
                ticket["follows"]
                    .as_array()
                    .map(|keys| {
                        keys.iter()
                            .filter_map(Value::as_str)
                            .any(|key| matched_keys.iter().any(|hit| hit == key))
                    })
                    .unwrap_or(false)
            })
            .take(50)
            .collect();
        let matched_triggers: Vec<Value> = self
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .list_triggers(500)
            .iter()
            .map(trigger_json)
            .filter(|trigger| {
                let text = format!(
                    "{} {} {} {} {} {}",
                    trigger["id"].as_str().unwrap_or(""),
                    trigger["body"].as_str().unwrap_or(""),
                    trigger["title"].as_str().unwrap_or(""),
                    trigger["actor"].as_str().unwrap_or(""),
                    trigger["threadKeys"],
                    trigger["url"].as_str().unwrap_or("")
                )
                .to_lowercase();
                text.contains(&needle)
            })
            .take(50)
            .collect();
        json!({
            "q": query,
            "tickets": matched_tickets,
            "threads": matched_threads,
            "triggers": matched_triggers,
        })
    }

    /// Saved Policy versions, newest first (Settings history).
    pub fn policy_history_view(&self) -> Value {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let history: Vec<Value> = store
            .policy_history()
            .into_iter()
            .map(|(version, snapshot, at)| json!({"version": version, "snapshot": snapshot, "at": at}))
            .collect();
        json!({"history": history})
    }
}

impl Engine {
    /// Prompt overrides plus the built-in templates the panel's Prompts group shows (read-only view).
    pub fn prompts_view(&self) -> Value {
        let cfg = self.config();
        json!({
            "revision": cfg.revision(),
            "prompts": cfg.prompts,
            "maxBytes": config::PROMPT_EXTRA_MAX_BYTES,
            "reportTemplate": executor::report_prompt(&cfg.executor.blocked_commands),
            "defaults": {
                "worker": "内置 Worker 任务文本：工单头、授权规则、输入列表、报告约定；下面的附加执行要求会追加在报告约定之前。",
                "assess": "内置评估提示词：启用规则、候选摘要、线程上下文、仓库上下文与严格 JSON 输出契约；下面的附加评估要求会追加在输出契约之前。",
            },
        })
    }

    /// Preview the composed Worker task text and assessor prompt for a proposed Prompts value.
    pub fn prompts_preview(&self, value: &Value) -> Result<Value, String> {
        let prompts: config::PromptsConfig =
            serde_json::from_value(value.clone()).map_err(|error| format!("prompts: {error}"))?;
        if prompts.worker_extra.len() > config::PROMPT_EXTRA_MAX_BYTES {
            return Err(format!(
                "prompts.workerExtra is above {} bytes",
                config::PROMPT_EXTRA_MAX_BYTES
            ));
        }
        if prompts.assess_extra.len() > config::PROMPT_EXTRA_MAX_BYTES {
            return Err(format!(
                "prompts.assessExtra is above {} bytes",
                config::PROMPT_EXTRA_MAX_BYTES
            ));
        }
        let mut cfg = self.config();
        cfg.prompts = prompts.clone();
        let rules: Vec<String> = cfg
            .policy
            .enabled_rules()
            .iter()
            .take(3)
            .map(|rule| rule.id.clone())
            .collect();
        let ticket = Ticket {
            id: "tk_preview".into(),
            title: "示例工单：修复登录问题".into(),
            state: TicketState::Open,
            short_name: "fix-login-0001".into(),
            origin_trigger: None,
            batch: vec![],
            mandate: Mandate {
                policy_version: cfg.policy_version(),
                strength: Strength::Explicit,
                scope: vec!["localfile:demo".into()],
                rules,
                sender: "示例请求人".into(),
                source: "localfile".into(),
                scope_row: "localfile".into(),
                basis: "addressed".into(),
            },
            follows: vec!["localfile:demo".into()],
            session_id: None,
            workdir: "(示例工作目录)".into(),
            created_at: 0.0,
            ended_at: None,
            ended_by: None,
            outcome: None,
            attention: None,
            delivery: None,
        };
        let input = Input {
            id: "in_preview".into(),
            ticket_id: ticket.id.clone(),
            assignment_id: None,
            kind: "trigger".into(),
            body: "示例输入：请修复登录页无法提交的问题。".into(),
            trigger_id: Some("localfile:demo".into()),
            human: true,
            created_at: 0.0,
            delivered_at: None,
            read_at: None,
            held: false,
        };
        let worker = executor::task_text(&ticket, &cfg, &[input]);
        let assess_input = AssessInput {
            rules: cfg.policy.enabled_rules().into_iter().cloned().collect(),
            trigger_summary: "id=localfile:demo source=localfile kind=request actor=示例请求人 (human) addressed=true threads=localfile:demo\n示例输入：请修复登录页无法提交的问题。".into(),
            thread_context: vec!["示例请求人 (human): 请修复登录页无法提交的问题。".into()],
            repo_context: vec!["README.md".into()],
            extra: prompts.assess_extra.clone(),
        };
        let assess_text = assess::build_prompt(&assess_input);
        Ok(json!({"worker": worker, "assess": assess_text}))
    }

    /// Full setup check table from `doctor` (the panel Deployment group's Check again action).
    pub fn setup_check(&self, now: f64) -> Value {
        let cfg = self.config();
        let home = cfg
            .executor
            .freehand_home
            .as_deref()
            .map(std::path::Path::new)
            .map(std::path::Path::to_path_buf);
        doctor::doctor(self.state_dir(), home.as_deref(), now).to_json()
    }

    /// A person marks an `unavailable` Decision as handled.
    pub fn dismiss_decision(&self, decision_id: &str, now: f64) -> Result<Value, String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let Some(decision) = store.get_decision(decision_id) else {
            return Err(format!("no decision {decision_id}"));
        };
        if decision.kind != "unavailable" {
            return Err(format!("决策 {decision_id} 不是 unavailable，不需要标记为已处理"));
        }
        let Some(updated) = store.dismiss_decision(decision_id) else {
            return Err(format!("决策 {decision_id} 无法标记为已处理"));
        };
        store.append_event(now, "decision.dismissed", None, &json!({"decision": decision_id}));
        Ok(decision_json(&updated))
    }

    /// Re-apply the Policy for a Source (`policy-sync`): the allow-list lives in `superagent.json`, so this
    /// records the current Policy version and returns its summary.
    pub fn policy_sync(&self, source_id: &str, now: f64) -> Result<Value, String> {
        {
            let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            if store.get_source(source_id).is_none() {
                return Err(format!("no source {source_id}"));
            }
        }
        self.sync_policy(now)?;
        let cfg = self.config();
        Ok(json!({
            "ok": true,
            "source": source_id,
            "policy": {
                "version": cfg.policy_version(),
                "rules": cfg.policy.enabled_rules().len(),
                "acceptMode": cfg.eval.accept_mode.as_str(),
                "sources": cfg.policy.sources,
            },
        }))
    }
}
